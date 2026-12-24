//! Passwords asked once and remembered, and encrypted downloads.

use axum::routing::get;

use super::archive_tests::walk;
use super::engine_tests::{engine_with, range_server, wait_for};
use super::*;

#[tokio::test]
async fn download_password_asked_once_and_kept() {
    // The "hoster" accepts the password "secret" only.
    let app = axum::Router::new()
        .route(
            "/check",
            get(
                |q: axum::extract::Query<HashMap<String, String>>| async move {
                    if q.get("pw").map(String::as_str) == Some("secret") {
                        "ok"
                    } else {
                        "wrong"
                    }
                },
            ),
        )
        .route("/file.bin", get(|| async { "DATA" }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hoster = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    let code = format!(
        r#"var __plugin = {{ default: {{ id: "pw", version: 1, matches: [/https?:\/\/pw\.test\//],
            async resolve(link, ctx) {{
                let pw = await ctx.password.get();
                for (let i = 0; i < 3; i++) {{
                    const r = await ctx.http.get("{hoster}/check?pw=" + encodeURIComponent(pw));
                    if (r.body === "ok") return {{ url: "{hoster}/file.bin" }};
                    pw = await ctx.password.get({{ wrong: true }});
                }}
                throw new Error("wrong password");
            }},
        }}}};"#
    );
    std::fs::write(plugin_dir.join("pw.js"), code).unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    let captchas = Arc::new(crate::captcha::Captchas::new(Events::new()));
    plugins.set_captchas(captchas.clone());
    let e = engine_with(dir.path(), plugins).await;
    // Added with a wrong password: the plugin tries it, then the user is asked.
    let pkg = e
        .add_links(AddLinks {
            links: "https://pw.test/f/1".into(),
            start: true,
            download_password: Some("guess".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    let ask = loop {
        if let Some(a) = captchas.list().pop() {
            break a;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!((ask.kind.as_str(), ask.wrong), ("password", true));
    assert_eq!(ask.link.as_deref(), Some("https://pw.test/f/1"));
    assert!(captchas.solve(&ask.id, &ask.secret, "secret"));
    let d = wait_for(&e, id, status::FINISHED).await;
    assert_eq!(d.password.as_deref(), Some("secret"));

    // Downloading it again uses the saved password without asking.
    sqlx::query("UPDATE downloads SET status = ?, bytes_done = 0 WHERE id = ?")
        .bind(status::QUEUED)
        .bind(id)
        .execute(&e.db)
        .await
        .unwrap();
    e.wake();
    wait_for(&e, id, status::FINISHED).await;
    assert!(captchas.list().is_empty());
    e.shutdown().await;
}

/// A protected archive, JD's way: the package's passwords and the list are tried, then the
/// user is asked (again after a wrong answer); the password that opened it goes first in
/// the list and opens the next archive without asking. With asking off it just fails.
#[tokio::test(flavor = "multi_thread")]
async fn archive_password_asked_then_remembered() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = extract::available_tools()
        .into_iter()
        .map(|t| t.describe())
        .find(|p| p.ends_with("7z") || p.ends_with("7zz") || p.ends_with("7za"))
    else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let plugins = PluginManager::new(vec![], None);
    let captchas = Arc::new(crate::captcha::Captchas::new(Events::new()));
    plugins.set_captchas(captchas.clone());
    let e = engine_with(dir.path(), plugins).await;
    let package = |name: &'static str, passwords: Option<&'static str>| {
        let e = e.clone();
        let seven = seven.clone();
        async move {
            let folder = e.cfg.done_dir.join(name);
            std::fs::create_dir_all(&folder).unwrap();
            let src = dir_of(&folder).join(format!("{name}.txt"));
            std::fs::write(&src, name).unwrap();
            let ok = std::process::Command::new(&seven)
                .arg("a")
                .arg("-psecret")
                .arg(folder.join(format!("{name}.7z")))
                .arg(&src)
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap()
                .success();
            assert!(ok);
            std::fs::remove_file(&src).unwrap();
            sqlx::query(
                "INSERT INTO packages(name, target_dir, passwords, collector, created_at)
                 VALUES (?, ?, ?, 0, 0)",
            )
            .bind(name.to_uppercase())
            .bind(name)
            .bind(passwords)
            .execute(&e.db)
            .await
            .unwrap()
            .last_insert_rowid()
        }
    };
    fn dir_of(p: &std::path::Path) -> std::path::PathBuf {
        p.parent().unwrap().to_path_buf()
    }
    async fn next_question(c: &crate::captcha::Captchas) -> crate::captcha::CaptchaView {
        for _ in 0..1500 {
            if let Some(q) = c.list().pop() {
                return q;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("no question");
    }
    assert_eq!(
        e.set_archive_passwords(vec!["other".into(), "".into(), "other".into()])
            .await
            .unwrap(),
        ["other"]
    );

    let a = package("a", Some("nope")).await;
    let job = tokio::spawn({
        let e = e.clone();
        async move { e.extract_package(a).await }
    });
    let q = next_question(&captchas).await;
    assert_eq!(q.kind, crate::captcha::ARCHIVE_PASSWORD);
    assert_eq!(
        (q.name.as_deref(), q.plugin_name.as_str(), q.wrong),
        (Some("a.7z"), "A", false)
    );
    assert!(captchas.solve(&q.id, &q.secret, "bad"));
    let q2 = loop {
        let q2 = next_question(&captchas).await;
        if q2.id != q.id {
            break q2;
        }
    };
    assert!(q2.wrong);
    assert!(captchas.solve(&q2.id, &q2.secret, "secret"));
    job.await.unwrap().unwrap();
    assert_eq!(
        std::fs::read_to_string(e.cfg.done_dir.join("a/a.txt")).unwrap(),
        "a"
    );
    assert_eq!(e.archive_passwords().await, ["secret", "other"]);

    // The next archive with that password opens without a question.
    let b = package("b", None).await;
    e.extract_package(b).await.unwrap();
    assert!(e.cfg.done_dir.join("b/b.txt").is_file());
    assert!(captchas.list().is_empty());

    // Asking off, no known password fits: the error points to the list.
    e.set_archive_passwords(vec![]).await.unwrap();
    e.update_settings(Settings {
        ask_archive_password: false,
        ..e.settings()
    })
    .await
    .unwrap();
    let c = package("c", None).await;
    let err = e.extract_package(c).await.unwrap_err().to_string();
    assert!(
        crate::i18n::german(&err).contains("Archiv-Passwörter"),
        "{err}"
    );
    assert!(captchas.list().is_empty());
    let pkg = db::get_package(&e.db, c).await.unwrap().unwrap();
    assert_eq!(pkg.extract.as_deref(), Some("failed"));
    e.shutdown().await;
}

/// An encrypted file (mega.nz): 4 segments, paused and resumed, decrypted on disk.
#[tokio::test(flavor = "multi_thread")]
async fn encrypted_download_is_decrypted_per_segment() {
    let plain: Vec<u8> = (0..24 * 1024 * 1024u32 + 5)
        .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
        .collect();
    let spec = crypt::DecryptSpec {
        cipher: "aes-128-ctr".into(),
        key: "000102030405060708090a0b0c0d0e0f".into(),
        iv: "a0a1a2a3a4a5a6a70000000000000000".into(),
    };
    let mut encrypted = plain.clone();
    crypt::Decrypt::from_spec(&spec)
        .unwrap()
        .apply(0, &mut encrypted);
    let base = range_server(Arc::new(encrypted), Arc::default()).await;

    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugins");
    std::fs::create_dir_all(&plugin_dir).unwrap();
    let code = format!(
        r#"var __plugin = {{ default: {{ id: "enc", version: 1, matches: [/https?:\/\/enc\.test\//],
            async resolve(link, ctx) {{
                return {{ url: "{base}/file.bin", name: "plain.bin", size: {len},
                    decrypt: {{ cipher: "aes-128-ctr", key: "{key}", iv: "{iv}" }} }};
            }},
        }}}};"#,
        len = plain.len(),
        key = spec.key,
        iv = spec.iv
    );
    std::fs::write(plugin_dir.join("enc.js"), code).unwrap();
    let plugins = PluginManager::new(vec![(plugin_dir, true)], None);
    plugins.reload().await;
    let e = engine_with(dir.path(), plugins).await;
    let pkg = e
        .add_links(AddLinks {
            links: "https://enc.test/f/1".into(),
            package_name: Some("Enc".into()),
            start: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let id = e.package_ids(pkg).await.unwrap()[0];
    wait_for(&e, id, status::DOWNLOADING).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    e.pause(&[id]).await.unwrap();
    let paused = db::get_download(&e.db, id).await.unwrap().unwrap();
    assert!(paused.bytes_done > 0 && paused.bytes_done < plain.len() as i64);
    e.resume(&[id]).await.unwrap();
    let done = wait_for(&e, id, status::FINISHED).await;
    let listing: Vec<_> = walk(&dir.path().join("done"));
    assert_eq!(
        done.name, "plain.bin",
        "the plugin's name, not the server's"
    );
    let written = std::fs::read(dir.path().join("done/Enc").join(&done.name))
        .unwrap_or_else(|e| panic!("{e}: {} in {listing:?}", done.name));
    assert!(written == plain, "decrypted content differs");
    e.shutdown().await;
}
