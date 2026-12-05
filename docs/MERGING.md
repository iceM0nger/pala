# Merging .pacnew and .pacsave files safely

This file is installed at `/usr/share/doc/pala/MERGING.md`.
Read it with `less /usr/share/doc/pala/MERGING.md`.

## What these files are

When a package update ships a new version of a config file in `/etc` and you
have edited your copy, pacman keeps **your** file and writes the new one next
to it as `name.pacnew`. Nothing has changed on your system yet: your file is
still the one in use.

`name.pacsave` is your old config, kept after its package was removed (or
after the package stopped treating it as a config file).

## Backups: made before anything changes

Before pala removes or merges anything, it saves every listed file (and the
file it belongs to) into a compressed archive:

```
/var/lib/pala/backups/etc-YYYY-MM-DD_HHMMSS.tar.gz
```

The last 20 backups are kept. List them with:

```
pala backups
```

If the backup fails, pala does not touch any file and does not offer the merge.

## Something went wrong: restore

Restore **one** file (the path has no leading `/`):

```
sudo tar -xzf /var/lib/pala/backups/etc-…tar.gz -C / etc/mkinitcpio.conf
```

Restore **everything** in the backup:

```
sudo tar -xzf /var/lib/pala/backups/etc-…tar.gz -C /
```

See what a backup holds:

```
tar -tzf /var/lib/pala/backups/etc-…tar.gz
```

If the system no longer boots after a change to `mkinitcpio.conf`, `fstab`,
`crypttab` or the boot loader config: boot an Arch ISO, mount your root
partition on `/mnt`, run the restore with `-C /mnt` and the backup path under
`/mnt`, then `arch-chroot /mnt mkinitcpio -P`.

## The pacdiff keys

pacdiff asks one question per file:

| Key | What it does | When to use it |
|-----|--------------|----------------|
| **V** | Opens both files side by side: **left your file, right the new one** | Always first, when unsure |
| **R** | Removes the `.pacnew`, **your file stays as it is** | You edited the file and want to keep your settings (safe) |
| **O** | Replaces your file with the new one; **your edits are lost** | You never edited the file |
| **M** | Merges both automatically | Only if you know the file well; check the result |
| **S** | Skips this file, asks again next time | Decide later |
| **Q** | Quits pacdiff | |

For a `.pacsave` of a removed package, **R** (remove) is the usual answer.

## How to tell R from O

pala's table shows the **Edited?** column. It comes from pacman, which keeps a
checksum of every config file as the package shipped it:

```
pacman -Qii pacman | grep -A20 'Backup Files'
```

- `MODIFIED   /etc/pacman.conf`: you (or a tool) changed it. Look with **V**,
  then usually **R**, and copy wanted new lines by hand (see below).
- `UNMODIFIED /etc/…`: you never touched it. **O** is safe.

Files marked ⚠ in the table (`mkinitcpio.conf`, `fstab`, `crypttab`,
`pacman.conf`, `sudoers`, `passwd`/`shadow`/`group`, boot loader and login
files) decide whether the system boots or lets you log in. When unsure,
press **R**: keeping the file that works today is always safe.

## In the nvim diff (V)

| Keys | Action |
|------|--------|
| `]c` / `[c` | next / previous difference |
| `do` | take the block from the other side (here: from the new file) into yours |
| `dp` | put your block into the other side |
| `:wqa` | save and leave |
| `:qa!` | leave without changing anything |

Your file is the left window. Change only the left window, save with `:wqa`,
then answer **R** to drop the `.pacnew`.

## Without pala

```
sudo DIFFPROG="pala diffprog" pacdiff
```

pacdiff alone does **not** make a backup. Make one first:

```
sudo tar -czf /root/etc-before-merge.tar.gz /etc
```
