//! `captcha.waiting`: a captcha that waits for the person is told to the scripts, with the file
//! it is for.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::engine_tests::engine_with;
use super::script_tests::{appears, choose, script, settle, RECORD};
use super::{AddLinks, Engine};
use crate::captcha::{Asker, CaptchaRequest, CaptchaView, Captchas};
use crate::events::Events;
use crate::plugins::PluginManager;

/// Asks for a Turnstile, or for the password of a link that ends in `/protected`.
const PLUGIN: &str = r#"var __plugin = { default: { id: "cap", version: 1, matches: [/https?:\/\/cap\.test\//],
    async resolve(link, ctx) {
        if (link.endsWith("/protected")) await ctx.password.get();
        else await ctx.captcha.solve({ kind: "turnstile", siteKey: "KEY", pageUrl: link });
        throw new Error("answered");
    },
} };"#;

/// An engine with the plugin and a script that records `captcha.waiting` in the returned folder.
async fn setup(dir: &Path) -> (Arc<Engine>, Arc<Captchas>, PathBuf) {
    let out = dir.join("out");
    let plugin_dir = dir.join("plugins");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(plugin_dir.join("cap.js"), PLUGIN).unwrap();
    script(dir, &out, "record.sh", RECORD);
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    let captchas = Arc::new(Captchas::new(Events::new()));
    plugins.set_captchas(captchas.clone());
    let e = engine_with(dir, plugins).await;
    choose(&e, "record.sh", true, "captcha.waiting").await;
    (e, captchas, out)
}

async fn add(e: &Arc<Engine>, link: &str) -> i64 {
    e.add_links(AddLinks {
        links: link.into(),
        package_name: Some("Movies".into()),
        start: true,
        ..Default::default()
    })
    .await
    .unwrap()
}

async fn question(c: &Captchas) -> CaptchaView {
    for _ in 0..500 {
        if let Some(q) = c.list().pop() {
            return q;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("no question");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_captcha_is_told_with_its_file() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let (e, captchas, out) = setup(dir.path()).await;
    let pkg = add(&e, "https://cap.test/f/1").await;
    appears(out.join("captcha.waiting.done")).await;

    let text = appears(out.join("captcha.waiting.json")).await;
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["event"], "captcha.waiting");
    assert_eq!(json["package"]["id"], pkg);
    assert_eq!(json["package"]["name"], "Movies");
    assert_eq!(json["file"]["url"], "https://cap.test/f/1");
    assert_eq!(json["captcha"]["kind"], "turnstile");
    assert_eq!(json["captcha"]["host"], "cap.test");
    assert_eq!(json["captcha"]["hoster"], "cap");
    assert!(json["captcha"]["expires"].as_str().unwrap() > json["time"].as_str().unwrap());
    // The secret would let whoever reads the script's output answer the captcha.
    assert!(!text.contains(&question(&captchas).await.secret), "{text}");

    let env = appears(out.join("captcha.waiting.env")).await;
    for line in [
        "HAUL_PACKAGE_NAME=Movies",
        "HAUL_HOSTER=cap",
        "HAUL_CAPTCHA_KIND=turnstile",
        "HAUL_CAPTCHA_HOST=cap.test",
        "HAUL_CAPTCHA_EXPIRES=",
    ] {
        assert!(env.contains(line), "{line} missing in\n{env}");
    }
    e.shutdown().await;
}

/// The login of an account has no link, so no package either.
#[tokio::test(flavor = "multi_thread")]
async fn a_captcha_of_a_login_has_no_package() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let (e, captchas, out) = setup(dir.path()).await;
    let asker = Asker {
        captchas: captchas.clone(),
        plugin_id: "cap".into(),
        plugin_name: "Cap".into(),
        link: None,
        name: None,
        password: None,
        holds: Default::default(),
    };
    let req: CaptchaRequest = serde_json::from_value(serde_json::json!({
        "kind": "turnstile", "siteKey": "KEY", "pageUrl": "https://cap.test/login"
    }))
    .unwrap();
    let login = tokio::spawn({
        let c = captchas.clone();
        async move { c.request(&asker, req).await }
    });
    appears(out.join("captcha.waiting.done")).await;
    let json: serde_json::Value =
        serde_json::from_str(&appears(out.join("captcha.waiting.json")).await).unwrap();
    assert!(json.get("package").is_none() && json.get("file").is_none());
    assert_eq!(json["captcha"]["host"], "cap.test");
    let env = appears(out.join("captcha.waiting.env")).await;
    assert!(env.contains("HAUL_HOSTER=cap"), "{env}");
    login.abort();
    e.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_password_question_is_no_captcha() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let (e, captchas, out) = setup(dir.path()).await;
    add(&e, "https://cap.test/f/protected").await;
    assert_eq!(question(&captchas).await.kind, "password");
    settle().await;
    assert!(!out.join("captcha.waiting.done").exists());
    e.shutdown().await;
}
