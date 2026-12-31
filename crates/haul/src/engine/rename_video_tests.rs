//! Renaming a video while yt-dlp loads it (the fake one of `video_tests.rs`).

use super::engine_tests::wait_for;
use super::video_tests::{add, setup};
use crate::db::{self, status};

/// yt-dlp knows the ending only at the end; the title it finds does not take the place of the name.
#[tokio::test]
async fn a_video_gets_its_ending_when_it_is_done() {
    let s = setup().await;
    let (_, id) = add(&s.e, "https://site.test/slow/1", true).await;
    wait_for(&s.e, id, status::DOWNLOADING).await;
    assert!(s.e.rename_download(id, Some("Vol. 2")).await.unwrap());
    let d = db::get_download(&s.e.db, id).await.unwrap().unwrap();
    assert_eq!(d.name, "My Clip");
    assert_eq!(d.renamed_to().as_deref(), Some("Vol. 2"));
    std::fs::write(s.root.join("go"), "").unwrap();
    let d = wait_for(&s.e, id, status::FINISHED).await;
    assert_eq!(d.name, "Vol. 2.mp4");
    assert_eq!(d.original_name.as_deref(), Some("My Clip [abc].mp4"));
    assert!(s.root.join("done/My Clip/Vol. 2.mp4").exists());
    s.e.shutdown().await;
}

/// Named after its title it loses only what yt-dlp adds to that, and a pause changes nothing.
#[tokio::test]
async fn a_video_can_be_called_like_its_title() {
    let s = setup().await;
    let (_, id) = add(&s.e, "https://site.test/slow/2", true).await;
    wait_for(&s.e, id, status::DOWNLOADING).await;
    s.e.rename_download(id, Some("My Clip.mp4")).await.unwrap();
    s.e.pause(&[id]).await.unwrap();
    std::fs::write(s.root.join("go"), "").unwrap();
    s.e.resume(&[id]).await.unwrap();
    let d = wait_for(&s.e, id, status::FINISHED).await;
    assert_eq!(d.name, "My Clip.mp4");
    s.e.shutdown().await;
}
