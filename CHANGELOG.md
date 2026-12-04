# Changelog

All notable changes to pala are listed here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and pala uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.2.2] - 2026-12-04

### Fixed

- No "no snapshot" warning when the transaction installs pala itself: the
  pre-transaction hook did not exist yet when that transaction started.

### Changed

- Shorter history commands: hook entries show `pacman -U psmoveapi-git · via
  arch-update › paru` instead of the full command line with file paths and
  frontend flags; pala's own entries show `pala -Syu`. Existing entries are
  shown the same way.

## [0.2.1] - 2026-12-04

### Fixed

- pacman's questions during a transaction (package conflicts such as
  `Remove nvidia-open-dkms? [y/N]`, replacements, provider choice) are asked
  instead of answered "no" automatically, which made the transaction fail.
  `--noconfirm` keeps pacman's defaults.
- Packages pacman removes because of an accepted conflict are recorded in
  history and counted in the summary.
- A failed transaction ends with a red "✗ Installing failed" instead of a
  finished ✓ bar.

## [0.2.0] - 2026-12-04

### Added

- pacman hooks: transactions run by pacman itself, paru, yay, arch-update,
  pamac … are saved in `pala history` too, with who started them
  (`pacman -Syu · via arch-update › paru`). Installs, upgrades, downgrades,
  reinstalls and removals are recorded, and `history undo` works on them.
- `pala hook` shows the hook status; `pala hook install` / `uninstall` manage
  them for installs without the package. The package ships them in
  `/usr/share/libalpm/hooks`.

## [0.1.0] - 2026-12-04

First release.

### Added

- pacman-compatible command line: `-Syu`, `-Syyu`, `-S`, `-R*`, `-U`, with
  pacman's options (`--needed`, `--ignore`, `--overwrite`, `--asdeps`, `-dd` …).
  Queries and maintenance (`-Ss`, `-Si`, `-Q*`, `-Sc`, `-F`, `-D`, `-T`) are
  passed straight to pacman, through sudo only where needed.
- Word commands: `install`, `remove`, `upgrade`, `history`.
- Plan view with one aligned grid for Installing, Upgrading, Downgrading,
  Reinstalling and Removing, plus a single Total line.
- Sections for packages pacman leaves alone: Warning (installed version newer
  than the repo), Held back (`IgnorePkg`/`IgnoreGroup`, `--ignore`) and
  Skipped (`--needed`).
- Live database sync list, with the real status taken from the database files.
- Parallel downloads into pacman's cache, following `ParallelDownloads`, with
  mirror fallback and signature files.
- Full-width framed progress bars for downloads and installs.
- Transaction history with `history`, `history info` and `history undo`.
- Summary with time taken, data downloaded and disk change.
- Database lock handling: wait for a running package manager, offer to remove
  a stale lock (automatic with `--noconfirm`).
- `pala.conf` for colors, read from `/etc`, `~/.config/pala` and `$PALA_CONF`.
- `--dry-run` for every transaction.
- Arch `PKGBUILD` and a GitHub release workflow.

[Unreleased]: https://github.com/iceM0nger/pala/compare/v0.2.2...HEAD
[0.2.2]: https://github.com/iceM0nger/pala/releases/tag/v0.2.2
[0.2.1]: https://github.com/iceM0nger/pala/releases/tag/v0.2.1
[0.2.0]: https://github.com/iceM0nger/pala/releases/tag/v0.2.0
[0.1.0]: https://github.com/iceM0nger/pala/releases/tag/v0.1.0
