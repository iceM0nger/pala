# Handoff note for the main project bot

Written 2026-12-09 by Claude, in a claude.ai chat session with the owner
(iceM0nger). It is a one-off note, not documentation: delete it once the
points below are checked, or fold what is useful into docs/PLAN.md.

## Why these changes were made

`pala -Syu` showed a surprise "Installing" list: apache, php, php-apache,
hypercorn, nasm, python-quart, python-flask and friends. Tracing it showed no
repo package wanted them. They came from the AUR packages being updated:

- `lib32-libsoup3`: `python-quart` (makedepends), `apache` + `php-apache`
  (checkdepends, for its test suite)
- `lib32-libvpx`, `lianli-linux-git`: `nasm` (makedepends)

pala put make, check and runtime dependencies in one list, ran the tests, and
never said which was which. The owner asked for the missing pieces to be
added.

## What changed (all uncommitted, in the working tree)

| File | Change |
|---|---|
| `src/settings.rs` | New options `check` (default `yes`) and `remove_makedeps` (default `no`), with a test |
| `src/aur.rs` | `resolve()` leaves out `check_depends` when `check = no`. New field `AurPlan::build_only`: new dependencies (repo or AUR) needed only by make/check, never by a runtime dependency list |
| `src/aurbuild.rs` | `--nocheck` passed to makepkg when `check = no`. New `build_only_leftovers()` after a fully successful build: names the build-only packages and the removal command, or removes them one by one with `pacman -Rns --noconfirm` when `remove_makedeps = yes` |
| `src/main.rs` | Prints "only needed to build the AUR packages: ..." under the plan total; new subcommand `pala why <pkg>` |
| `src/why.rs` (new) | `pala why`: `-Qi` (installed), `-Sii` (not installed yet), and the AUR RPC for installed foreign packages (runtime / build only / tests only) |
| `README.md`, `pala.conf`, `CHANGELOG.md` | documented under Unreleased |

## NOT verified: please do this first

The session had no Rust toolchain and no way to install one, so **nothing was
compiled, formatted or tested.** The edits were written carefully against the
existing code, but run, in this order:

```bash
cargo fmt
cargo clippy --locked -- -D warnings     # CI uses -D warnings
cargo test --locked
```

Then try it for real:

```bash
pala -Syu --dry-run          # does the "only needed to build" line appear?
pala why nasm php-apache     # installed and not-installed cases
# check = no in ~/.config/pala/pala.conf, dry-run again:
# apache / php-apache / php should be gone from the plan
```

Spots most likely to need a touch-up:

- `src/why.rs`: the `field()` parser for wrapped `Required By` lines (unit
  test included) and the `let ... else { continue }` expression.
- `src/aur.rs` `resolve()`: `runtime` is decided by an exact string match of
  the dependency against `p.depends`; versioned deps (`foo>=1.2`) rely on
  `pacman -T` echoing the dependency string back unchanged.
- `src/aurbuild.rs`: `build_only_leftovers()` shell-out and its output lines.

## Known limits and design choices

- `build_only` only lists the *direct* make/check dependencies. Their own
  dependencies (apache under php-apache, hypercorn under python-quart) are
  pulled in by pacman and go away with `-Rns` of the direct one, when nothing
  else needs them.
- The removal does not set `PALA_TX`, so the pacman hook records it in
  history as an outside pacman transaction (undo works, and it is visible).
  Change that if you would rather have it as a pala-owned step.
- `remove_makedeps` defaults to `no` on purpose. Flip the default only if
  the owner wants paru's `--removemakedepends` behaviour everywhere.
- `pala why` asks the AUR about *installed* AUR packages only (current
  PKGBUILD info, so it also shows what a pending update would add). It does
  not resolve AUR packages you have not installed.

## Ideas not done

- `-Sua` / `-Qua`-style yay and paru shorthands beyond `-Qua`.
- `pala why` for a package that is only in a pending transaction, with the
  full chain (php -> php-apache -> lib32-libsoup3).
- Label each row of the AUR plan table itself (runtime / build / test),
  not only the extra line under the total.
- Version 0.4.4 is already bumped in Cargo.toml, Cargo.lock, CHANGELOG.md and
  packaging/arch/PKGBUILD, but not committed, tagged or pushed. After the tag
  exists, the usual `AUR: pala-pacman 0.4.4` commit (packaging/aur PKGBUILD
  and .SRCINFO, with the new tarball checksum) is still to do.

## For the next session

The owner talks to Claude in the chat and wants things *added* when they are
clearly good, not asked about first. They prefer `pala` commands everywhere
instead of pacman, yay or paru. They build and test on their own CachyOS
machine; a chat sandbox cannot run pacman.
