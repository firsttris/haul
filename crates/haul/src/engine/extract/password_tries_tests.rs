//! How often an archive is extracted while its password is looked for. The extractors are scripts
//! that end as the real ones did (unrar 5.61, 6.11 and 7.00, 7-Zip 23.01, p7zip 16.02) on archives
//! with a flipped byte, a wrong password (RAR4 and RAR5) and on a full disk.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use crate::db::status;
use crate::engine::early_tests::{download, package};
use crate::engine::engine_tests::engine_with;
use crate::engine::extract;
use crate::engine::script_extract_tests::seven;
use crate::plugins::PluginManager;

const DAMAGED: &str = "film.bin             - checksum error";
const RAR4_PASSWORD: &str =
    "Checksum error in the encrypted file film.bin. Corrupt file or wrong password.";
const RAR5_PASSWORD: &str = "Incorrect password for film.bin";
const FULL: &str = "Write error in the file film.bin [R]etry, [A]bort";

/// An extractor in `dir` that writes down each run and fails with `message` on stderr.
fn tool(dir: &Path, name: &str, code: i32, message: &str) {
    let path = dir.join(name);
    let log = dir.join("runs").display().to_string();
    let script = format!("#!/bin/sh\necho {name} >> '{log}'\necho '{message}' >&2\nexit {code}\n");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// An archive larger than any disk, with holes.
fn huge(path: &Path) {
    std::fs::File::create(path)
        .unwrap()
        .set_len(8 << 40)
        .unwrap();
}

/// Runs of `unrar` and `7z` for a RAR with two saved passwords (and its name as a third).
async fn runs(unrar: (i32, &str), seven: (i32, &str)) -> (usize, usize) {
    let dir = tempfile::tempdir().unwrap();
    tool(dir.path(), "unrar", unrar.0, unrar.1);
    tool(dir.path(), "7z", seven.0, seven.1);
    std::env::set_var("HAUL_UNRAR", dir.path().join("unrar"));
    std::env::set_var("HAUL_7Z", dir.path().join("7z"));
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let passwords = vec!["one".into(), "two".into()];
    e.set_archive_passwords(passwords).await.unwrap();
    let folder = e.cfg.done_dir.join("Season");
    std::fs::create_dir_all(&folder).unwrap();
    match unrar.1 == FULL {
        true => huge(&folder.join("film.rar")),
        false => std::fs::write(folder.join("film.rar"), "rar").unwrap(),
    }
    let pkg = package(&e).await;
    download(&e, pkg, "film.rar", status::FINISHED).await;
    let result = e.extract_package(pkg).await;
    std::env::remove_var("HAUL_UNRAR");
    std::env::remove_var("HAUL_7Z");
    assert!(result.is_err());
    e.shutdown().await;
    let log = std::fs::read_to_string(dir.path().join("runs")).unwrap();
    let count = |name: &str| log.lines().filter(|l| *l == name).count();
    (count("unrar"), count("7z"))
}

#[tokio::test(flavor = "multi_thread")]
async fn passwords_are_tried_only_where_one_can_help() {
    let _path = extract::PATH_LOCK.lock().await;
    // Damaged and not encrypted: no password repairs it.
    let seven = (2, "ERROR: CRC Failed : film.bin");
    assert_eq!(runs((3, DAMAGED), seven).await, (1, 1));
    let seven = (2, "ERROR: Data Error : film.bin");
    assert_eq!(runs((3, DAMAGED), seven).await, (1, 1));
    // A wrong password looks like damage in a RAR4: every one is tried.
    let seven = "ERROR: CRC Failed in encrypted file. Wrong password? : film.bin";
    assert_eq!(runs((3, RAR4_PASSWORD), (2, seven)).await, (4, 4));
    let seven = "ERROR: Wrong password : film.bin";
    assert_eq!(runs((11, RAR5_PASSWORD), (2, seven)).await, (4, 4));
    // One extractor cannot tell, the other asks for a password.
    assert_eq!(runs((3, DAMAGED), (2, seven)).await, (4, 4));
    // One crashed: what the other says does not have to be true.
    assert_eq!(runs((3, DAMAGED), (139, "")).await, (4, 4));
    // A full disk stays full.
    assert_eq!(runs((255, FULL), (2, "ERROR: E_FAIL")).await, (1, 0));
}

/// How often 7-Zip starts for a package's `archives` (folder and name) on a full disk.
async fn runs_on_a_full_disk(archives: &[(&str, &str)]) -> usize {
    let dir = tempfile::tempdir().unwrap();
    let full = "errno=28 : No space left on device";
    tool(dir.path(), "7z", 2, full);
    std::env::set_var("HAUL_7Z", dir.path().join("7z"));
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let pkg = package(&e).await;
    for (folder, name) in archives {
        let path = e.cfg.done_dir.join("Season").join(folder);
        std::fs::create_dir_all(&path).unwrap();
        huge(&path.join(name));
        download(&e, pkg, name, status::FINISHED).await;
        sqlx::query("UPDATE downloads SET subdir = ? WHERE name = ?")
            .bind(folder)
            .bind(name)
            .execute(&e.db)
            .await
            .unwrap();
    }
    let result = e.extract_package(pkg).await;
    std::env::remove_var("HAUL_7Z");
    assert!(result.is_err());
    e.shutdown().await;
    let log = std::fs::read_to_string(dir.path().join("runs")).unwrap();
    log.lines().count()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_full_disk_ends_the_run() {
    let _path = extract::PATH_LOCK.lock().await;
    assert_eq!(
        runs_on_a_full_disk(&[("", "a.zip"), ("", "b.zip")]).await,
        1
    );
    let folders = [("s1", "a.zip"), ("s2", "b.zip"), ("s3", "c.zip")];
    assert_eq!(runs_on_a_full_disk(&folders).await, 1);
}

/// 7-Zip prints the archive's path: its name is not what went wrong.
#[tokio::test(flavor = "multi_thread")]
async fn an_archive_named_like_a_full_disk_opens_with_a_saved_password() {
    let _path = extract::PATH_LOCK.lock().await;
    let Some(seven) = seven() else {
        eprintln!("skipped: 7-Zip is not installed");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
    let saved = vec!["secret".into()];
    e.set_archive_passwords(saved).await.unwrap();
    let folder = e.cfg.done_dir.join("Season");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(dir.path().join("film.txt"), "film").unwrap();
    let packed = std::process::Command::new(seven)
        .current_dir(dir.path())
        .args(["a", "-psecret"])
        .arg(folder.join("No Space Left.7z"))
        .arg("film.txt")
        .output()
        .unwrap();
    assert!(packed.status.success());
    let pkg = package(&e).await;
    download(&e, pkg, "No Space Left.7z", status::FINISHED).await;
    e.extract_package(pkg).await.unwrap();
    assert!(folder.join("film.txt").exists());
    e.shutdown().await;
}
