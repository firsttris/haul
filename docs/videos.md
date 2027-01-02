---
description: >-
  Download from YouTube, Vimeo and the other sites yt-dlp supports: quality, audio, subtitles, SponsorBlock and updates of yt-dlp.
---

# Videos

Haul downloads from YouTube, Vimeo and the
[many sites yt-dlp supports](https://github.com/yt-dlp/yt-dlp/blob/master/supportedsites.md), using
[yt-dlp](https://github.com/yt-dlp/yt-dlp), which follows the sites' frequent changes.

> [!NOTE]
> Video sites such as YouTube allow downloads only in some cases. Load only what you may, for example your own
> videos or ones under a free licence.

## Adding videos

Add the video's address like any link: in the link grabber, or with the
[browser extension](browser-extension.md) (**Send page to Haul**, or **Send link to Haul** on a link).
When yt-dlp knows the site, the download gets the video's title, its estimated size and **yt-dlp** in the hoster column; a package
with only that link is named after the video. Other links download as usual.

The file is named `Title [id].mp4` (`.mkv` if the streams do not fit into mp4, `.m4a` for sound only).
**Pause** and **Resume** work as usual. The pencil under **Downloads** gives the file another name while it loads;
Haul adds the ending.

Not yet:

- **Playlists and channels**: a playlist link fails with a note; add the videos one by one. A video
  inside a playlist (`watch?v=…&list=…`) loads just that video.
- **Videos behind a login** (age-restricted, members only).

## Settings

**Settings → Videos**:

| Setting | Options |
|---|---|
| Quality | **Best available** (default), **At most 1080p**, **Sound only (m4a)** |
| SponsorBlock | **Off** (default), **Mark as chapters** (everything [SponsorBlock](https://sponsor.ajay.app) users marked on YouTube, intros and credits too), **Cut out** (only sponsor segments, self-promotion and subscribe reminders) |

Title, description and chapters are embedded. The bandwidth limit (or slow limit) under **Downloads**
applies to each video on its own, not to all together.

## When a video fails

The download shows yt-dlp's message.

- **Private, removed or unavailable:** marked offline.
- **"Too many requests":** tried again after 15 minutes.
- **Other errors** are retried. Most come from a site that changed: **Settings → Videos → Update now**
  fetches a yt-dlp that knows the change, usually within days of it.

## What it needs

| Program | What for | In the Docker image |
|---|---|---|
| yt-dlp | finds and downloads the video | yes; Haul keeps its own copy in `/config/bin` |
| ffmpeg | merges picture and sound, which come apart in high quality; SponsorBlock and sound only need it too | yes |
| [Deno](https://deno.com) | the JavaScript yt-dlp needs for YouTube | yes |

**Settings → Videos** shows the three, with yt-dlp's version.

## Updates

Haul keeps yt-dlp current itself:

- On the first start it copies the image's yt-dlp to `/config/bin/yt-dlp`. Without Docker it downloads it
  from yt-dlp's releases and checks the published SHA-256.
- On every start and once a day (not while a video loads) it runs `yt-dlp -U`.
- **Settings → Videos → Update now** does it at once.

A yt-dlp named by `HAUL_YTDLP`, or one only your system's packages provide, is used as it is; your package
manager updates it.

## Without Docker

[`install.sh`](installation.md#without-docker) installs ffmpeg; Haul downloads yt-dlp to
`/var/lib/haul/bin` on its first start. For YouTube, put Deno on the `PATH`:

```bash
curl -fsSL https://deno.land/install.sh | sudo DENO_INSTALL=/usr/local sh -s -- -y
```

The variables `HAUL_YTDLP`, `HAUL_YTDLP_RELEASE` and `HAUL_FFMPEG` are in the
[table of environment variables](installation.md#environment-variables).
