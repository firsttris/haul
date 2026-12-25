# syntax=docker/dockerfile:1

# ---- 1. UI and plugins ---------------------------------------------------------------
FROM oven/bun:1.5.0 AS web
WORKDIR /src
COPY package.json bun.lock bunfig.toml tsconfig.base.json ./
# Every workspace package has to be there for the install, or Bun does not link
# @haul/plugin-sdk into the plugins that the build then bundles.
COPY scripts scripts
COPY packages packages
COPY plugins plugins
COPY ui ui
COPY extension/package.json extension/package.json
RUN bun install --frozen-lockfile && bun run build

# ---- 2. Server binary (UI embedded via rust-embed) ------------------------------------
# cargo-chef splits the build: the dependencies are cooked from a recipe of the manifests alone,
# a layer the build cache keeps until Cargo.toml or Cargo.lock change (the recipe leaves out the
# workspace crates' versions, so a release does not change it); only the workspace crates
# compile on a code change.
FROM rust:1-bookworm AS chef
RUN cargo install cargo-chef --version 0.1.78 --locked
WORKDIR /src

FROM chef AS planner
COPY Cargo.toml Cargo.lock ./
COPY crates crates
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS server
COPY --from=planner /src/recipe.json recipe.json
RUN cargo chef cook --release -p haul --recipe-path recipe.json
COPY Cargo.toml Cargo.lock ./
COPY crates crates
COPY ui/messages ui/messages
COPY --from=web /src/ui/dist ui/dist
RUN cargo build --release -p haul && cp target/release/haul /haul

# ---- 3. yt-dlp and Deno for video sites -----------------------------------------------
# yt-dlp's standalone program (no Python needed) and Deno, the JavaScript runtime yt-dlp needs
# for YouTube; both checked against their published SHA-256. Haul copies yt-dlp to
# /config/bin on the first start and keeps that copy current with `yt-dlp -U`, so the version
# here is only where it starts.
FROM debian:bookworm-slim AS video
ARG TARGETARCH
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl unzip \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /video
RUN case "${TARGETARCH:-amd64}" in \
        amd64) ytdlp=yt-dlp_linux; deno=deno-x86_64-unknown-linux-gnu.zip ;; \
        arm64) ytdlp=yt-dlp_linux_aarch64; deno=deno-aarch64-unknown-linux-gnu.zip ;; \
        *) echo "no yt-dlp or Deno for ${TARGETARCH}" >&2; exit 1 ;; \
    esac \
    && base=https://github.com/yt-dlp/yt-dlp/releases/latest/download \
    && curl -fsSLo "$ytdlp" "$base/$ytdlp" && curl -fsSLO "$base/SHA2-256SUMS" \
    && grep " $ytdlp\$" SHA2-256SUMS | sha256sum -c - \
    && mv "$ytdlp" yt-dlp && chmod 755 yt-dlp \
    && base=https://github.com/denoland/deno/releases/latest/download \
    && curl -fsSLO "$base/$deno" && curl -fsSLO "$base/$deno.sha256sum" \
    && echo "$(cut -d' ' -f1 "$deno.sha256sum")  $deno" | sha256sum -c - \
    && unzip -q "$deno" deno && chmod 755 deno && rm "$deno" "$deno.sha256sum" SHA2-256SUMS

# ---- 4. Runtime ----------------------------------------------------------------------
FROM debian:bookworm-slim
# unrar lives in non-free; p7zip handles zip/7z and split archives; ffmpeg merges the video and
# audio that yt-dlp downloads; curl is for scripts that call a webhook (docs/scripts.md).
RUN sed -i 's/^Components: main$/Components: main non-free/' /etc/apt/sources.list.d/debian.sources \
    && apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl p7zip-full unrar tini ffmpeg \
    && rm -rf /var/lib/apt/lists/*
# Before what every release changes: these 85 MB then stay the same layers, and an update downloads
# only the new ones.
COPY --from=video /video/yt-dlp /app/bin/yt-dlp
COPY --from=video /video/deno /usr/local/bin/deno
COPY --from=server /haul /usr/local/bin/haul
COPY --from=web /src/plugins/dist /app/plugins

ENV HAUL_CONFIG_DIR=/config \
    HAUL_TMP_DIR=/downloads/tmp \
    HAUL_DONE_DIR=/downloads/done \
    HAUL_BUILTIN_PLUGINS=/app/plugins \
    HAUL_YTDLP_BUNDLED=/app/bin/yt-dlp \
    HAUL_LISTEN=0.0.0.0:8080 \
    # Inside the container Click'n'Load must listen on all interfaces so Docker can forward it.
    # Publish it only on the host's loopback: "127.0.0.1:9666:9666".
    HAUL_CNL_LISTEN=0.0.0.0:9666

VOLUME ["/config", "/downloads/tmp", "/downloads/done"]
EXPOSE 8080 9666
# On the address and port of HAUL_LISTEN
HEALTHCHECK --interval=30s --timeout=5s CMD ["/bin/bash", "-c", "l=${HAUL_LISTEN:-0.0.0.0:8080}; h=${l%:*}; h=${h#[}; h=${h%]}; case $h in 0.0.0.0|::) h=127.0.0.1 ;; esac; exec 3<>\"/dev/tcp/$h/${l##*:}\" && printf 'GET /api/health HTTP/1.0\\r\\n\\r\\n' >&3 && grep -q '\"ok\"' <&3"]
ENTRYPOINT ["/usr/bin/tini", "--"]
CMD ["haul"]
