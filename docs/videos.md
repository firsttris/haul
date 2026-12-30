---
description: >-
  Download from YouTube, Vimeo and the other sites yt-dlp supports: quality, audio, subtitles, SponsorBlock and updates of yt-dlp.
---

# Videos

Haul downloads from video sites (YouTube, Vimeo and the
[many sites yt-dlp supports](https://github.com/yt-dlp/yt-dlp/blob/master/supportedsites.md))
with [yt-dlp](https://github.com/yt-dlp/yt-dlp). A hoster plugin hands Haul a file to download;
a video site serves picture and sound apart, often in many small pieces, under addresses that
change all the time. yt-dlp knows each of those sites and follows their changes, often weekly,
so Haul lets it do that work.

## Adding videos

Add the video's address like any other link: in the link grabber, or with the
[browser extension](browser-extension.md) (**Send page to Haul** on the video's page, or
**Send link to Haul** on a link to it). A link that no hoster plugin takes is shown to yt-dlp
once, the links of a package together. When one of its sites knows the link, the download gets the video's title, its estimated
size and **yt-dlp** in the hoster column; a package holding only that link is named after the
video. Any other link, a plain file for example, is downloaded the usual way.

yt-dlp downloads the video into `<tmp>/<id>.video/` and Haul then moves the file into the package
folder, named `Title [id].mp4` (or `.mkv` when the streams do not fit into mp4, `.m4a` for sound
only). **Pause** stops yt-dlp; **Resume** continues where it stopped.

Not yet:

- **Playlists and channels.** A link to a whole playlist fails with a note; add the videos one by
  one. A link to a video inside a playlist (`watch?v=…&list=…`) loads just that video.
- **Videos behind a login** (age-restricted, members only).

## Settings

**Settings → Videos**:

| Setting | Options |
|---|---|
| Quality | **Best available** (default), **At most 1080p**, **Sound only (m4a)** |
| SponsorBlock | **Off** (default), **Mark as chapters**, **Cut out**: the sponsor segments, self-promotion and reminders to subscribe that [SponsorBlock](https://sponsor.ajay.app) users marked on YouTube |

Every video gets its title, description and chapters embedded. The bandwidth limit, or the
slow one, under **Downloads** applies to each video on its own, not to all of them together.

## When a video fails

The download shows yt-dlp's message. A video that is private, removed or unavailable is marked
offline. "Too many requests" waits 15 minutes before the next try; other errors are retried like
any download. Most other errors come from a site that changed: **Settings → Videos → Update now**
fetches the yt-dlp that knows the change, usually within days.

## What it needs

| Program | What for | In the Docker image |
|---|---|---|
| yt-dlp | finds and downloads the video | yes; Haul keeps its own copy in `/config/bin` |
| ffmpeg | merges picture and sound, which come apart in high quality; SponsorBlock and sound only need it too | yes |
| [Deno](https://deno.com) | the JavaScript yt-dlp needs for YouTube | yes |

**Settings → Videos** shows the three, with yt-dlp's version.

## Updates

Video sites change often, and an old yt-dlp then stops working for them. So Haul keeps yt-dlp
current itself:

- On the first start it copies the image's yt-dlp to `/config/bin/yt-dlp`. Without Docker it
  downloads the program for your system from yt-dlp's releases and checks it against the published
  SHA-256.
- On every start, and once a day while Haul runs, it runs `yt-dlp -U`, which fetches the latest release
  when there is one. While a video loads, the daily update waits.
- **Settings → Videos → Update now** does the same at once, for example when a site stopped
  working.

A yt-dlp that `HAUL_YTDLP` names, or one that only your system's packages provide, Haul uses as
it is and does not update; your package manager does that.

## Without Docker

[`install.sh`](installation.md#without-docker) installs ffmpeg; Haul downloads yt-dlp to
`/var/lib/haul/bin` on its first start. For YouTube, put Deno on the `PATH`:

```bash
curl -fsSL https://deno.land/install.sh | sudo DENO_INSTALL=/usr/local sh -s -- -y
```

The variables `HAUL_YTDLP`, `HAUL_YTDLP_RELEASE` and `HAUL_FFMPEG` are in the
[table of environment variables](installation.md#environment-variables).
