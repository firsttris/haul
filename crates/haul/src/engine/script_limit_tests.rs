use crate::engine::engine_tests::engine_with;
use crate::engine::script_tests::{appears, choose, script, RECORD};
use crate::plugins::PluginManager;

#[tokio::test(flavor = "multi_thread")]
async fn a_hoster_limit_reaches_the_script() {
    let _path = crate::engine::extract::PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    let code = r#"var __plugin = { default: { id: "limit", version: 1, matches: [/https?:\/\/limit\.test\//],
        async resolve() {
            const e = new Error("daily limit reached");
            e.haulKind = "temporary";
            e.haulWait = 600;
            e.haulScope = "hoster";
            throw e;
        },
    }};"#;
    std::fs::write(plugin_dir.join("limit.js"), code).unwrap();

    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    assert!(plugins.errors().is_empty(), "{:?}", plugins.errors());

    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    script(dir.path(), &out, "record.sh", RECORD);

    let e = engine_with(dir.path(), plugins).await;
    let mut s = e.settings();
    s.max_parallel = 1;
    e.update_settings(s).await.unwrap();
    choose(&e, "record.sh", true, "hoster.limit").await;

    e.add_links(crate::engine::AddLinks {
        links: "https://limit.test/f/1 https://limit.test/f/2".into(),
        package_name: Some("Limited".into()),
        start: true,
        ..Default::default()
    })
    .await
    .unwrap();

    appears(out.join("hoster.limit.done")).await;

    let json: serde_json::Value =
        serde_json::from_str(&appears(out.join("hoster.limit.json")).await).unwrap();
    assert_eq!(json["event"], "hoster.limit");
    assert_eq!(json["package"]["name"], "Limited");
    assert_eq!(
        json["error"],
        "Hoster limit reached: limit (daily limit reached)"
    );
    assert!(json.get("message").is_none());

    e.shutdown().await;
}
