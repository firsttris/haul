use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;

use crate::db::{self, Download, Settings};
use crate::engine::Engine;
use crate::events::Topic;
use crate::util;

impl Engine {
    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }

    pub async fn update_settings(&self, s: Settings) -> Result<Settings> {
        let s = s.clamp();
        s.save(&self.db).await?;
        crate::cloudflare::configure(&s.cloudflare_solver, self.cfg.cf_solver.as_deref());
        *self.settings.write().unwrap() = s.clone();
        self.apply_speed(jiff::Timestamp::now());
        self.events.changed(Topic::Settings);
        self.wake.notify_one();
        Ok(s)
    }

    pub(crate) async fn flush_retry_state(&self) -> Result<()> {
        tracing::info!("IP changed, flushing retry_at and hoster_waits");
        self.hoster_waits.lock().unwrap().clear();
        sqlx::query("UPDATE downloads SET retry_at = NULL WHERE retry_at IS NOT NULL")
            .execute(&self.db)
            .await?;
        self.events.changed(Topic::Downloads);
        self.wake.notify_one();
        Ok(())
    }


    /// After its profile is deleted: new packages go out directly.
    pub async fn forget_default_proxy(&self, id: i64) -> Result<()> {
        let _change = self.settings_change.lock().await;
        let mut settings = self.settings();
        if settings.default_proxy == Some(id) {
            settings.default_proxy = None;
            self.update_settings(settings).await?;
        }
        Ok(())
    }

    pub fn wake(&self) {
        self.wake.notify_one();
    }

    pub fn active_count(&self) -> usize {
        self.active.lock().unwrap().len()
    }

    pub fn tmp_path(&self, id: i64) -> PathBuf {
        self.cfg.tmp_dir.join(format!("{id}.part"))
    }

    /// The done folder: where finished downloads go and what the Done view shows.
    pub fn done_dir(&self) -> PathBuf {
        self.done_dir.read().unwrap().clone()
    }

    /// Moves the done folder for what finishes from now on (desktop settings); the files
    /// already there stay where they are.
    pub fn set_done_dir(&self, dir: PathBuf) {
        *self.done_dir.write().unwrap() = dir;
        self.events.changed(Topic::Settings);
    }

    pub fn package_dir(&self, pkg: &db::Package) -> PathBuf {
        let rel = util::sanitize_rel_dir(&pkg.target_dir);
        if rel.is_empty() {
            self.done_dir()
        } else {
            self.done_dir().join(rel)
        }
    }

    /// Where a finished download goes: the package folder, or its subfolder from the crawl.
    pub fn download_dir(&self, pkg: &db::Package, d: &Download) -> PathBuf {
        let dir = self.package_dir(pkg);
        match d.subdir.as_deref().map(util::sanitize_rel_dir) {
            Some(sub) if !sub.is_empty() => dir.join(sub),
            _ => dir,
        }
    }
}
