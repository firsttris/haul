# Extraction

When all downloads of a package are done, Haul extracts its archives into the package folder with
`unrar` and `7z` (both are in the image and in the [AppImage](installation.md#desktop-appimage)), with
progress in percent.

With **Extract each archive as soon as its parts are there** on, it does not wait for the whole package:
the first episode of a season is extracted while the others still load.

- [What is extracted](#what-is-extracted)
- [The queue](#the-queue)
- [Disk space](#disk-space)
- [Incomplete archives](#incomplete-archives)
- [Archive passwords](#archive-passwords)
- [Settings](#settings)
- [The Done view](#the-done-view)
- [Troubleshooting](#troubleshooting)

## What is extracted

RAR (also RAR5 and multi-part `.partN.rar` or `.rar`/`.r00`), 7z, ZIP and split archives (`.7z.001`,
`.zip.001`). Each package extracts only the archives it downloaded itself, so packages that share a
folder do not get in each other's way. Haul also opens archive sets produced by an extraction,
including sets in its subfolders, up to eight levels of nesting. If a nested set fails, Haul
reports the error and keeps its containing archive for retry. The volumes of a nested set may come
out of several archives. Archives that came out together with a program (`.exe`, `.msi`, `.bat`) stay
packed: the program may need them.

An archive that fails does not hold up the others of the package: they are extracted, and deleted if
you want that, and the package names the ones that are left.

For RAR, Haul prefers `unrar`: the RAR module of some 7-Zip versions crashes on certain archives. It
finds `7zz`, `7z`, `7za`, `unrar` and `unar` by itself, first next to its own program (where the
AppImage keeps them), then on `PATH`; which ones it found is shown under
**Settings → Extraction**. Without a UTF-8 locale (Docker) it runs them with `C.UTF-8`; else they damage
names with umlauts and the like.

What an extractor reports as done is checked against the archive's list: file count, sizes and,
where the list can show them, names. When `unrar x` cannot create an archive's folders (`Cannot
create directory … File exists`) or silently leaves files out, Haul retries without archive paths
(`unrar e`) and moves the files back under the listed paths; if the list shows those paths only with
`?` placeholders, the recovered files stay flat in the package folder. An extraction that is still
incomplete fails, and *Delete archives after successful extraction* keeps the archive then.

## The queue

One archive is extracted at a time, over all packages; the others wait for their turn. Set **Archives
extracted at a time** to 2 if a large archive should not hold up the rest: two compete for the disk and
the processor. There are never two in one folder. A change applies at once, and what is being extracted
goes on. An archive that waits for you to enter its password lets the others pass.

A package that only waits for its turn says *Waiting to extract* under **Downloads**.

- An archive that two packages share is extracted once if it is deleted afterwards: the second package finds
  nothing left to do.
- Deleting a package ends its extraction. *Remove finished* does not: the extraction goes on.
- When Haul stops, running extractions end too. After the start they begin again, together with those
  that were still waiting.
- An extractor that reads, writes and prints nothing for 30 minutes is stopped and the package shows an
  error (on Linux and in Docker). A slow disk or NAS is not affected.

## Disk space

Before an archive is extracted, Haul adds up the sizes of the files in it. If they do not fit on the disk,
nothing is extracted and the package says how much is needed and how much is free; a smaller archive of
the package is still extracted. What an extraction left behind when Haul was killed is removed first. This
needs a list that can be trusted: an archive whose file names are encrypted, or one with a comment, which can
look like a part of the list, is simply tried.

## Incomplete archives

Haul does not extract an archive that is not complete:

- a part is still downloading, even in another package of the same folder: the automatic start waits
  for it;
- a part is missing from the numbering (`part01`, `part03`);
- the last RAR part there says in its end block that another part follows, so a lone `part01.rar` of a
  larger set counts as incomplete.

The package then shows which part is missing, for example
"archive incomplete, missing: Movie.part02.rar", instead of trying passwords on it.

## Archive passwords

When several archives in the same package share a password, Haul tries the last successful
non-empty password first for each remaining archive in that run. This also applies when you
extract a folder manually.

For the first archive, or if that password fails, Haul follows the usual order and skips
passwords it has already tried for that archive:

1. no password,
2. the package's password (link grabber or Click'n'Load),
3. the archive's name,
4. the list under **Settings → Extraction → Archive passwords**.

An archive that is damaged and not encrypted is not tried with further passwords. For a 7z that stores its
files without compressing them, passwords are tried on its smallest file (up to 16 MB), so a wrong one
does not write the whole archive to the disk first.

If none fits, Haul asks in the banner at the top, up to three times. A question that nobody answers is
not repeated for the package's other archives. Asking can be turned off. The
password that opened an archive moves to the top of the saved list. A new extraction run starts
with the usual order.

## Settings

| Setting | Default |
|---|---|
| Extract finished packages automatically | on |
| Extract each archive as soon as its parts are there | off |
| Archives extracted at a time (1 or 2) | 1 |
| Delete archives after successful extraction | off |
| Remove the downloads from the list after successful extraction | off |
| Ask for the archive password when none fits | on |

*Extract each archive as soon as its parts are there* works one archive at a time, and an extraction that
is due meanwhile waits for it. An archive that does not open while the package still loads is tried again
at the end; only then does Haul ask for a password or show an error. A split archive (`.7z.001`) waits
while the package has links whose file name Haul does not know yet, since one could be a further part.
Together with *Delete archives after successful extraction* the package needs less disk space on the way.

Removing the downloads takes only the extracted archive parts out of the list; other files of the
package, such as an `.nfo`, stay. An emptied package disappears. The files on disk stay either way.

A program that adds links with `POST /api/links` can choose these for its package alone, with
`autoExtract`, `deleteArchives`, `removeArchiveDownloads` and `askArchivePassword` (`true` or `false`).
What it leaves out follows the settings, and your other packages are not affected.

## The Done view

**Done** shows the done folder as it is on disk, with each package's state: extracted, archives left,
error, or not from Haul. Select entries with the checkboxes, then:

- **Extract**: any part of a set extracts the whole set, into the same folder;
- move to another folder, create a folder;
- delete the archives, or delete the entries.

## Troubleshooting

When extraction fails, the message names every extractor that was tried, with its exit code or signal
and its error lines. The full output is in the server log.
