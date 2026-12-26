//! A fake `unrar` that reproduces #207: `x` truncates paths with a non-ASCII name or fails with
//! exit code 9 (`Cannot create directory … File exists`), while `e` extracts the files flat.

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use super::attempt::extract_one;
use super::contents::Contents;
use super::PATH_LOCK;
use crate::db::{self, status};
use crate::engine::engine_tests::engine_with;
use crate::engine::AddLinks;
use crate::plugins::PluginManager;

const FAKE: &str = r#"#!/usr/bin/env python3
import json, os, sys
here = os.path.dirname(os.path.abspath(__file__))
spec = json.load(open(os.path.join(here, "spec.json")))
args = sys.argv[1:]
mode = args[0]
if mode == "lt":
    pw = next((a[2:] for a in args if a.startswith("-p")), "")
    if spec.get("password") and pw != spec["password"]:
        sys.exit(11)
    print("UNRAR 6.21 freeware\n\nArchive: a.rar\nDetails: RAR 5, volume\n")
    for name, content in spec["listed"]:
        print("        Name: " + name)
        print("        Type: File")
        print("        Size: " + str(len(content)))
    sys.exit(0)
pwarg = next((a[2:] for a in args if a.startswith("-p")), "")
if spec.get("password") and pwarg != spec["password"]:
    print("ERROR: Wrong password")
    sys.exit(11)
dest = args[-1].rstrip("/")
def write(relative, content):
    path = os.path.join(dest, relative)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    open(path, "w").write(content)
if mode == "e":
    for name, content in spec.get("flat", []):
        write(name, content)
    print("All OK")
    sys.exit(spec.get("e_exit", 0))
if mode == "x":
    for relative, content in spec.get("x_files", []):
        write(relative, content)
    for relative in spec.get("x_dirs", []):
        os.makedirs(os.path.join(dest, relative), exist_ok=True)
    if spec.get("x_error"):
        print(spec["x_error"])
    print("All OK" if not spec.get("x_exit") else "Total errors: 1")
    sys.exit(spec.get("x_exit", 0))
sys.exit(2)
"#;

/// `unrar` points at the fake, `7-Zip` at nothing, and the old values come back.
struct FakeTools {
    path: Option<OsString>,
    unrar: Option<OsString>,
    seven: Option<OsString>,
}

impl FakeTools {
    fn new(bin: &Path) -> Self {
        let saved = Self {
            path: std::env::var_os("PATH"),
            unrar: std::env::var_os("HAUL_UNRAR"),
            seven: std::env::var_os("HAUL_7Z"),
        };
        std::env::set_var("PATH", format!("{}:/usr/bin:/bin", bin.display()));
        std::env::set_var("HAUL_UNRAR", bin.join("unrar"));
        std::env::set_var("HAUL_7Z", bin.join("no-such-7z"));
        saved
    }
}

impl Drop for FakeTools {
    fn drop(&mut self) {
        for (name, value) in [
            ("PATH", &self.path),
            ("HAUL_UNRAR", &self.unrar),
            ("HAUL_7Z", &self.seven),
        ] {
            match value {
                Some(v) => std::env::set_var(name, v),
                None => std::env::remove_var(name),
            }
        }
    }
}

/// Sets the fake up with `spec` and returns its folder, the archive and the destination.
fn setup(dir: &Path, spec: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = bin.join("unrar");
    std::fs::write(&script, FAKE).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(bin.join("spec.json"), spec).unwrap();
    let archive = dir.join("Film.part01.rar");
    std::fs::write(&archive, b"Rar!\x1a\x07\x01\x00").unwrap();
    (archive, dir.join("Film"))
}

fn spec_listed() -> &'static str {
    // JSON arrays because the fake writes files from the same pairs; base names are the flat ones.
    r#"{
      "password": "secret",
      "listed": [
        ["Top (x.y)/base.pkg", "abc"],
        ["Top (x.y)/DLC (1.0)/extra.pkg", "hello"]
      ],
      "x_files": [["Top (x.y)/base.pkg", "abc"]],
      "x_dirs": ["DLC"],
      "flat": [["base.pkg", "abc"], ["extra.pkg", "hello"]]
    }"#
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

async fn run(dir: &Path, archive: &Path, dest: &Path) -> Result<String, String> {
    let passwords = ["secret".to_string()];
    let result = extract_one(
        archive,
        dest,
        &passwords,
        &Contents::default(),
        &Default::default(),
        &mut |_| {},
    )
    .await;
    let _ = dir;
    result
        .map(|opened| opened.password)
        .map_err(|e| crate::i18n::german(&e.message))
}

#[tokio::test]
async fn a_silently_truncated_path_is_extracted_flat_and_put_back() {
    let _path = PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let (archive, dest) = setup(dir.path(), spec_listed());
    let _tools = FakeTools::new(&dir.path().join("bin"));
    assert_eq!(run(dir.path(), &archive, &dest).await, Ok("secret".into()));
    assert_eq!(read(&dest.join("Top (x.y)/base.pkg")), "abc");
    assert_eq!(read(&dest.join("Top (x.y)/DLC (1.0)/extra.pkg")), "hello");
    assert!(archive.is_file());
}

#[tokio::test]
async fn unrar_exit_9_without_a_list_before_the_password_falls_back_too() {
    let _path = PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let spec = spec_listed().replace(
        r#""x_files": [["Top (x.y)/base.pkg", "abc"]],
      "x_dirs": ["DLC"],"#,
        r#""x_files": [["Top (x.y)", "abc"]],
      "x_dirs": [],
      "x_exit": 9,
      "x_error": "Cannot create directory Top (x.y)/DLC (1.0) · File exists · Total errors: 1","#,
    );
    let (archive, dest) = setup(dir.path(), &spec);
    let _tools = FakeTools::new(&dir.path().join("bin"));
    assert_eq!(run(dir.path(), &archive, &dest).await, Ok("secret".into()));
    assert_eq!(read(&dest.join("Top (x.y)/base.pkg")), "abc");
    assert_eq!(read(&dest.join("Top (x.y)/DLC (1.0)/extra.pkg")), "hello");
}

#[tokio::test]
async fn a_lossy_listing_leaves_the_recovered_files_flat() {
    let _path = PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let spec = spec_listed()
        .replace("Top (x.y)", "Top ??")
        .replace("DLC (1.0)", "DLC ?");
    let (archive, dest) = setup(dir.path(), &spec);
    let _tools = FakeTools::new(&dir.path().join("bin"));
    assert_eq!(run(dir.path(), &archive, &dest).await, Ok("secret".into()));
    assert_eq!(read(&dest.join("base.pkg")), "abc");
    assert_eq!(read(&dest.join("extra.pkg")), "hello");
    assert!(!dest.join("Top ??").exists());
}

#[tokio::test]
async fn a_flat_extraction_that_is_incomplete_again_fails_and_keeps_the_archive() {
    let _path = PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let spec = spec_listed().replace(
        r#""flat": [["base.pkg", "abc"], ["extra.pkg", "hello"]]"#,
        r#""flat": [["base.pkg", "abc"]]"#,
    );
    let (archive, dest) = setup(dir.path(), &spec);
    let _tools = FakeTools::new(&dir.path().join("bin"));
    let err = run(dir.path(), &archive, &dest).await.unwrap_err();
    assert!(
        err.contains("nicht alle Dateien des Archivs entpackt"),
        "{err}"
    );
    assert!(archive.is_file());
    assert!(!dest.join("Top (x.y)").exists());
    assert!(!dest.join("base.pkg").exists());
}

#[tokio::test]
async fn a_complete_extraction_is_not_extracted_a_second_time() {
    let _path = PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let spec = spec_listed().replace(
        r#""x_files": [["Top (x.y)/base.pkg", "abc"]],
      "x_dirs": ["DLC"],"#,
        r#""x_files": [["Top (x.y)/base.pkg", "abc"], ["Top (x.y)/DLC (1.0)/extra.pkg", "hello"]],
      "x_dirs": [],
      "flat": [],"#,
    );
    let (archive, dest) = setup(dir.path(), &spec);
    let _tools = FakeTools::new(&dir.path().join("bin"));
    assert_eq!(run(dir.path(), &archive, &dest).await, Ok("secret".into()));
    assert_eq!(read(&dest.join("Top (x.y)/DLC (1.0)/extra.pkg")), "hello");
}

/// The incomplete extraction fails the package and keeps the `.rar` volumes that `deleteArchives`
/// would otherwise remove after a successful extraction.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_extraction_keeps_the_archives_even_with_delete_archives_on() {
    let _path = PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let spec = spec_listed().replace(
        r#""flat": [["base.pkg", "abc"], ["extra.pkg", "hello"]]"#,
        r#""flat": [["base.pkg", "abc"]]"#,
    );
    let fake = dir.path().join("fake");
    std::fs::create_dir_all(&fake).unwrap();
    let (archive, _) = setup(&fake, &spec);
    let _tools = FakeTools::new(&fake.join("bin"));
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let folder = e.cfg.done_dir.join("Film");
    std::fs::create_dir_all(&folder).unwrap();
    let pkg = e
        .add_links(AddLinks {
            links: "http://127.0.0.1:9/Film.rar".into(),
            package_name: Some("Film".into()),
            passwords: Some("secret".into()),
            delete_archives: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
    sqlx::query("UPDATE packages SET collector = 0 WHERE id = ?")
        .bind(pkg)
        .execute(&e.db)
        .await
        .unwrap();
    sqlx::query("UPDATE downloads SET status = ?, name = ? WHERE package_id = ?")
        .bind(status::FINISHED)
        .bind("Film.part01.rar")
        .bind(pkg)
        .execute(&e.db)
        .await
        .unwrap();
    std::fs::rename(archive, folder.join("Film.part01.rar")).unwrap();
    assert!(e.extract_package(pkg).await.is_err());
    assert!(folder.join("Film.part01.rar").is_file());
    assert!(!folder.join("base.pkg").exists());
    let stored = db::get_package(&e.db, pkg).await.unwrap().unwrap();
    assert_eq!(stored.extract.as_deref(), Some("failed"));
    e.shutdown().await;
}

/// Without a list (an archive with a comment) nobody can tell that `unrar e` wrote one file over
/// another of the same name: that must not pass as a complete extraction.
#[tokio::test]
async fn files_lost_by_a_flat_extraction_without_a_list_are_no_success() {
    let _path = PATH_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let spec = r#"{
      "listed": [],
      "x_files": [["CD1", "one"]],
      "x_exit": 9,
      "x_error": "Cannot create directory CD1/Sub · File exists · Total errors: 1",
      "flat": [["film.avi", "one"], ["film.avi", "second"]]
    }"#;
    let (archive, dest) = setup(dir.path(), spec);
    let _tools = FakeTools::new(&dir.path().join("bin"));
    let none = ["".to_string()];
    let listed = super::contents::contents(&archive).await;
    let opened = extract_one(
        &archive,
        &dest,
        &none,
        &listed,
        &Default::default(),
        &mut |_| {},
    )
    .await;
    assert!(
        opened.is_err(),
        "reported as complete, with only {:?}",
        opened.unwrap().names
    );
}
