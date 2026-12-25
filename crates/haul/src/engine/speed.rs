//! How fast downloads may load now: at the usual limit, or slowly, by the time of day or
//! because someone switched it.

use jiff::{tz::TimeZone, SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use super::Engine;
use crate::db::{self, Settings};
use crate::events::Topic;

/// Settings key of the switch, apart from `Settings`: saving the form must not undo it.
const SWITCH: &str = "speed_switch";

/// What someone switched by hand. It holds until the times would change the speed anyway,
/// without times until it is switched back.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Switch {
    slow: bool,
    /// Whether it was slow by the time of day when it was switched.
    by_time: bool,
    /// When, in seconds since 1970.
    at: i64,
}

impl Switch {
    /// Whether the times have changed the speed since, also while Haul was off. A day back is
    /// enough: by then they have been through both.
    fn is_over(&self, settings: &Settings, now: Timestamp) -> bool {
        let minutes = (now.as_second() - self.at).clamp(0, 24 * 3600) / 60;
        (0..=minutes)
            .map(|ago| now - SignedDuration::from_mins(ago))
            .any(|at| slow_by_time(settings, at) != self.by_time)
    }
}

#[derive(Default)]
pub struct Speed {
    switch: Option<Switch>,
    slow: bool,
    /// KiB/s, 0 = unlimited.
    limit: u32,
}

impl Speed {
    pub(super) async fn load(db: &db::Db, settings: &Settings) -> anyhow::Result<Self> {
        let switch = db::get_setting(db, SWITCH).await?;
        let switch: Option<Switch> = switch.and_then(|s| serde_json::from_str(&s).ok());
        Ok(Self {
            switch: switch.filter(|s| !s.is_over(settings, Timestamp::now())),
            ..Self::default()
        })
    }
}

impl Engine {
    /// Whether downloads run slowly, and the limit in KiB/s that holds now (0 = unlimited).
    pub fn speed_now(&self) -> (bool, u32) {
        let speed = self.speed.lock().unwrap();
        (speed.slow, speed.limit)
    }

    /// Slow or not from now on, whatever the time of day says.
    pub async fn switch_speed(&self, slow: bool) -> anyhow::Result<()> {
        self.switch_speed_at(slow, Timestamp::now()).await
    }

    pub(super) async fn switch_speed_at(&self, slow: bool, now: Timestamp) -> anyhow::Result<()> {
        let by_time = slow_by_time(&self.settings(), now);
        let at = now.as_second();
        let switch = Switch { slow, by_time, at };
        db::set_setting(&self.db, SWITCH, &serde_json::to_string(&switch)?).await?;
        self.speed.lock().unwrap().switch = Some(switch);
        self.apply_speed(now);
        Ok(())
    }

    /// Sets the limit for this moment; called every second and when something was changed.
    pub(super) fn apply_speed(&self, now: Timestamp) {
        let settings = self.settings();
        let by_time = slow_by_time(&settings, now);
        let mut speed = self.speed.lock().unwrap();
        // The stored one is found to be over when it is loaded.
        speed.switch = speed.switch.filter(|s| s.by_time == by_time);
        let slow = speed.switch.map_or(by_time, |s| s.slow);
        let limit = match slow {
            // Never faster than usual, whatever the slow limit says.
            true => match settings.speed_limit_kib {
                0 => settings.slow_limit_kib,
                usual => usual.min(settings.slow_limit_kib),
            },
            false => settings.speed_limit_kib,
        };
        if (speed.slow, speed.limit) == (slow, limit) {
            return;
        }
        (speed.slow, speed.limit) = (slow, limit);
        self.limiter.set_limit(limit);
        self.events.changed(Topic::Settings);
    }
}

/// Whether the times in the settings make it slow at `now`. From and to the same: all day.
fn slow_by_time(s: &Settings, now: Timestamp) -> bool {
    if !s.slow_daily {
        return false;
    }
    let zone = TimeZone::get(&s.time_zone).unwrap_or(TimeZone::UTC);
    let local = now.to_zoned_datetime(zone);
    let minute = local.hour() as u16 * 60 + local.minute() as u16;
    if s.slow_from < s.slow_to {
        (s.slow_from..s.slow_to).contains(&minute)
    } else {
        minute >= s.slow_from || minute < s.slow_to
    }
}
