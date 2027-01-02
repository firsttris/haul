//! The queue: which downloads start when, and in how many slots.

use std::sync::atomic::{AtomicI64, AtomicU64, AtomicU8, AtomicUsize};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use tokio::sync::watch;

use super::{worker, Active, Engine, HosterRoute, Progress, Queued, Slot, PHASE_DOWNLOAD};
use crate::db::{self, status, Download};
use crate::events::Topic;
use crate::util::now_ms;

impl Engine {
    /// The parallel slots in use: a download waiting for a person's answer takes none.
    pub fn busy_slots(&self) -> usize {
        let active = self.active.lock().unwrap();
        active.values().filter(|a| a.progress.slot.taken()).count()
    }

    /// Gives free slots back to started downloads that wait for one (they come before the queue);
    /// returns how many are left.
    fn free_after_grants(&self) -> usize {
        let max = self.settings().max_parallel as usize;
        let active = self.active.lock().unwrap();
        let busy = |a: &&Active| a.progress.slot.taken();
        let mut free = max.saturating_sub(active.values().filter(busy).count());
        let mut ids: Vec<_> = active.keys().collect();
        ids.sort();
        for id in ids {
            if free > 0 && active[id].progress.slot.grant() {
                free -= 1;
            }
        }
        free
    }

    /// The hosters whose next downloads wait for one that is running (`Slot::holds_hoster`).
    pub(super) fn held_hosters(&self) -> Vec<HosterRoute> {
        let active = self.active.lock().unwrap();
        active
            .values()
            .filter(|a| a.progress.slot.holds_hoster())
            .map(|a| a.route.clone())
            .collect()
    }

    /// Every download from `plugin` waits until `until` (ms), with the hoster's message.
    pub(crate) fn set_hoster_wait(&self, plugin: &str, until: i64, message: &str) {
        let now = now_ms();
        tracing::info!(
            plugin,
            wait_s = (until - now) / 1000,
            "hoster limit: all its downloads wait"
        );
        let mut map = self.hoster_waits.lock().unwrap();
        let told = map.get(plugin).is_some_and(|w| w.until > now && w.told);
        map.insert(
            plugin.to_string(),
            super::limit::HosterWait {
                until,
                message: message.to_string(),
                told,
            },
        );
        drop(map);
        self.wake_ip_watch();
    }

    /// Resets hoster waits for IP change and restarts direct queued downloads.
    pub(super) async fn clear_hoster_waits_for_ip_change(&self) -> Result<u64> {
        let now = now_ms();
        let plugins: Vec<String> = {
            let mut map = self.hoster_waits.lock().unwrap();
            let plugins = map
                .iter()
                .filter(|(_, w)| w.until > now)
                .map(|(p, _)| p.clone())
                .collect();
            map.clear();
            plugins
        };
        if plugins.is_empty() {
            return Ok(0);
        }
        let changed = sqlx::query(
            "UPDATE downloads
             SET retry_at = NULL, error = NULL
             WHERE status = ?
               AND plugin_id IN (SELECT value FROM json_each(?))
               AND retry_at IS NOT NULL
               AND retry_at > ?
               AND package_id IN (SELECT id FROM packages WHERE proxy_id IS NULL)",
        )
        .bind(status::QUEUED)
        .bind(serde_json::to_string(&plugins)?)
        .bind(now)
        .execute(&self.db)
        .await?
        .rows_affected();
        if changed > 0 {
            self.events.changed(Topic::Downloads);
        }
        self.wake.notify_one();
        Ok(changed)
    }

    /// Puts queued downloads of limited hosters on hold (retry_at and the message), so the
    /// scheduler skips them and the UI shows why; also those queued after the limit came. Not
    /// those with a mirror on a hoster that is not limited.
    pub(super) async fn apply_hoster_waits(&self) -> Result<()> {
        let now = now_ms();
        let waits: Vec<(String, i64, String)> = {
            let mut map = self.hoster_waits.lock().unwrap();
            map.retain(|_, w| w.until > now);
            map.iter()
                .map(|(p, w)| (p.clone(), w.until, w.message.clone()))
                .collect()
        };
        let limited: Vec<&str> = waits.iter().map(|(p, _, _)| p.as_str()).collect();
        let limited = serde_json::to_string(&limited)?;
        for (plugin, until, message) in &waits {
            let changed = sqlx::query(
                "UPDATE downloads SET retry_at = ?, error = ?
                 WHERE plugin_id = ? AND status = ? AND (retry_at IS NULL OR retry_at < ?)
                   AND NOT EXISTS (SELECT 1 FROM download_mirrors m
                                   WHERE m.download_id = downloads.id AND m.online != 'offline'
                                     AND COALESCE(m.plugin_id, '') NOT IN (SELECT value FROM json_each(?)))",
            )
            .bind(until)
            .bind(message)
            .bind(plugin)
            .bind(status::QUEUED)
            .bind(until)
            .bind(&limited)
            .execute(&self.db)
            .await?
            .rows_affected();
            if changed > 0 {
                self.events.changed(Topic::Downloads);
                self.wake_ip_watch();
            }
        }
        Ok(())
    }

    pub(super) async fn fill_slots(self: &Arc<Self>) -> Result<()> {
        if self.shutdown.is_cancelled() {
            return Ok(());
        }
        self.apply_hoster_waits().await?;
        let paid = self.paid_routes().await?;
        // Again as long as something starts: the first links may be all of one hoster that serves
        // one at a time, and leave slots to those behind them.
        loop {
            let free = self.free_after_grants();
            if free == 0
                || self.shutdown.is_cancelled()
                || !self.start_queued(&self.next_queued(free + 8, &paid).await?, &paid)
            {
                return Ok(());
            }
        }
    }

    /// The next downloads in the queue's order, without those of the hosters that have to wait.
    pub(super) async fn next_queued(
        &self,
        limit: usize,
        paid: &super::transfer_hold::PaidRoutes,
    ) -> Result<Vec<Queued>> {
        let now = now_ms();
        let held = self.held_hosters();
        let blocked = self.transfer_holds.blocked_routes(&self.plugins, paid, now);
        let queued = sqlx::query_as(
            "WITH queue AS (
                 SELECT d.*, p.proxy_id, COALESCE(p.position, p.id) AS place, COALESCE(d.plugin_id, SUBSTR(after, 1, INSTR(after, '/') - 1)) AS hoster
                 FROM (SELECT *, SUBSTR(url, INSTR(url, '://') + 3) || '/' AS after FROM downloads) d
                 JOIN packages p ON p.id = d.package_id
             )
             SELECT d.id, d.plugin_id, d.hoster, d.proxy_id,
                    EXISTS (SELECT 1 FROM download_mirrors m WHERE m.download_id = d.id) AS mirrored
             FROM queue d
             WHERE d.status = ? AND d.hold = 0 AND (d.retry_at IS NULL OR d.retry_at <= ?)
               AND NOT EXISTS (SELECT 1 FROM json_each(?) held
                               WHERE held.value ->> 'hoster' = d.hoster
                                 AND held.value ->> 'proxy_id' IS d.proxy_id)
               AND (EXISTS (SELECT 1 FROM download_mirrors m
                            WHERE m.download_id = d.id AND m.online != 'offline'
                              AND NOT EXISTS (SELECT 1 FROM json_each(?) blk
                                              WHERE blk.value ->> 'hoster' = m.plugin_id
                                                AND blk.value ->> 'proxy_id' IS d.proxy_id))
                    OR NOT EXISTS (SELECT 1 FROM json_each(?) blk
                                   WHERE blk.value ->> 'hoster' = d.hoster
                                     AND blk.value ->> 'proxy_id' IS d.proxy_id))
             ORDER BY d.place, d.id LIMIT ?",
        )
        .bind(status::QUEUED)
        .bind(now)
        .bind(serde_json::to_string(&held)?)
        .bind(serde_json::to_string(&blocked)?)
        .bind(serde_json::to_string(&blocked)?)
        .bind(limit as i64)
        .fetch_all(&self.db)
        .await?;
        Ok(queued)
    }

    /// Starts the downloads while there are free slots. Slots and hoster limits count as they are
    /// now: both can change while the queue is read, by the settings or by a download that just
    /// ran into its hoster's limit. Returns whether any started.
    pub(super) fn start_queued(
        self: &Arc<Self>,
        queued: &[Queued],
        paid: &super::transfer_hold::PaidRoutes,
    ) -> bool {
        let mut started = false;
        let now = now_ms();
        for next in queued {
            // In this order: a worker reports its hoster's limit before it gives up its slot.
            if self.busy_slots() >= self.settings().max_parallel as usize {
                break;
            }
            let plugin_id = next.plugin_id.as_deref();
            let plugin = plugin_id.and_then(|p| self.plugins.get(p));
            // With mirrors the links decide (`resolve.rs`).
            if plugin_id.is_some_and(|p| !next.mirrored && self.hoster_wait(p).is_some())
                || self.held_hosters().contains(&next.route)
            {
                continue;
            }
            let check_hold = !next.mirrored && !paid.covers_hoster(plugin.as_deref());
            if check_hold {
                let max_free = plugin.and_then(|p| p.max_free_downloads);
                if !self
                    .transfer_holds
                    .try_acquire_start(&next.route, next.id, max_free, now)
                {
                    continue;
                }
            }
            if self.start_worker(next) {
                started = true;
            } else if check_hold {
                self.transfer_holds.clear_probe(next.id);
            }
        }
        started
    }

    /// Until when the hoster's limit holds, with its message (`set_hoster_wait`).
    pub(super) fn hoster_wait(&self, plugin: &str) -> Option<(i64, String)> {
        let waits = self.hoster_waits.lock().unwrap();
        waits
            .get(plugin)
            .filter(|w| w.until > now_ms())
            .map(|w| (w.until, w.message.clone()))
    }

    /// Whether another download without a plugin loads from the server of `d` (its link's host).
    pub(super) async fn server_serves_another(&self, d: &Download) -> Result<bool> {
        let host = |url: &str| Some(url::Url::parse(url).ok()?.host_str()?.to_string());
        if self.plugins.find_for(&d.url).is_some() {
            return Ok(false);
        }
        let loading: Vec<i64> = {
            let active = self.active.lock().unwrap();
            let others = active.iter().filter(|(id, _)| **id != d.id);
            others
                .filter(|(_, a)| a.progress.loads())
                .map(|(id, _)| *id)
                .collect()
        };
        for id in loading {
            let other = db::get_download(&self.db, id).await?;
            if other.is_some_and(|o| host(&o.url) == host(&d.url)) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn start_worker(self: &Arc<Self>, next: &Queued) -> bool {
        let id = next.id;
        let route = next.route.clone();
        let serial = next
            .plugin_id
            .as_deref()
            .and_then(|p| self.plugins.get(p))
            .is_some_and(|p| p.serial);
        let mut active = self.active.lock().unwrap();
        if active.contains_key(&id) {
            return false;
        }
        let cancel = self.shutdown.child_token();
        let progress = Arc::new(Progress {
            done: AtomicU64::new(0),
            size: AtomicI64::new(-1),
            phase: AtomicU8::new(PHASE_DOWNLOAD),
            transferring: AtomicUsize::new(0),
            slot: Slot::new(self.wake.clone(), serial),
        });
        let (tx, rx) = watch::channel(false);
        let this = self.clone();
        let (c, p) = (cancel.clone(), progress.clone());
        // Started while `active` is locked: the task's own removal waits for the entry.
        let task = tokio::spawn(async move {
            if worker::run(&this, id, &c, &p).await {
                this.script_state.ended();
            }
            this.forget_worker(id, &p);
            let _ = tx.send(true);
            this.download_changed(id).await;
            this.check_hoster_limits().await;
            this.wake.notify_one();
            this.check_queue_end().await;
        });
        active.insert(
            id,
            Active {
                route,
                cancel,
                progress,
                exited: rx,
                task: task.abort_handle(),
            },
        );
        true
    }

    /// Removes the worker of `id` from the active ones, if it is still the run with `progress`
    /// (a stuck run given up by `stop_worker` must not remove the next one).
    fn forget_worker(&self, id: i64, progress: &Arc<Progress>) {
        let released = self.transfer_holds.release_transfer(id);
        let removed = {
            let mut active = self.active.lock().unwrap();
            if active
                .get(&id)
                .is_some_and(|a| Arc::ptr_eq(&a.progress, progress))
            {
                active.remove(&id);
                true
            } else {
                false
            }
        };
        if released {
            self.events.changed(Topic::Downloads);
            self.wake.notify_one();
        }
        if removed && !self.hoster_waits.lock().unwrap().is_empty() {
            self.wake_ip_watch();
        }
    }

    /// [`stop_worker`](Self::stop_worker) for those of `ids` that run, all at the same time.
    pub(super) async fn stop_workers(&self, ids: &[i64]) {
        let running: Vec<i64> = {
            let active = self.active.lock().unwrap();
            let runs = |id: &&i64| active.contains_key(id);
            ids.iter().filter(runs).copied().collect()
        };
        futures::future::join_all(running.into_iter().map(|id| self.stop_worker(id))).await;
    }

    /// Cancels a running worker and waits until it has persisted its state.
    async fn stop_worker(&self, id: i64) {
        let exited = {
            let active = self.active.lock().unwrap();
            active.get(&id).map(|a| {
                a.cancel.cancel();
                a.exited.clone()
            })
        };
        let Some(mut rx) = exited else { return };
        if tokio::time::timeout(Duration::from_secs(15), rx.wait_for(|x| *x))
            .await
            .is_err()
        {
            // Stuck past its cancellation: stop it where it waits and give up its slot, or the
            // slot stays taken until the server restarts.
            tracing::warn!(id, "worker did not stop within 15 s, aborting it");
            let gone = self.active.lock().unwrap().remove(&id);
            self.transfer_holds.release_transfer(id);
            if let Some(a) = gone {
                a.task.abort();
            }
            self.events.changed(Topic::Downloads);
            self.wake.notify_one();
        }
    }
}
