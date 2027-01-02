<div align="center">

# pala

### A new fresh look for pacman

What [Nala](https://gitlab.com/volian/nala) is to apt, **pala** is to pacman:
the same commands you already know, with a clean, colorful view of every transaction.

[![Latest release](https://img.shields.io/github/v/release/iceM0nger/pala?label=latest)](https://github.com/iceM0nger/pala/releases/latest)
[![CI](https://github.com/iceM0nger/pala/actions/workflows/ci.yml/badge.svg)](https://github.com/iceM0nger/pala/actions/workflows/ci.yml)

[What's new](#whats-new) · [Install](#install) · [Changelog](CHANGELOG.md)

![pala -Syu](docs/demo.svg)

</div>

---

pala **wraps pacman, it does not replace it**. pacman still resolves dependencies,
checks signatures, runs hooks and reads `/etc/pacman.conf`. pala shows you what
will happen, downloads in parallel, draws the progress and remembers what changed.

Built for Arch Linux and CachyOS.

## What's new

- **0.4.18** (2027-01-02): repos can be offered at the first run, signing key
  included; a private repo you have no access to is left commented out.
  `pala repo check` tests every repo and changes nothing.
- **0.4.17** (2026-12-28): questions, hints and help name pala commands.
- **0.4.16** (2026-12-26): a database that failed to sync is shown as failed,
  and pala explains when a mirror is only half updated.

Everything else is in the [changelog](CHANGELOG.md).

## Screenshots

pala's own output, with sample packages.

**An upgrade that would break something is held back, the rest goes on**

![pala -Syu --dry-run](docs/screenshots/plan.svg)

**AUR packages are checked for malware before anything is built**

![pala aur-check](docs/screenshots/aur-check.svg)

**One search for the repos and the AUR** (list shortened)

![pala -Ss ripgrep](docs/screenshots/search.svg)

**Every transaction is remembered, and can be undone**

![pala history](docs/screenshots/history.svg)

## Features

- **pacman syntax**: `pala -Syu`, `pala -S pkg`, `pala -Rns pkg`, `pala -U file`.
  Everything else (`-Si`, `-Q*`, `-Sc`, `-F`, `-D` …) goes straight to pacman.
- **AUR built in**: `pala -S pkg` installs from the AUR when the repos don't
  have it (AUR dependencies included), `pala -Syu` updates AUR and `-git`
  packages, `pala -Ss` searches the repos and the AUR together. No paru or
  yay needed: pala builds with makepkg as your user and installs in one
  transaction, with its own tables and progress bars. Before a build it shows
  what changed in the PKGBUILD since your last build (all files the first
  time).
- **AUR malware check**: before anything is built, pala reads every PKGBUILD
  and install script as text and stops on the tricks AUR malware uses
  (download piped into a shell, hidden payloads, install scripts that
  download as root, Discord or Telegram exfiltration, `ld.so.preload` ...)
  and on known-bad packages and attacker accounts. `pala aur-check` checks the
  AUR packages you already have.
- **Clear plans**: aligned sections for *Installing*, *Upgrading* (`old → new`),
  *Downgrading*, *Reinstalling* and *Removing*, with repo and size, then one
  *Total* line: package counts, download size and disk change.
- **Nothing hidden**: packages pacman leaves alone get their own sections:
  *Warning* (installed version newer than the repo), *Held back*
  (`IgnorePkg`/`IgnoreGroup`) and *Skipped* (`--needed`).
- **Upgrades that don't stop**: when one package would break another (repos
  briefly out of step, like `audit` vs `lib32-audit`), pala shows it under
  *Blocked* with the reason, holds it back and upgrades the rest, where pacman
  and arch-update abort.
- **One update command**: `pala -Syu` shows unread **Arch News**, upgrades the
  repos, then the **AUR**, then **Flatpak**, all in one table, then helps
  with `.pacnew` files, services and clean-up.
- **After the upgrade**: `.pacnew` files identical to your config are removed,
  the rest can be merged right away with `pacdiff`, after an automatic
  backup and under a red help box (what each key does, which files are
  risky, how to restore; full guide in [docs/MERGING.md](docs/MERGING.md));
  services still running old code can be restarted with one key (never the
  display manager or anything that would end your session); a reboot notice
  when the kernel was replaced.
- **Clean-up after the upgrade**: orphan packages, unused Flatpak runtimes,
  and cached packages that are not installed or older than the installed
  version (one old version is kept for downgrades), each listed and asked
  for; `pala clean` any time.
- **Update notifier**: hourly checks with a notification that stays until you
  close it, reminders while updates wait, and a line in every new terminal.
- **Live repo sync**: every repo listed as ✓ up to date, ↓ updated or ✗ failed.
  When a signature does not match because a mirror is half updated, pala names
  the likely mirror and the line to turn off.
- **Third-party repos**: `pala repo add` with its signing key, `pala repo check`
  to test them all, and repos a package offers are asked about once.
- **Parallel downloads** into pacman's cache, following `ParallelDownloads`,
  with fallback to every mirror of the repo.
- **Framed progress bars** for downloads and installs, full terminal width.
- **History and undo**: `pala history`, `pala history info <id>`, `pala history undo <id>`.
- **Catches everything**: pacman hooks record transactions from plain pacman,
  paru, yay, arch-update, pamac … in the same history, with who started them.
- **Summary**: time taken, data downloaded, disk space used or freed.
- **Lock handling**: waits while another package manager runs, offers to remove
  a stale `db.lck`.
- **Your colors**: every color can be changed in `pala.conf`.

## Install

### Arch / CachyOS package

```bash
git clone https://github.com/iceM0nger/pala.git
cd pala/packaging/arch
makepkg -si
```

This installs `/usr/bin/pala`, the default config in `/etc/pala.conf`, the
pacman hooks and the docs.

Optional, for the features that need them:

| Package | For |
|---|---|
| `git`, `base-devel` | AUR packages (clone and build) |
| `pacman-contrib` | update checks (`checkupdates`) and `pacdiff` |
| `libnotify` | desktop notifications |
| `yad` | `-z`: the whole output of a run in a window you can search with Ctrl+F (pala offers to install it the first time; `zenity` works too, without search) |
| `flatpak` | Flatpak updates and clean-up |

### Release binary

Download `pala-<version>-x86_64-linux.tar.gz` from
[Releases](https://github.com/iceM0nger/pala/releases), then:

```bash
tar xf pala-*-x86_64-linux.tar.gz
sudo install -Dm755 pala-*/pala /usr/local/bin/pala
sudo pala hook install   # optional: record pacman/paru/yay/arch-update runs too
```

### From source

```bash
cargo build --release
sudo install -Dm755 target/release/pala /usr/local/bin/pala
```

## Updating pala

pala never updates itself: it is a package like any other, so the way you
installed it is the way you update it.

### From the [frostlion] repo (recommended)

The [frostlion] pacman repo carries pala and the other FrostLion tools
(ViRSHadmin, DLSS5-VKLayer …), built and signed for every release. Add it
once:

```bash
sudo pala repo add frostlion --server '<frostlion server>/frostlion/repo/$arch' --key <frostlion signing key>
```

`<frostlion server>` and the key fingerprint (or key file) come from the
FrostLion server you use; the repo gets a public address at the FrostLion
beta, and this page will name it then. Then install pala from it once:

```bash
sudo pala -Syu pala
```

From then on every `pala -Syu` updates pala together with the rest of the
system, and the summary names it:

```
:: Your tools: pala 0.4.12 → 0.4.13
```

To ask whether a new pala is waiting, without root and without updating:

```bash
pala -Qu pala
```

`sudo pala repo remove frostlion` takes the repo out again (pala stays
installed).

### From this git repository

If you installed with `packaging/arch` (above), pull and build again:

```bash
cd pala
git pull
cd packaging/arch
makepkg -sif
```

`-f` rebuilds even when an older package file is still in the folder.
`pala --version` shows what you run now; the
[CHANGELOG](CHANGELOG.md) says what changed.

### Release binary

Download the new `pala-<version>-x86_64-linux.tar.gz` from
[Releases](https://github.com/iceM0nger/pala/releases) and install it over
the old one, as above.

### AUR

Once AUR registration reopens, `pala-pacman` will be on the AUR, and
`pala -Syu` will update it like any AUR package.

## Usage

| Command | What it does |
|---|---|
| `pala -Syu` | refresh and upgrade the system |
| `pala -Syyu` | force-refresh, then upgrade |
| `pala -S neovim` | install |
| `pala -S --needed base-devel` | install, skip what is up to date |
| `pala -Rns neovim` | remove with unneeded deps and config files |
| `pala -U ./pkg.pkg.tar.zst` | install a local package |
| `pala -S spotify` | install from the AUR (when no repo has it) |
| `pala -Ss vim` | search the repos and the AUR; each result shows where it is |
| `pala -Sua` | update only the AUR packages, as yay and paru do (`pala -Syu` updates everything, and is the safer habit) |
| `pala aur-check` | check the installed AUR packages for malware (also before every AUR build) |
| `pala -Qu <package>...` | is it outdated? `name old -> new`, exit 0 if so, 1 if not; fresh and without root (see below) |
| `pala repo add <name> --server <url> --key <key>` | add a third-party repo such as `[frostlion]` (`pala repo list`, `pala repo remove <name>`) |
| `pala repo check` | does every repo answer and let you in? changes nothing |
| `pala repo setup` | ask again about repos offered on this system (`--dry-run` only shows) |
| `pala -Qua` | list pending AUR updates, `name old -> new` (`-Quaq`: names only), as paru and yay do |
| `pala -Si bash`, `pala -Qi bash` … | passed straight to pacman |
| `pala why nasm` | why a package is (or would be) installed: what needs it in the repos, and which installed AUR packages list it as a runtime, build or test dependency |
| `pala history` | list past transactions |
| `pala history info 3` | what transaction 3 changed |
| `pala history undo 3` | reverse transaction 3 |
| `pala check` | look for repo, AUR, Flatpak and news updates, install nothing |
| `pala notifier enable` | check every hour and notify (as your user, no sudo) |
| `pala notice` | one-line reminder for your shell (see below) |
| `pala clean` | remove orphans, unused Flatpak runtimes and old cached packages (asks first) |
| `pala -Syuz` | upgrade, then open everything it printed (pacman, hooks, AUR builds) in a window (Ctrl+F searches, Ctrl+G finds the next match); `-z` works with any transaction |
| `pala log` | the whole output of the last transaction (`--previous`: the one before, `-w`: in a window) |
| `pala backups` | config backups made before merging .pacnew files, and how to restore |
| `sudo DIFFPROG="pala diffprog" pacdiff` | merge .pacnew files: your file left, the new one right |
| `pala hook` | are the history hooks installed? |
| `sudo pala hook install` / `uninstall` | add / remove the hooks by hand |

Add `--dry-run` to any transaction to see the plan without changing anything.
`--noconfirm` / `-y` skips the question.

Prefer words? `pala install`, `pala remove`, `pala upgrade` work too.

pala re-runs itself with `sudo` when a command needs root.

## Update notifier

```bash
pala notifier enable
```

A systemd user timer runs `pala check --notify` every hour. When updates wait you
get a notification that stays on screen until you close it, and it comes back
every `remind_hours` (default 3) while they still wait, or at once when new
ones arrive. **Click it** (or *Update now*) to open a terminal running
`pala -Syu`; set `terminal` in `pala.conf` if the right one is not picked. For a reminder in every new terminal, add to `~/.zshrc`:

```zsh
command -v pala >/dev/null && pala notice
```

With Powerlevel10k, put it at the very top, **above** the instant-prompt
block: p10k warns about any output after that block. `pala notice` only reads
a small file, so it costs nothing at startup.

```
:: 4 updates waiting (1 AUR) · 1 Arch News · run pala -Syu
```

Repo checks use `checkupdates` (pacman-contrib), so the system databases are
never touched. `pala notifier disable` turns it off.

Some systems turn the notifier on for every account (the package links the
timer into `/usr/lib/systemd/user/timers.target.wants`). There
`pala notifier disable` masks the timer for your account, `pala notifier
enable` unmasks it, and `pala notifier status` says whether the system or
you turned it on. pala's own package ships the units in
`/usr/lib/systemd/user` but leaves them off.

## Configuration

Colors live in `pala.conf`. Files are read in this order, later ones win:

1. `/etc/pala.conf`
2. `~/.config/pala/pala.conf` (also found when pala runs through sudo)
3. `$PALA_CONF`

```ini
[colors]
name        = #3355ff
old_version = #e5c07b
new_version = #1e8c1e
repo        = #a040f0
size        = #ff66d9
frame       = #8ab43c
```

A color is a name (`red`, `dark_green`, `purple` …), `#rrggbb`, a palette
number `0-255`, or `none`. See [`pala.conf`](pala.conf) for every key.

```ini
[options]
aur           = yes    # AUR install, updates and search
cleanup       = yes    # after -Syu: orphans, unused Flatpaks, old cache
check         = yes    # AUR builds run the package's tests; no = makepkg --nocheck, no test-only deps
remove_makedeps = no   # remove build-only dependencies once the AUR packages are built
cache_keep    = 1      # old versions kept in the cache
flatpak       = yes    # Flatpak updates too
news          = yes    # Arch News before -Syu
after_upgrade = yes    # .pacnew, services, reboot
remind_hours  = 3      # notifier reminders
terminal      = auto   # opened from the notification
```

## How it works

1. `pacman --print` gives the full plan (dependencies included), without root.
2. pala adds versions, sizes and the packages pacman would skip, and shows the plan.
3. Packages are downloaded in parallel into pacman's cache.
4. `pacman --noconfirm` runs the transaction; pala turns its output into the progress bar.
5. The result is saved to `/var/lib/pala/history.json`.

### History from other tools

Two pacman hooks run around every transaction, whoever starts it.
`pala hook pre` saves the installed versions; `pala hook post` compares and
saves the changes, labelled with the command and the frontend that ran it:

```
 ID  Command                                           Date and Time        Altered
 2   pacman -Syu --noconfirm · via arch-update › paru  2026-12-04 11:07:35  5
 1   pala -Syu                                         2026-12-04 09:12:03  31
```

pala's own transactions are skipped by the hooks, so nothing is recorded twice.
AUR packages show with repository `local`.

### AUR

PKGBUILDs are cloned to `~/.cache/pala/aur/<package>` and built there with
`makepkg` as your user (never as root). After the plan, pala lists each
PKGBUILD as *new*, *changed since your last build* or *unchanged*, offers to
show the changes in `less`, and asks before building. A failed build shows
its last lines and the full log (`/tmp/pala-build-<package>.log`); nothing
is installed then. Repo dependencies are installed first, AUR dependencies
are built first, and new dependencies are marked as such. A repo upgrade held
back because an AUR package pins the old version (`audit` and `lib32-audit`)
goes in together with that package's new build.

`-git` packages are updated when their upstream branch has new commits.

Dependencies only the build needs (make and check dependencies) are named in
the plan (*only needed to build the AUR packages*) and stay installed as
dependencies; pala names them again after the build with the command that
removes them. With `remove_makedeps = yes` pala removes them itself right
after the build (one by one, so one that something else needs is kept).
`check = no` skips the package's test suite (`makepkg --nocheck`) and leaves
out the dependencies only the tests need: the Apache and PHP stack that some
packages pull in just to run their tests, for example. `pala why <package>`
shows who needs a package, repo and AUR.

### Is my package outdated? (for apps)

`pala -Qu <package>...` answers like `pacman -Qu`: `name old -> new` for each
outdated package (`-Quq`: names only), exit status 0 when one is outdated and
1 when none is. Unlike pacman it is fresh: `pacman -Qu` reads the sync
databases of the last root `-Sy`, which can be days old, while pala asks
`checkupdates` (pacman-contrib), which refreshes a private copy as your user,
and the AUR for AUR packages. No root needed, so a program can run it to show
"update available" instead of polling GitHub:

```bash
pala -Qu virshadmin && echo "an update is waiting: pala -Syu"
```

`pala -Qu` with no package named is still plain `pacman -Qu`.

### Third-party repos

`pala repo add <name> --server <url> --key <fingerprint or key file>` adds a
repo without editing pacman.conf by hand. It imports the signing key and
signs it locally (`pacman-key`), saves a backup of pacman.conf
(`/etc/pacman.conf.pala-<time>`), and appends the section at the end, so the
repo has the lowest priority: it can add packages, never replace ones from
core or extra. Packages must be signed by that key (`SigLevel = Required
DatabaseOptional`; `--siglevel` changes it, and an unsigned repo needs
`--siglevel 'Optional TrustAll'` spelled out). `pala repo list` shows the
repos, `pala repo remove <name>` removes one that pala added (others: edit
pacman.conf). Then `pala -Syu` loads it.

`pala repo check` tests whether every repo answers and lets you in. It changes
nothing and needs no root.

**Repos offered at the first run.** A package (or you, as the admin) can offer
a repo with a file in `/usr/share/pala/repos.d/` or `/etc/pala/repos.d/`:

```ini
[example]
about       = Example tools
server      = https://repo.example.org/$arch
key         = /usr/share/pacman/keyrings/example.gpg
fingerprint = 3F1E2A4B5C6D7E8F9A0B1C2D3E4F5A6B7C8D9E0F
siglevel    = Required DatabaseOptional
access      = members        # a private repo; leave out for an open one
```

The next `pala -Syu` in a terminal asks once whether to add it, and imports the
key only if it has that fingerprint. For a private repo pala asks whether you
have access. Without access, or when the repo does not answer, its section is
written commented out, because one dead repo stops every update. Later,
`sudo pala repo setup` asks again and turns it on.

After an update, pala names your own tools again under the summary:
`:: Your tools: pala 0.4.11 → 0.4.12 · virshadmin 1.2 → 1.3`. Your tools are
the packages from the repos in `my_repos` (default: `frostlion`) and the
packages in `my_packages` (AUR ones too).

### AUR malware check

AUR packages are scripts anyone can upload, and in 2025 and 2026 several waves
of fake or hijacked AUR packages shipped downloaders, info-stealers and
rootkits. Before a build, pala reads the files of each package (PKGBUILD,
`.install` scripts, helper scripts, `.SRCINFO`) as plain text, never running
them, and prints one line: *AUR check: 3 packages, all clean*.

| Level | When | What pala does |
|---|---|---|
| blocked | a download piped into a shell; decoded code run by a shell or `eval`; `/dev/tcp`; files run from `/tmp`; Discord webhooks, Telegram bots, paste sites, `.onion`; `ld.so.preload`; install scripts that download (they run as root); known malware indicators; a known-bad package or a confirmed attacker account | stops, with the file and line of each hit |
| check it | install scripts that set up services, cron or shell start-up files; setuid bits; `sudo`; downloads in `package()`; bare IP addresses; downloads without a checksum; long encoded blobs; a new download site or a new install script since your last build; an account under watch | shows the lines and asks *Build anyway? [y/N]* (`--noconfirm` answers no) |
| note | a real package that was hijacked in a past wave and cleaned since | one line |

Read the lines it shows. If you trust the package anyway, run the same command
again with `--skip-aur-check`. `aur_check = no` in pala.conf turns the check
off.

The known-bad packages, attacker accounts and indicators come from the
campaign lists of [aur-malware-check](https://github.com/lenucksi/aur-malware-check)
by lenucksi (GPL-3.0). pala downloads them at run time, at most once a day,
into `/var/lib/pala/aur-intel`, and has a small built-in set of indicators
for when it is offline. Accounts the lists mark as forged (a real
maintainer's name on an attacker's commits) are not held against anyone.

`pala aur-check` checks the AUR packages you have installed, or the ones you
name: from their last build in pala's cache, or the AUR's current files. It
exits with 1 when something needs a look. When
[aur-malware-check](https://github.com/lenucksi/aur-malware-check) itself is
installed, pala runs it after AUR builds (and with `sudo pala aur-check`) to
look at the system too, with its log in `/var/log/pala/aur-check-<time>.log`
(the last 30 kept). `aur_forensic = no` turns that off.

More detail in [docs/PLAN.md](docs/PLAN.md).

## License

[MIT](LICENSE)
