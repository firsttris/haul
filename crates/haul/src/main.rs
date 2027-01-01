// Tests are not held to the limit of 80 lines, as in the TypeScript code
#![cfg_attr(test, allow(clippy::too_many_lines))]

mod api;
mod api_tokens;
mod app_secret;
mod auth;
mod backup;
mod captcha;
mod cloudflare;
mod cnl;
mod config;
mod crypto;
mod db;
mod desktop;
mod disk;
mod engine;
mod events;
mod export;
mod files;
mod headers;
mod i18n;
mod login_limit;
#[cfg(test)]
mod needed_tools_tests;
mod notify;
mod plugins;
mod probe;
mod proxy;
mod release;
mod scripts;
#[cfg(test)]
mod serve_tests;
mod solver;
mod stats;
mod ui;
mod util;
mod ytdlp;

use std::future::{Future, IntoFuture};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use axum::middleware;
use axum::Router;
use tokio::net::TcpListener;
use tower_http::compression::predicate::{NotForContentType, Predicate};
use tower_http::compression::{CompressionLayer, DefaultPredicate};
use tower_http::CompressionLevel;
use tracing_subscriber::EnvFilter;

use crate::api::App;
use crate::config::Config;
use crate::engine::Engine;
use crate::events::Events;
use crate::plugins::PluginManager;

#[tokio::main]
async fn main() -> Result<()> {
    // `haul probe …`: tries the plugins on real hosters (see probe.rs), then exits.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--version") {
        println!("haul {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args.first().map(String::as_str) == Some("probe") {
        let code = probe::main(&args[1..]).await?;
        std::process::exit(code);
    }
    // `haul desktop`: on the user's own computer, with a window (see desktop/mod.rs).
    if args.first().map(String::as_str) == Some("desktop") {
        init_logging();
        return desktop::main(&args[1..]).await;
    }
    // For development: read `.env` from the working directory (or a parent). Variables that
    // are already set in the environment win, so Docker/systemd configuration is unaffected.
    let dotenv = dotenvy::dotenv();
    init_logging();
    if let Ok(path) = &dotenv {
        tracing::info!("loaded {}", path.display());
    }
    let cfg = Config::from_env()?;
    let listener = TcpListener::bind(cfg.listen)
        .await
        .with_context(|| format!("binding {}", cfg.listen))?;
    serve(cfg, listener).await
}

fn init_logging() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,sqlx=warn")),
        )
        .init();
}

async fn serve_cnl(addr: std::net::SocketAddr, engine: Arc<Engine>) {
    match TcpListener::bind(addr).await {
        Ok(l) => {
            tracing::info!("Click'n'Load on {addr}");
            let cnl: Router = cnl::router(engine);
            tokio::spawn(async move {
                if let Err(e) = axum::serve(l, cnl).await {
                    tracing::error!("Click'n'Load listener: {e}");
                }
            });
        }
        Err(e) => tracing::warn!("Click'n'Load disabled, cannot bind {addr}: {e}"),
    }
}

/// Everything Haul runs, until SIGINT/SIGTERM: the web UI and API on `listener`, Click'n'Load
/// and the download engine.
async fn serve(cfg: Config, listener: TcpListener) -> Result<()> {
    serve_until(cfg, listener, shutdown_signal()).await
}

async fn serve_until(
    mut cfg: Config,
    listener: TcpListener,
    end: impl Future<Output = ()>,
) -> Result<()> {
    for dir in [
        &cfg.config_dir,
        &cfg.tmp_dir,
        &cfg.done_dir,
        &cfg.user_plugins(),
    ] {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let db = db::connect(&cfg.db_path())
        .await
        .context("opening database")?;
    cfg.app_secret = app_secret::at_start(&cfg, &db).await?;
    let plugins = plugin_manager(&cfg).await;
    let events = Events::new();
    let captchas = Arc::new(captcha::Captchas::new(events.clone()));
    plugins.set_captchas(captchas.clone());

    let engine = Engine::new(db, cfg.clone(), plugins, events).await?;
    let app = Arc::new(App {
        engine: engine.clone(),
        captchas,
        login_limiter: crate::login_limit::LoginLimiter::new(),
        setup_code: Default::default(),
    });
    auth::ensure_initial_user(&app).await?;
    if cfg.desktop_token.is_some() {
        desktop::clipboard::start(engine.clone()).await;
    }

    let router = Router::new()
        .nest("/api", api::router(app.clone()))
        .fallback(ui::serve)
        .layer(middleware::from_fn(headers::security))
        // gzip/br for the UI bundle and JSON. The default predicate already leaves out
        // `text/event-stream` (the live events stay unbuffered), images and tiny bodies;
        // woff2 fonts are compressed already. Level 6 is gzip's default; brotli's default in
        // tower-http (4) is hardly smaller than gzip, 6 is about 6% smaller and still fast.
        .layer(
            CompressionLayer::new()
                .quality(CompressionLevel::Precise(6))
                .compress_when(DefaultPredicate::new().and(NotForContentType::const_new("font/"))),
        );
    tracing::info!("web UI on http://{}", listener.local_addr()?);

    if let Some(addr) = cfg.cnl_listen {
        serve_cnl(addr, engine.clone()).await;
    }

    if let Err(e) = engine.remove_left_parts().await {
        tracing::warn!("parts of deleted downloads: {e:#}");
    }
    let scheduler = tokio::spawn(engine.clone().run());
    tokio::spawn(release::watch(engine.clone()));
    tokio::spawn(engine.clone().watch_ip_changes());
    tokio::spawn(engine.clone().keep_list_short());
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    // With the peer's address, which decides whether a proxy is trusted (auth/forward.rs)
    let router = router.into_make_service_with_connect_info::<std::net::SocketAddr>();
    let server = axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = stopped.await;
        })
        .into_future();
    tokio::pin!(server);
    tokio::select! {
        result = &mut server => result?,
        () = end => {
            // First: it ends the live events (`/api/events`) of the open pages, which would hold
            // the server up for all of the time below
            engine.begin_shutdown();
            let _ = stop.send(());
            // A few seconds for the other requests, then the progress is saved all the same
            if tokio::time::timeout(Duration::from_secs(3), server).await.is_err() {
                tracing::info!("closing the connections still open");
            }
        }
    }
    tracing::info!("shutting down, saving download progress");
    engine.shutdown().await;
    let _ = scheduler.await;
    db::close(&engine.db).await;
    Ok(())
}

async fn plugin_manager(cfg: &Config) -> Arc<PluginManager> {
    let mut plugin_dirs = Vec::new();
    if let Some(builtin) = &cfg.builtin_plugins {
        plugin_dirs.push((builtin.clone(), true));
    }
    plugin_dirs.push((cfg.user_plugins(), false));
    let mut plugins = PluginManager::new(plugin_dirs, cfg.user_agent.clone());
    // Without a plugin folder (the release binary), the plugins built into the binary.
    if cfg.builtin_plugins.is_none() {
        plugins = plugins.with_embedded();
    }
    let plugins = Arc::new(plugins);
    plugins.reload().await;
    plugins
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    tokio::select! {
        _ = ctrl_c => {},
        _ = term => {},
        () = desktop::quit_requested() => {},
    }
}
