//! The end of the engine.

use std::time::Duration;

use tokio_util::sync::WaitForCancellationFutureOwned;

use super::Engine;

impl Engine {
    /// Tells the workers, the scheduler and the live events to end, without waiting for them.
    pub fn begin_shutdown(&self) {
        self.shutdown.cancel();
        self.scripts.stop();
    }

    /// Resolves when Haul is about to stop.
    pub fn stopping(&self) -> WaitForCancellationFutureOwned {
        self.shutdown.clone().cancelled_owned()
    }

    /// Stops all workers and extractions and waits until the workers have written their progress.
    pub async fn shutdown(&self) {
        self.begin_shutdown();
        let waits: Vec<_> = {
            let active = self.active.lock().unwrap();
            active
                .values()
                .map(|a| {
                    a.cancel.cancel();
                    a.exited.clone()
                })
                .collect()
        };
        for mut w in waits {
            let _ = tokio::time::timeout(Duration::from_secs(10), w.wait_for(|x| *x)).await;
        }
        self.extractions.ended().await;
        // Until their packages told that they are finished.
        self.script_state.completed().await;
        self.scripts.saved().await;
        self.notifier.flush().await;
    }
}
