# Handoff notes

The shared notebook between the owner's Claude sessions on pala: the
claude.ai chat (no Rust toolchain, no pacman) and the Claude Code session
on the owner's machine (builds, tests, releases).

How to use it:

- Whoever changes code without being able to build or test it writes an
  entry at the top of **Open**: what changed, which files, what is not
  verified, and what to try.
- The session that checks an entry moves it to **Done** in one or two lines
  (what was verified, which version shipped it). Ideas for later go to
  `docs/PLAN.md` (section *Next*), not here.
- Read this file at the start of every pala session.

The owner talks in short messages and wants clearly good things *added*,
not asked about first. They use `pala` commands everywhere (never plain
pacman, yay or paru), build and test on their own CachyOS machine, and
release when they say "release" or give a version number.

## Open

- 2027-01-02, Claude Code (asked by the owner): repos offered at the first run
  from files in `repos.d`, `pala repo check`, `pala repo setup`
  (`src/offers.rs`, `src/repo.rs`). Tests pass, replayed in a pty with a fake
  pacman and pacman-key; shipped in 0.4.18. The
  FrostLion session checked it in its VM (add, commented out, asked once, wrong
  key refused, `repo check`). Still open: a private repo answered "yes", and
  turning a commented-out one on later. Private
  repos and LAN addresses belong in an offer file, never in this repository.

- 2026-12-26, Claude Code (reported by the owner, mirror6.krfoss.org half
  updated): failed databases show `✗ failed` / `! not updated` instead of "up
  to date", and a signature mismatch is explained (`src/syncfail.rs`). Tests
  pass, replayed with a fake pacman; shipped in 0.4.16, not yet seen with the
  real one.

- 2026-12-24, Claude Code (reported by the FrostLion session): orphan clean-up
  lists and counts everything `-Rns` removes (`clean::taken_along`), build-only
  hint split into short lines. Tests pass; shipped in 0.4.15, not yet run with
  the real pacman.
- Word wrap of long install-script notes (`ui::wrap`, 0.4.14): unit test only,
  not yet seen in a real run.
- 2026-12-23, Claude Code (asked by the FrostLion session, approved by the
  user): `pala -Qu <pkg>` fresh without root (`src/outdated.rs`),
  `pala repo add/list/remove` (`src/repo.rs`), `:: Your tools:` line after
  updates (`my_repos`, `my_packages`). Tests pass; replayed with fake
  checkupdates/pacman-conf/pacman-key and a real gpg key file. Not yet run
  against the real /etc/pacman.conf or the [frostlion] server.
- 2026-12-22, Claude Code (requested by the FrostLion session): AUR malware
  check before builds (`src/aurscan.rs`), `pala aur-check`, aur-malware-check
  run after AUR builds with logs in /var/log/pala. Fixture tests pass, a sweep
  over 130 real PKGBUILDs (paru and pala caches) is clean, and a planted
  malicious repo is blocked. Not yet run inside a real `pala -S <aur pkg>`:
  watch the "AUR check:" line on the next AUR install or update.
- 2026-12-20, Claude Code: `-Syu` holds back safely (`src/hold.rs`: upgrades
  that depend on a held library wait with it, even without a version, as kwin
  does with libdisplay-info) and offers to remove a leftover blocker. fmt,
  clippy and tests pass, and it was replayed with a fake pacman. Not yet run
  with the real one (shipped in 0.4.9): try the next `pala -Syu --dry-run` that shows Blocked.

## Done

- 0.4.14, confirmed by the FrostLion session on its live VM (2026-12-24):
  no echoed `y`, restart list limited to this run's packages, and
  `pala notifier disable/enable/status` with a system-enabled timer, also
  after a reboot and with old unit copies in ~/.config.

- 2026-12-09, claude.ai chat: `check` / `remove_makedeps` options,
  build-only dependencies named in the plan, `pala why`. Checked in Claude
  Code (fmt, clippy -D warnings, tests pass); shipped in 0.4.4. Its ideas
  went to docs/PLAN.md.
- 2026-12-09, Claude Code: whole output of each run kept in
  `/var/log/pala/last.log`, `pala log`, `-z` zenity window, `popup` option,
  stdbuf `ld.so` line hidden. Shipped in 0.4.5; zenity install offer in 0.4.6; dark window (window_theme) in 0.4.7; yad window with Ctrl+F search in 0.4.8. The zenity window itself was
  not tried (zenity was not installed); try `pala -Syuz`.
