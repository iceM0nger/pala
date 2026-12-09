# pala — a Nala-style frontend for pacman

`pala` wraps pacman; it never touches libalpm or the databases directly.
pacman stays the source of truth for dependency resolution, signatures,
hooks and `/etc/pacman.conf`.

## Commands

pacman syntax, Nala-style output (`pala` is to pacman what `nala` is to apt):

| You type | What happens |
|---|---|
| `pala -Syu` / `pala -Syyu` | refresh (forced with `yy`), then a pala upgrade |
| `pala -S pkg`, `pala -Rns pkg`, `pala -U file` | pala transaction |
| `pala -Sy` / `pala -Syy` | refresh only, with a spinner |
| `pala -Ss`, `-Si`, `-Q*`, `-Sc`, `-F`, `-D`… | handed to pacman unchanged (sudo only where needed) |

Word commands still work: `pala upgrade`, `install`, `remove`, `history [info|undo]`.
`--dry-run` on any transaction only shows what would change.

## Config

Colors live in `pala.conf` (see the commented example in this repo).
Read in order, later wins: `/etc/pala.conf`, `~/.config/pala/pala.conf`
(the real user's, even under sudo), `$PALA_CONF`. A color is a name,
`#rrggbb`, a 0-255 palette number, or `none`.

## How a transaction runs

1. **Resolve**: `pacman <op> --print --print-format '%n\t%v\t%r\t%s\t%l'`
   gives the full target list (deps included) without root.
   Current versions come from `pacman -Q`, installed sizes from
   `pacman -Si repo/name`, `pacman -Qi` and `pacman -Qip <file>`.
   Versions are compared with a Rust port of alpm's `vercmp`.
2. **Show**: framed tables (Installing / Upgrading / Downgrading /
   Reinstalling / Removing) plus totals: download size and disk change.
3. **Confirm**: `[Y/n]`, skipped with `-y`. `--dry-run` stops here.
4. **Download**: pala fetches the packages itself, in parallel
   (`ParallelDownloads` from `pacman-conf`), into the first `CacheDir`, with
   fallback to every `Server` of the repo and best-effort `.sig` files.
   Anything that fails is left for pacman to fetch.
5. **Run**: `stdbuf -oL pacman <op> --noconfirm --noprogressbar`. pala reads
   pacman's `installing foo...` / hook lines and draws its own progress bar.
   pacman finds the packages already in its cache and still checks them.
6. **Record**: the step goes into `/var/lib/pala/history.json`.
7. **Summary**: time taken, bytes downloaded, disk space change.

`upgrade` runs `pacman -Sy` first, then `-Su`, so it is a full `-Syu`, never
a partial upgrade.

## History and undo

`history undo <id>` reverses an entry:

| Recorded action | Undo |
|---|---|
| installed | `pacman -R` |
| removed | `pacman -U` from the cache if the old file is there, else `pacman -S` |
| upgraded / downgraded | `pacman -U <old version from the cache>`, skipped with a warning if it was cleaned |

Removals run first, then restores, so swaps between conflicting packages undo
cleanly.

## MVP (done)

- `install`, `remove` (`-s` recursive), `upgrade`, `history [info|undo]`
- `-y/--assume-yes`, `--dry-run`, re-execs itself through `sudo` when needed

## Next

- Show packages pacman removes because of conflicts or `replaces`
  (`--print` does not list them)
- Resume partial downloads (`Range`) and pick the fastest mirror
- Shell completions (`clap_complete`)
- More yay/paru shorthands beyond `-Qua` (`-Sua` ...)
- `pala why` for a package only in a pending transaction, with the full
  chain (php -> php-apache -> lib32-libsoup3), and for AUR packages not
  installed yet
- Label each row of the AUR plan table (runtime / build / test), not only
  the line under the total
- `build_only` lists only direct make/check dependencies; their own
  dependencies go with `-Rns` of the direct one
- The build-only removal runs without `PALA_TX`, so history records it as an
  outside pacman transaction; make it a pala-owned step
