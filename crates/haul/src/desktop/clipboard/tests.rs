//! Copied links reach the Linksammler once; any other text is neither stored nor logged.

use std::io::Write;
use std::sync::{Arc, Mutex};

use super::links::LastCopy;
use super::take;
use crate::config::{Config, Defaults};
use crate::engine::Engine;
use crate::events::{Event, Events};
use crate::plugins::PluginManager;

/// The tests that take copies run one after the other: the log test listens to tracing, whose
/// call sites must not be registered by another test in between.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const PLUGIN: &str = r#"var __plugin = { default: { id: "rg", version: 1, matches: [/^https:\/\/rapidgator\.test\/file\//], async resolve() { return { url: "" }; } } };"#;

async fn engine(dir: &std::path::Path) -> Arc<Engine> {
    let plugins = dir.join("plugins");
    std::fs::create_dir_all(&plugins).unwrap();
    std::fs::write(plugins.join("rg.js"), PLUGIN).unwrap();
    let pm = PluginManager::new(vec![(plugins, false)], None);
    pm.reload().await;
    let mut cfg = Config::from_env_with(Defaults {
        config_dir: dir.join("config"),
        tmp_dir: dir.join("tmp"),
        done_dir: dir.join("done"),
        listen: "127.0.0.1:0".parse().unwrap(),
        app_secret: Some("test".into()),
    })
    .unwrap();
    cfg.config_dir = dir.join("config");
    cfg.cnl_listen = None;
    std::fs::create_dir_all(&cfg.config_dir).unwrap();
    let db = crate::db::connect(&cfg.db_path()).await.unwrap();
    Engine::new(db, cfg, Arc::new(pm), Events::new())
        .await
        .unwrap()
}

async fn collected(e: &Engine) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT d.url, p.source FROM downloads d JOIN packages p ON p.id = d.package_id ORDER BY d.id",
    )
    .fetch_all(&e.db)
    .await
    .unwrap()
}

#[tokio::test]
async fn copied_hoster_links_land_in_the_linksammler_once() {
    let _serial = SERIAL.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let mut events = e.events.subscribe();
    let mut last = LastCopy::default();
    let copy = "Film: https://rapidgator.test/file/a/Film.part1.rar\nhttps://rapidgator.test/file/b/Film.part2.rar\nhttps://example.org/info";

    assert_eq!(take(&e, copy, &mut last).await.unwrap(), 2);
    let rows = collected(&e).await;
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter().all(|(_, source)| source == "clipboard"),
        "{rows:?}"
    );
    let note = loop {
        if let Event::Clipboard { links } = events.recv().await.unwrap() {
            break links;
        }
    };
    assert_eq!(note, 2);
    let in_collector: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM packages WHERE collector = 1")
        .fetch_one(&e.db)
        .await
        .unwrap();
    assert_eq!(in_collector, 1);

    // The same copy announced again, then a link Haul knows already (copied back from Haul)
    assert_eq!(take(&e, copy, &mut last).await.unwrap(), 0);
    let again = "https://rapidgator.test/file/a/Film.part1.rar";
    assert_eq!(take(&e, again, &mut last).await.unwrap(), 0);
    // One new link next to a known one
    let mixed =
        "https://rapidgator.test/file/a/Film.part1.rar https://rapidgator.test/file/c/x.rar";
    assert_eq!(take(&e, mixed, &mut last).await.unwrap(), 1);
    assert_eq!(collected(&e).await.len(), 3);
}

/// Collects everything logged, at every level.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Every file of the database (the WAL included) as bytes.
fn database_bytes(dir: &std::path::Path) -> Vec<u8> {
    let mut all = Vec::new();
    for entry in std::fs::read_dir(dir.join("config")).unwrap() {
        all.extend(std::fs::read(entry.unwrap().path()).unwrap_or_default());
    }
    all
}

#[tokio::test]
async fn other_text_is_neither_stored_nor_logged() {
    let _serial = SERIAL.lock().await;
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let dir = tempfile::tempdir().unwrap();
    let e = engine(dir.path()).await;
    let mut last = LastCopy::default();
    let secret = "Tr0ub4dor&3-geheim";
    let copies = [
        secret.to_string(),
        format!("user: ana\npassword: {secret}"),
        format!("https://example.org/reset?token={secret}"),
        format!("https://rapidgator.test/file/a/x.rar\nPasswort: {secret}"),
    ];
    for copy in &copies {
        take(&e, copy, &mut last).await.unwrap();
    }
    // The link of the last copy is taken, its password line is not
    assert_eq!(collected(&e).await.len(), 1);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let logged = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(logged.contains("clipboard: links added"), "{logged}");
    assert!(!logged.contains(secret), "{logged}");
    assert!(!logged.contains("example.org"), "{logged}");
    e.db.close().await;
    let stored = database_bytes(dir.path());
    let needle = secret.as_bytes();
    assert!(!stored.windows(needle.len()).any(|w| w == needle));
}
