//! Arch News (archlinux.org/feeds/news) shown before a system upgrade,
//! only the items not shown before.
use anyhow::{Context, Result};
use chrono::{DateTime, Duration, FixedOffset, Utc};
use console::style;
use std::path::PathBuf;

const FEED: &str = "https://archlinux.org/feeds/news/";
/// On the very first run, show news from this many days back.
const FIRST_RUN_DAYS: i64 = 14;

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub title: String,
    pub link: String,
    pub date: DateTime<FixedOffset>,
}

fn seen_path() -> PathBuf {
    crate::history::dir().join("news-seen")
}

pub fn fetch() -> Result<Vec<Item>> {
    let url = std::env::var("PALA_NEWS_URL").unwrap_or_else(|_| FEED.into());
    let body = ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(6))
        .build()
        .get(&url)
        .call()
        .context("cannot reach archlinux.org")?
        .into_string()?;
    Ok(parse(&body))
}

fn tag<'a>(block: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = block.find(&open)? + open.len();
    let end = start + block[start..].find(&close)?;
    Some(&block[start..end])
}

fn unescape(s: &str) -> String {
    let s = s.trim();
    let s = s
        .strip_prefix("<![CDATA[")
        .and_then(|x| x.strip_suffix("]]>"))
        .unwrap_or(s);
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// An RSS date; a wrong weekday name is ignored rather than dropping the item.
fn parse_date(s: &str) -> Option<DateTime<FixedOffset>> {
    let s = s.trim();
    DateTime::parse_from_rfc2822(s).ok().or_else(|| {
        let no_day = s.split_once(", ").map_or(s, |(_, rest)| rest);
        DateTime::parse_from_str(no_day, "%d %b %Y %H:%M:%S %z").ok()
    })
}

/// Items of an RSS feed, newest first.
pub fn parse(rss: &str) -> Vec<Item> {
    let mut items: Vec<Item> = rss
        .split("<item>")
        .skip(1)
        .filter_map(|block| {
            let block = block.split("</item>").next()?;
            Some(Item {
                title: unescape(tag(block, "title")?),
                link: unescape(tag(block, "link").unwrap_or("")),
                date: parse_date(tag(block, "pubDate")?)?,
            })
        })
        .collect();
    items.sort_by_key(|i| std::cmp::Reverse(i.date));
    items
}

/// The newest item already shown, if pala has shown news before.
pub fn last_seen() -> Option<DateTime<FixedOffset>> {
    let s = std::fs::read_to_string(seen_path()).ok()?;
    DateTime::parse_from_rfc3339(s.trim()).ok()
}

/// Items newer than `seen`; without a record, the last two weeks.
pub fn unseen(
    items: &[Item],
    seen: Option<DateTime<FixedOffset>>,
    now: DateTime<Utc>,
) -> Vec<Item> {
    let since = seen.unwrap_or_else(|| (now - Duration::days(FIRST_RUN_DAYS)).fixed_offset());
    items.iter().filter(|i| i.date > since).cloned().collect()
}

fn mark_seen(newest: &Item) {
    let p = seen_path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&p, newest.date.to_rfc3339());
}

/// Before `-Syu`: print the news not shown yet. Never fails the upgrade.
pub fn show_unseen(dry_run: bool) {
    if !crate::settings::settings().news {
        return;
    }
    let sp = crate::ui::spinner("Checking Arch News...");
    let items = fetch();
    sp.finish_and_clear();
    let items = match items {
        Ok(i) => i,
        Err(e) => {
            println!("{}", style(format!("Arch News: {e:#}")).dim());
            return;
        }
    };
    let new = unseen(&items, last_seen(), Utc::now());
    if new.is_empty() {
        return;
    }
    println!(
        "\n{} {} {}",
        style("::").blue().bold(),
        style("Arch News").bold(),
        style("(read before upgrading, some need manual steps)").dim()
    );
    for i in &new {
        println!(
            "   {}  {}\n   {}  {}",
            style(i.date.format("%Y-%m-%d")).yellow(),
            style(&i.title).bold(),
            " ".repeat(10),
            style(&i.link).dim()
        );
    }
    if !dry_run {
        mark_seen(&new[0]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RSS: &str = r#"<?xml version="1.0"?><rss><channel><title>Arch Linux: Recent news updates</title>
<item><title>Old &amp; boring</title><link>https://archlinux.org/news/old/</link><pubDate>Tue, 03 Nov 2026 10:00:00 +0000</pubDate></item>
<item><title>NVIDIA 620 needs manual intervention</title><link>https://archlinux.org/news/nvidia/</link><description>&lt;p&gt;x&lt;/p&gt;</description><pubDate>Mon, 02 Dec 2026 15:30:00 +0000</pubDate></item>
</channel></rss>"#;

    #[test]
    fn parses_feed_newest_first() {
        let items = parse(RSS);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "NVIDIA 620 needs manual intervention");
        assert_eq!(items[1].title, "Old & boring");
        assert_eq!(items[0].link, "https://archlinux.org/news/nvidia/");
    }

    #[test]
    fn shows_only_unseen() {
        let items = parse(RSS);
        let now = DateTime::parse_from_rfc3339("2026-12-04T12:00:00Z")
            .unwrap()
            .to_utc();
        // first run: last 14 days only
        assert_eq!(unseen(&items, None, now).len(), 1);
        let seen = Some(items[0].date);
        assert!(unseen(&items, seen, now).is_empty());
        let older = Some(items[1].date);
        assert_eq!(unseen(&items, older, now).len(), 1);
    }
}
