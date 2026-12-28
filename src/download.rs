//! Parallel package downloads into pacman's cache.
use crate::conf::PacConf;
use crate::plan::Change;
use crate::ui;
use anyhow::{Context, Result, anyhow};
use console::style;
use indicatif::{MultiProgress, ProgressBar, ProgressStyle};
use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

struct Job {
    name: String,
    filename: String,
    candidates: Vec<String>,
    size: u64,
}

/// Download every change that is not cached yet. Returns the bytes fetched.
/// Failures are only warnings: pacman will try those packages again itself.
pub fn fetch(changes: &[&Change], conf: &PacConf) -> Result<u64> {
    let todo: Vec<&Change> = changes
        .iter()
        .copied()
        .filter(|c| c.needs_download())
        .collect();
    if todo.is_empty() {
        return Ok(0);
    }
    let mut repos: Vec<String> = todo.iter().map(|c| c.repo.clone()).collect();
    repos.sort();
    repos.dedup();
    let servers: HashMap<String, Vec<String>> = PacConf::servers(repos);

    let jobs: VecDeque<Job> = todo
        .iter()
        .filter_map(|c| {
            let url = c.url.clone()?;
            let filename = c.filename()?.to_string();
            let mut candidates = vec![url];
            for s in servers.get(&c.repo).into_iter().flatten() {
                let u = format!("{}/{}", s.trim_end_matches('/'), filename);
                if !candidates.contains(&u) {
                    candidates.push(u);
                }
            }
            Some(Job {
                name: c.name.clone(),
                filename,
                candidates,
                size: c.dl_size,
            })
        })
        .collect();

    let dest = conf.cache_dirs[0].clone();
    fs::create_dir_all(&dest).with_context(|| format!("cannot create {}", dest.display()))?;
    let total: u64 = jobs.iter().map(|j| j.size).sum();
    let workers = conf.parallel.min(jobs.len()).max(1);
    println!(
        "\n{} Downloading {} packages ({}, {} at a time)",
        style("::").blue().bold(),
        jobs.len(),
        ui::bytes(total),
        workers
    );

    let mp = MultiProgress::new();
    let total_pb = mp.add(ui::framed_bar(total, ui::Frame::Bytes));
    total_pb.enable_steady_tick(Duration::from_millis(120));
    total_pb.set_prefix("Downloading");
    let njobs = jobs.len();
    let finished = std::sync::atomic::AtomicUsize::new(0);
    total_pb.set_message(format!("0/{njobs} packages"));
    let file_style = ProgressStyle::with_template(
        "{prefix:>12.dim} {msg:28!} [{bar:30.green/white}] {binary_bytes:>10}/{binary_total_bytes:<10}",
    )
    .unwrap()
    .progress_chars("━╸─");

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(30))
        .user_agent(concat!("pala/", env!("CARGO_PKG_VERSION")))
        .build();
    let queue = Mutex::new(jobs);
    let downloaded = AtomicU64::new(0);
    let failed = Mutex::new(Vec::<String>::new());

    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| {
                loop {
                    let Some(job) = queue.lock().unwrap().pop_front() else {
                        break;
                    };
                    let pb = mp.insert_before(&total_pb, ProgressBar::new(job.size));
                    pb.set_style(file_style.clone());
                    pb.set_prefix("fetching");
                    pb.set_message(job.name.clone());
                    match download_job(&agent, &job, &dest, &pb, &total_pb) {
                        Ok(n) => {
                            downloaded.fetch_add(n, Ordering::Relaxed);
                            ui::mline(
                                &mp,
                                format!(
                                    "{:>12} {} {}",
                                    style("✓").green(),
                                    job.name,
                                    style(ui::bytes(n)).dim()
                                ),
                            );
                        }
                        Err(e) => {
                            ui::mline(
                                &mp,
                                format!(
                                    "{:>12} {} {}",
                                    style("✗").red(),
                                    job.name,
                                    style(&e).dim()
                                ),
                            );
                            // Leave it out of the total so speed and ETA stay honest.
                            let len = total_pb.length().unwrap_or(0);
                            total_pb.set_length(len.saturating_sub(job.size));
                            failed.lock().unwrap().push(job.name.clone());
                        }
                    }
                    pb.finish_and_clear();
                    mp.remove(&pb);
                    let n = finished.fetch_add(1, Ordering::Relaxed) + 1;
                    total_pb.set_message(format!("{n}/{njobs} packages"));
                }
            });
        }
    });
    total_pb.finish();

    let failed = failed.into_inner().unwrap();
    if !failed.is_empty() {
        ui::warn(format!(
            "could not download {}; they will be tried again during the install",
            failed.join(", ")
        ));
    }
    Ok(downloaded.into_inner())
}

fn download_job(
    agent: &ureq::Agent,
    job: &Job,
    dest: &Path,
    pb: &ProgressBar,
    total: &ProgressBar,
) -> Result<u64> {
    let final_path = dest.join(&job.filename);
    let part = dest.join(format!("{}.part", job.filename));
    let mut last_err = anyhow!("no mirror available");
    for url in &job.candidates {
        pb.set_position(0);
        let mut written = 0u64;
        match try_url(agent, url, &part, pb, total, &mut written) {
            Ok(()) => {
                fs::rename(&part, &final_path)?;
                // Signature: small, best effort. pacman fetches it if missing.
                let sig = dest.join(format!("{}.sig", job.filename));
                if !sig.exists() {
                    let tmp = dest.join(format!("{}.sig.part", job.filename));
                    let mut ignored = 0;
                    let sig_pb = ProgressBar::hidden();
                    if try_url(
                        agent,
                        &format!("{url}.sig"),
                        &tmp,
                        &sig_pb,
                        &ProgressBar::hidden(),
                        &mut ignored,
                    )
                    .is_ok()
                    {
                        let _ = fs::rename(&tmp, &sig);
                    } else {
                        let _ = fs::remove_file(&tmp);
                    }
                }
                return Ok(written);
            }
            Err(e) => {
                // Undo this attempt's share of the total bar before the next mirror.
                total.set_position(total.position().saturating_sub(written));
                let _ = fs::remove_file(&part);
                last_err = e;
            }
        }
    }
    Err(last_err)
}

fn try_url(
    agent: &ureq::Agent,
    url: &str,
    out: &Path,
    pb: &ProgressBar,
    total: &ProgressBar,
    written: &mut u64,
) -> Result<()> {
    let resp = agent.get(url).call().map_err(|e| match e {
        ureq::Error::Status(code, r) => anyhow!("HTTP {code} {}", r.status_text()),
        ureq::Error::Transport(t) => {
            let msg = t
                .message()
                .map(str::to_string)
                .unwrap_or_else(|| t.kind().to_string());
            // "Connect error: Connection refused (os error 111)" -> the last part
            anyhow!("{}", msg.rsplit(": ").next().unwrap_or(&msg))
        }
    })?;
    if let Some(len) = resp.header("Content-Length").and_then(|v| v.parse().ok()) {
        pb.set_length(len);
    }
    let mut reader = resp.into_reader();
    let mut file = File::create(out).with_context(|| format!("cannot write {}", out.display()))?;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        *written += n as u64;
        pb.inc(n as u64);
        total.inc(n as u64);
    }
    file.sync_all()?;
    Ok(())
}
