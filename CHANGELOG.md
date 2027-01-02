# Changelog

All notable changes to pala are listed here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and pala uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Changed
- A repo written commented out is marked "no access or no answer yet"; it said
  "no access" even when the server simply did not answer.

## [0.4.18] - 2027-01-02

### Added
- Repos offered at the first run: a package or the admin puts a small file in
  `/usr/share/pala/repos.d` or `/etc/pala/repos.d`, and the next `pala -Syu`
  asks once whether to add that repo (signing key included). For a private
  repo it asks whether you have access; without access, or when the repo does
  not answer, the section is written commented out so updates keep working.
- `pala repo setup` asks again and turns such a section on (`--dry-run` only
  shows what would happen).
- `pala repo check`: does every repo answer and let you in? Changes nothing.

## [0.4.17] - 2026-12-28

### Changed
- Questions, hints and help name pala commands (`pala -Rns`, `sudo pala -S
  yad`) instead of the pacman ones. pacman still does the work underneath, and
  its own errors still carry its name.

## [0.4.16] - 2026-12-26

### Fixed
- A database that failed to sync was listed as "up to date": it now shows
  `✗ failed`, or `! not updated` when a mirror could not be reached.

### Added
- When a database signature does not match, pala explains it: which mirror
  looks half updated, and the mirrorlist line to turn off to use the next one.

## [0.4.15] - 2026-12-24

### Changed
- The orphan clean-up lists every package `-Rns` will remove, including the
  dependencies only the orphans need, and asks with the full number.
- The hint about build-only packages left after an AUR build is split into
  short lines, with the command on a line of its own.

## [0.4.14] - 2026-12-24

### Fixed
- A lone `y` line after the transaction: pacman's echo of the answer pala
  gives to its final question is no longer shown.
- *Still running old code* listed services the update never touched (13 on
  a live system): it now only names processes using files of the packages
  this run installed or upgraded.
- Long install-script notes wrapped in the middle of words at the terminal
  edge: they now wrap between words, under the same indent.
- `pala notifier disable` said "turned off" while a timer the system enables
  for every account kept running: it now masks the timer for your account
  (`enable` unmasks it), and `pala notifier status` says "enabled by the
  system for every account".

### Changed
- README: screenshots of the upgrade plan, AUR check, search and history.
- The package ships `pala-check.service` and `pala-check.timer` in
  `/usr/lib/systemd/user`, still off until `pala notifier enable`, which then
  uses them instead of writing copies to `~/.config/systemd/user`.

## [0.4.13] - 2026-12-23

### Added
- `pala -Qu <package>...`: is it outdated? Fresh and without root, through
  `checkupdates` and the AUR, with pacman's output and exit status (0 when
  outdated, 1 when not), so apps can show "update available" without polling
  GitHub. `-Qu` with no package is still plain pacman.
- `pala repo add <name> --server <url> --key <fingerprint|file>`: adds a
  third-party repo such as `[frostlion]`: imports and locally signs its key,
  backs up pacman.conf and appends the section at the end (lowest priority),
  signed packages required. `pala repo list`, `pala repo remove <name>`
  (only sections pala added). No server is built in.
- `:: Your tools: pala 0.4.11 → 0.4.12 · ...` after an update: packages from
  the repos in `my_repos` (default `frostlion`) and those in `my_packages`.

### Docs
- README: *Updating pala*: from the [frostlion] repo, this git repository,
  a release binary, or (later) the AUR.

## [0.4.12] - 2026-12-22

### Added
- The AUR check result is shown again at the end of the run, under
  *Finished successfully*: `:: AUR check: 3 packages, all clean`, or
  `(built anyway)` when you said yes to a warning.

## [0.4.11] - 2026-12-22

### Added
- AUR malware check before every AUR build (install, `-Sua`, `-Syu`): pala
  reads each PKGBUILD, `.install` script, helper script and `.SRCINFO` as
  text and blocks the patterns AUR malware uses (download piped into a shell,
  decoded payloads, `eval` of downloaded code, `/dev/tcp`, files run from
  `/tmp`, exfiltration hosts, `ld.so.preload`, install scripts that
  download), asks (default no) about riskier things (persistence from
  install scripts, setuid, `sudo`, bare IPs, unchecked downloads, encoded
  blobs, a new download site or install script since the last build), and
  prints `AUR check: N packages, all clean` otherwise. `--skip-aur-check`
  overrides, `aur_check = no` turns it off.
- Known-bad packages, attacker accounts and malware indicators from the
  campaign lists of lenucksi/aur-malware-check (GPL-3.0), downloaded at most
  once a day into `/var/lib/pala/aur-intel`; forged accounts are skipped,
  hijacked-then-cleaned packages get a note.
- `pala aur-check [packages]`: check installed AUR packages the same way.
- When aur-malware-check is installed, pala runs it after AUR builds, with
  its log in `/var/log/pala` (the last 30 kept), never in the current folder.
  `aur_forensic = no` turns it off.

## [0.4.10] - 2026-12-21

### Added
- `pala -Sua` (also `-Sau`, `-Su --aur`) updates only the AUR packages, as
  in yay and paru; repo packages are left as they are. Targets after it are
  installed as usual.

## [0.4.9] - 2026-12-20

### Fixed
- `pala -Syu` no longer fails with *unable to satisfy dependency ...* when a
  package it holds back is needed by other upgrades (`libdisplay-info` held
  for an old AUR package, then `mpv` and `wlroots0.20` needing the new one).
  Those upgrades wait too, the rest goes in, and the Blocked table says
  which package waits for what.
- Holding a library back also holds the upgrades that depend on it without
  naming a version, when its library version changes. Before, `-Syu` could
  install a `kwin` built for the new `libdisplay-info` next to the old one.

### Added
- When a leftover blocks an upgrade (installed as a dependency, needed by
  nothing, in no repo), `pala -Syu` offers to remove it, then does the full
  upgrade. It only asks: `--noconfirm` holds packages back instead.

## [0.4.8] - 2026-12-09

### Changed
- The `-z` / `pala log -w` window uses yad when it is installed: Ctrl+F
  searches, Ctrl+G finds the next match, and it opens at the end of the
  run. zenity (no search) is the fallback. With neither, pala offers to
  install yad; with only zenity, it prints a tip.

## [0.4.7] - 2026-12-09

### Changed
- The `-z` / `pala log -w` window is dark. `window_theme = dark | light |
  system` in pala.conf picks it (`system`: your desktop's GTK theme).

## [0.4.6] - 2026-12-09

### Added
- `-z` without zenity installed: at the end of the run pala offers to
  install it (`[Y/n]`, automatic with `--noconfirm` / `-y`), then opens the
  window. It is installed after the run, with fresh sync databases, so
  `pala -Syuz` never makes a partial upgrade. Saying no keeps `pala log`.

## [0.4.5] - 2026-12-09

### Added
- Every transaction's whole output (pacman, hook messages, AUR build
  output) is kept in `/var/log/pala/last.log`, the run before in
  `previous.log`. `pala log` shows it (`--previous`, `-w` for a window).
- `-z` (`pala -Syuz`, `pala -Sz foo`, `pala install -z foo`) opens that
  output in a zenity window when the run ends, so lines that went by too
  fast (a build shows only its latest line) can be read. `popup = errors`
  or `always` in pala.conf does it without `-z`.

### Fixed
- The `ld.so ... libstdbuf.so ... wrong ELF class` line 32-bit hooks
  printed is gone: it came from pala's line buffering, not the package.

## [0.4.4] - 2026-12-09

### Added
- `check = yes|no` option: `no` builds AUR packages with `makepkg --nocheck`
  and leaves out check-only dependencies (the Apache and PHP stack that
  `lib32-libsoup3` pulls in for its tests, for example).
- The plan names dependencies only the build or its tests need (*only needed
  to build the AUR packages: ...*), and after the build pala lists them with
  the command that removes them.
- `remove_makedeps = yes|no` option: remove those build-only dependencies
  right after the build, one by one (a package something else needs is kept).
- `pala why <package>`: why a package is, or would be, installed: install
  reason and what requires it (installed), repo reverse dependencies (not
  installed yet), and which installed AUR packages list it as a runtime,
  build or test dependency, from their current PKGBUILD info.

## [0.4.3] - 2026-12-09

### Added
- `pala -Qua` lists pending AUR updates (`name old -> new`, `-Quaq` for
  names only), so scripts written for paru and yay work. Plain in pipes;
  exits 1 when there are none, like `pacman -Qu`.

## [0.4.2] - 2026-12-07

### Fixed

- `pala -Rns` (and the orphan removal after `-Syu`) failed with "'--nosave'
  and '--print' may not be used together": the plan is now made without
  `--nosave`; the removal itself still uses it.

## [0.4.1] - 2026-12-07

### Fixed

- AUR builds run makepkg with the environment of the terminal you started
  pala from (PATH, MAKEFLAGS …), as paru and yay do: pala saves it before
  re-running itself through sudo, in a file only you can read, removed when
  pala ends. sudo's reset PATH left out `/usr/bin/core_perl`, so builds
  needing `pod2man` (lib32-pcsclite) failed.
- A build that fails on a missing program names the package that has it
  (`pod2man is missing: it comes with perl`).
- One failed AUR build no longer throws away the others: packages that
  built are still installed, builds that need the failed one are skipped,
  and pala names what was not built at the end.

## [0.4.0] - 2026-12-07

The AUR without paru or yay, search across repos and AUR, and clean-up.

### Added

- pala handles the AUR itself, no paru or yay needed: `pala -S pkg` installs
  from the AUR when no repo has it (AUR dependencies are built first, repo
  ones installed first), and `pala -Syu` updates AUR packages, `-git` ones
  included (new upstream commits). PKGBUILDs are cloned to
  `~/.cache/pala/aur` and built with makepkg as your user; the result is
  installed in one pala transaction, recorded in history. Before building,
  pala shows what changed in each PKGBUILD since your last build (all files
  the first time) and asks. Out-of-date and orphaned AUR packages are noted
  in the plan. Option `aur = yes|no` (replaces `aur_helper`; `none` still
  turns the AUR off).
- `pala -Ss` searches the repos and the AUR together; every result shows
  where it is (`extra/…`, `aur/…`), AUR ones with votes and popularity.
- Clean-up after `pala -Syu`, like arch-update: orphan packages (removed
  with `-Rns` in a pala transaction), unused Flatpak runtimes, and cached
  packages that are not installed or older than the installed version
  beyond `cache_keep` (default 1). Each is listed and asked for; `pala clean`
  does it any time (`-y` without asking, `--dry-run` only lists). Option
  `cleanup = yes|no`.
- Flatpak updates run behind pala's progress bar with its install lines
  instead of flatpak's own output (shown only when it fails).

### Changed

- A repo upgrade that waits for an AUR package (`audit` with
  `lib32-audit`) goes into the same pacman transaction as the AUR build,
  instead of the earlier two-step workaround.
- Package optional dependencies: `git` and `base-devel` (AUR builds) instead
  of `paru` and `yay`.

### Removed

- pala no longer calls paru or yay, and the `aur_helper` option is gone
  (`aur_helper = none` is still read as `aur = no`). The history hooks still
  record paru and yay when you run them yourself.

### Fixed

- `pala -Syu` no longer fails in the AUR step when a repo upgrade was held
  back (`audit 4.2.2 breaks dependency 'audit=4.2.1' required by
  lib32-audit`): the held package now goes in with the AUR build.

## [0.3.0] - 2026-12-06

Everything arch-update did, in pala's look.

### Added

- AUR updates in `pala -Syu` through paru or yay (`aur_helper` option), shown
  in the same table with repository `aur` and built as your user after the
  repo upgrade. Their installs are recorded by the hooks (`via pala › paru`).
- Arch News: items not seen yet are shown before `-Syu` (`news` option).
- After an upgrade: `.pacnew`/`.pacsave` files to merge, services still
  running replaced code, and a reboot notice when the running kernel was
  replaced (`after_upgrade` option).
- Update notifier: `pala check [--notify]`, `pala notifier enable|disable`
  (systemd user timer, hourly), critical notifications that stay until closed
  and come back every `remind_hours`, and `pala notice` for a reminder line
  in every new terminal.
- Clicking the notification (or *Update now*) opens a terminal running
  `pala -Syu` (`terminal` option, auto-detected by default). A new reminder
  replaces the previous notification instead of stacking.
- `[options]` section in `pala.conf`.
- The part of a new version that changed is shown in red
  (`9.1.17 → 9.1.`**`18`**), like Nala. Color key `version_diff`.
- Nala-style install log: `Upgrading:  libffi (3.8.3-1.1) over (3.8.2-1.1)`,
  `Running hook: …`, a red unfinished bar part (`bar_empty`, default 160) and
  a green `✔ Finished successfully in …` at the end.
- After an upgrade, `.pacnew` files identical to the file in use are removed,
  and pala offers to run `pacdiff` (with `nvim -d`) and to restart the
  services still running old code. Display managers, dbus, logind and
  gettys are never restarted. Nothing is asked with `--noconfirm`.
- Flatpak updates in `pala -Syu` (system installation as root, your own
  `--user` installation as you), in the same table with repository
  `flatpak` / `flatpak-user`, and counted by `pala check` and the notifier.
  Option `flatpak = yes|no`.
- Merge safety: before any `.pacnew` is removed or merged, the files are
  backed up to `/var/lib/pala/backups/etc-<date>.tar.gz` (last 20 kept,
  `pala backups` lists them). A red box shows the backup, the restore
  commands, and a table with each file, whether you edited it (from
  `pacman -Qii`), the pacdiff key to press and why; boot and login files are
  marked ⚠. No backup, no merge. Full guide: `/usr/share/doc/pala/MERGING.md`.
- `pala diffprog` for pacdiff: your current file on the left, the new one on
  the right (`sudo DIFFPROG="pala diffprog" pacdiff`).
- Blocked upgrades: when a package's upgrade would break another one
  (`installing audit … breaks dependency 'audit=4.2.1' required by
  lib32-audit`), `-Syu` no longer aborts. The package is shown under *Blocked*
  with the reason and held back; everything else is upgraded.

### Fixed

- pacman's reasons for a failed plan (printed on stdout) are shown with the
  error.
- AUR `-git` packages reported as `latest-commit` are upgrades, not
  downgrades.
- A clicked notification's terminal is no longer closed at once by systemd.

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

[Unreleased]: https://github.com/iceM0nger/pala/compare/v0.4.18...HEAD
[0.4.18]: https://github.com/iceM0nger/pala/releases/tag/v0.4.18
[0.4.17]: https://github.com/iceM0nger/pala/releases/tag/v0.4.17
[0.4.16]: https://github.com/iceM0nger/pala/releases/tag/v0.4.16
[0.4.15]: https://github.com/iceM0nger/pala/releases/tag/v0.4.15
[0.4.14]: https://github.com/iceM0nger/pala/releases/tag/v0.4.14
[0.4.13]: https://github.com/iceM0nger/pala/releases/tag/v0.4.13
[0.4.12]: https://github.com/iceM0nger/pala/releases/tag/v0.4.12
[0.4.11]: https://github.com/iceM0nger/pala/releases/tag/v0.4.11
[0.4.10]: https://github.com/iceM0nger/pala/releases/tag/v0.4.10
[0.4.9]: https://github.com/iceM0nger/pala/releases/tag/v0.4.9
[0.4.8]: https://github.com/iceM0nger/pala/releases/tag/v0.4.8
[0.4.7]: https://github.com/iceM0nger/pala/releases/tag/v0.4.7
[0.4.6]: https://github.com/iceM0nger/pala/releases/tag/v0.4.6
[0.4.5]: https://github.com/iceM0nger/pala/releases/tag/v0.4.5
[0.4.4]: https://github.com/iceM0nger/pala/releases/tag/v0.4.4
[0.4.3]: https://github.com/iceM0nger/pala/releases/tag/v0.4.3
[0.4.2]: https://github.com/iceM0nger/pala/releases/tag/v0.4.2
[0.4.1]: https://github.com/iceM0nger/pala/releases/tag/v0.4.1
[0.4.0]: https://github.com/iceM0nger/pala/releases/tag/v0.4.0
[0.3.0]: https://github.com/iceM0nger/pala/releases/tag/v0.3.0
[0.2.2]: https://github.com/iceM0nger/pala/releases/tag/v0.2.2
[0.2.1]: https://github.com/iceM0nger/pala/releases/tag/v0.2.1
[0.2.0]: https://github.com/iceM0nger/pala/releases/tag/v0.2.0
[0.1.0]: https://github.com/iceM0nger/pala/releases/tag/v0.1.0
