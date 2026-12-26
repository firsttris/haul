//! The real 7-Zip and unrar on archives with folders and with names beyond ASCII (#207), without
//! a UTF-8 locale in the environment, as in the Docker image.

use std::path::Path;
use std::process::Command;

use super::attempt::extract_one;
use super::contents::contents;
use super::tools::{available_tools, new_command, Kind, Tool};
use super::PATH_LOCK;

/// `src/Größe™/ä.txt`, `src/Größe™/DLC´s/extra.pkg`, `src/plain.txt` and the empty `src/leer`.
const NAMES_RAR: &[u8] = include_bytes!("fixtures/names.rar");

async fn extract(archive: &Path, dest: &Path) {
    let listed = contents(archive).await;
    let none = ["".to_string()];
    let cancel = Default::default();
    let opened = extract_one(archive, dest, &none, &listed, &cancel, &mut |_| {}).await;
    assert!(opened.is_ok(), "{}", opened.err().unwrap().message);
}

#[tokio::test]
async fn a_7z_with_folders_is_extracted() {
    let _path = PATH_LOCK.lock().await;
    let tools = available_tools();
    let Some(seven) = tools.iter().find(|t| t.kind == Kind::SevenZip) else {
        eprintln!("skipped: no 7-Zip");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("Film/leer")).unwrap();
    std::fs::write(dir.path().join("Film/film.mkv"), "film").unwrap();
    let archive = dir.path().join("a.7z");
    let packed = Command::new(&seven.path)
        .current_dir(dir.path())
        .args(["a", "-bso0", "a.7z", "Film"])
        .status();
    assert!(packed.unwrap().success());
    let dest = dir.path().join("out");
    extract(&archive, &dest).await;
    let film = std::fs::read_to_string(dest.join("Film/film.mkv"));
    assert_eq!(film.unwrap(), "film");
    assert!(dest.join("Film/leer").is_dir());
}

#[tokio::test]
async fn unrar_writes_names_beyond_ascii() {
    let _path = PATH_LOCK.lock().await;
    if !available_tools().iter().any(|t| t.kind == Kind::Unrar) {
        eprintln!("skipped: no unrar");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("a.rar");
    std::fs::write(&archive, NAMES_RAR).unwrap();
    let dest = dir.path().join("out");
    let before = std::env::var_os("LC_ALL");
    std::env::set_var("LC_ALL", "C");
    extract(&archive, &dest).await;
    match before {
        Some(v) => std::env::set_var("LC_ALL", v),
        None => std::env::remove_var("LC_ALL"),
    }
    let read = |name: &str| std::fs::read_to_string(dest.join(name)).unwrap();
    assert_eq!(read("src/Größe™/ä.txt"), "abc\n");
    assert_eq!(read("src/Größe™/DLC´s/extra.pkg"), "hello\n");
    assert_eq!(read("src/plain.txt"), "top\n");
}

/// Also where no unrar is installed: every run gets a UTF-8 locale, and the user's own one stays.
#[tokio::test]
async fn extractors_run_with_a_utf8_locale() {
    let _path = PATH_LOCK.lock().await;
    let tool = Tool {
        kind: Kind::Unrar,
        path: "unrar".into(),
    };
    let given = || {
        let cmd = new_command(&tool);
        let mut envs = cmd.as_std().get_envs();
        envs.find_map(|(k, v)| (k == "LC_ALL").then(|| v.unwrap().to_owned()))
    };
    let before = std::env::var_os("LC_ALL");
    std::env::set_var("LC_ALL", "C");
    let without = given();
    std::env::set_var("LC_ALL", "de_DE.UTF-8");
    let with = given();
    match before {
        Some(v) => std::env::set_var("LC_ALL", v),
        None => std::env::remove_var("LC_ALL"),
    }
    assert_eq!(without, Some("C.UTF-8".into()));
    assert_eq!(with, None);
}

/// Extracted without a check before: spaces at the end of a name are part of it.
#[tokio::test]
async fn a_name_that_ends_in_a_space_is_no_missing_file() {
    let _path = PATH_LOCK.lock().await;
    let tools = available_tools();
    let Some(seven) = tools.iter().find(|t| t.kind == Kind::SevenZip) else {
        eprintln!("skipped: no 7-Zip");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/read me "), "text").unwrap();
    for name in ["a.zip", "a.7z"] {
        let packed = Command::new(&seven.path)
            .current_dir(dir.path())
            .args(["a", "-bso0", name, "src"])
            .status();
        assert!(packed.unwrap().success());
        let dest = dir.path().join(format!("out-{name}"));
        extract(&dir.path().join(name), &dest).await;
        assert_eq!(
            std::fs::read_to_string(dest.join("src/read me ")).unwrap(),
            "text"
        );
    }
}
