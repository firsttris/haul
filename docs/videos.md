# Videos

Haul downloads from video sites (YouTube, Vimeo and the
[many sites yt-dlp supports](https://github.com/yt-dlp/yt-dlp/blob/master/supportedsites.md))
with [yt-dlp](https://github.com/yt-dlp/yt-dlp). A hoster plugin hands Haul a file to download;
a video site serves picture and sound apart, often in many small pieces, under addresses that
change all the time. yt-dlp knows each of those sites and follows their changes, often weekly,
so Haul lets it do that work.

## What it needs

| Program | What for | In the Docker image |
|---|---|---|
| yt-dlp | finds and downloads the video | yes; Haul keeps its own copy in `/config/bin` |
| ffmpeg | merges picture and sound, which come apart in high quality | yes |
| [Deno](https://deno.com) | the JavaScript yt-dlp needs for YouTube | yes |

**Settings → Videos** shows the three, with yt-dlp's version.

## Updates

Video sites change often, and an old yt-dlp then stops working for them. So Haul keeps yt-dlp
current itself:

- On the first start it copies the image's yt-dlp to `/config/bin/yt-dlp`. Without Docker it
  downloads the program for your system from yt-dlp's releases and checks it against the published
  SHA-256.
- On every start it runs `yt-dlp -U`, which fetches the latest release when there is one.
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
