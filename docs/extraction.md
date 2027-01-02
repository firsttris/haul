---
description: >-
  Haul extracts RAR, 7z and ZIP after the download: archive passwords, multi-part sets and the Done view.
---

# Extraction

When all downloads of a package are done, Haul extracts its archives into the package folder, with
progress in percent. It needs `unrar` and `7z` (`7zz`, `7za` and `unar` are found too): the image and the
[AppImage](installation.md#desktop-appimage) have them, elsewhere install them on `PATH`.
**Settings → Extraction** shows which were found.

With **Extract each archive as soon as its parts are there** on, a package with several
archives extracts the first while the others still load.

## What is extracted

RAR (also RAR5, `.partN.rar`, `.rar`/`.r00`), 7z, ZIP and split archives (`.7z.001`, `.zip.001`).

- A package extracts only what it downloaded itself, even if packages share a folder.
- Archives inside archives are extracted too, up to eight levels. If one fails, Haul reports it and
  keeps the outer archive for a retry.
- Archives that came out together with a program (`.exe`, `.msi`, `.bat`) stay packed: it may need
  them.
- A failed archive does not hold up the others; the package names the ones left.

Haul checks each result against the archive's list (file count, sizes, names where possible). An
incomplete extraction fails and keeps the archive. If `unrar` cannot create the folders or leaves files
out, Haul retries without folders and moves the files back; where the list shows paths only as `?`,
they stay flat in the package folder.

## The queue

- One archive at a time over all packages, or two with **Archives extracted at a time**, never two in one
  folder. A change applies at once, running
  extractions go on. One waiting for your password lets others pass.
- A package that only waits for its turn says *Waiting to extract* under **Downloads**.
- An archive shared by two packages is extracted once if it is deleted afterwards.
- Deleting a package ends its extraction; *Remove finished* does not.
- Running and waiting extractions start again after a restart of Haul.
- An extractor that reads, writes and prints nothing for 30 minutes is stopped with an error (Linux and
  Docker). A slow disk or NAS is not affected.

## Disk space

Haul first adds up the file sizes in the archive. If they do not fit, it extracts nothing and says how
much is needed and free; a smaller archive of the package is still extracted. Leftovers from a killed
Haul are removed first. An archive with encrypted file names or a comment is simply tried, as its list
cannot be trusted.

## Incomplete archives

Haul does not extract an incomplete archive:

- a part is still downloading, even in another package of the same folder (the automatic start waits);
- a part is missing from the numbering (`part01`, `part03`);
- the last RAR part says another follows, as with a lone `part01.rar`.

The package shows what is missing, for example "archive incomplete, missing: Photos.part02.rar".

## Archive passwords

Haul tries, in this order:

1. no password,
2. the package's password (link grabber or Click'n'Load),
3. the archive's name,
4. the list under **Settings → Extraction → Archive passwords**.

In one run, also a manual one, the last password that worked in the package is tried first, and none
twice. The password that opened an archive moves to the top of the saved list.

If none fits, Haul asks in the banner at the top, up to three times (you can turn this off). An
unanswered question is not repeated for the package's other archives. A damaged, unencrypted archive
gets no more passwords.

## Settings

| Setting | Default |
|---|---|
| Extract finished packages automatically | on |
| Extract each archive as soon as its parts are there | off |
| Archives extracted at a time (1 or 2) | 1 |
| Delete archives after successful extraction | off |
| Remove the downloads from the list after successful extraction | off |
| Ask for the archive password when none fits | on |

**Extract each archive as soon as its parts are there**:

- works one archive at a time;
- an archive that does not open yet is tried again at the end; only then Haul asks or shows an error;
- a split archive (`.7z.001`) waits while some file names in the package are still unknown;
- with *Delete archives after successful extraction*, the package needs less disk space.

**Removing the downloads** takes only the extracted archive parts off the list (an `.nfo` stays, an
empty package disappears). The files on disk stay.

With `POST /api/links`, a program can set `autoExtract`, `deleteArchives`, `removeArchiveDownloads` and
`askArchivePassword` (`true`/`false`) for its package alone; what it leaves out follows the settings.

## The Done view

**Done** shows the done folder as it is on disk, with each package's state: extracted, archives left,
error, or not from Haul. Select entries to:

- **Extract** (any part extracts its whole set, into the same folder),
- move them or create a folder,
- delete the archives or the entries.

## Troubleshooting

The error message names every extractor tried, with its exit code or signal and error lines. The full
output is in the server log.
