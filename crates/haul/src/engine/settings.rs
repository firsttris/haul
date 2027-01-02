//! The settings as the engine follows them.

use anyhow::Result;

use super::Engine;
use crate::db::Settings;
use crate::events::Topic;

impl Engine {
    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }

    pub async fn update_settings(&self, s: Settings) -> Result<Settings> {
        let s = s.clamp();
        s.save(&self.db).await?;
        crate::cloudflare::configure(&s.cloudflare_solver, self.cfg.cf_solver.as_deref());
        *self.settings.write().unwrap() = s.clone();
        self.extractions.set_limit(s.extract_at_once);
        self.apply_speed(jiff::Timestamp::now());
        self.events.changed(Topic::Settings);
        self.wake.notify_one();
        self.wake_ip_watch();
        Ok(s)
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
}
