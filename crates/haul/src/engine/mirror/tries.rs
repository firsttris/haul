//! Which links of a file have failed for good after they had resolved: the hoster gave a direct
//! link, but its server does not deliver the file. The download goes on with another link then.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

/// By download.
#[derive(Default)]
pub(in crate::engine) struct Tries(Mutex<HashMap<i64, Links>>);

#[derive(Default)]
struct Links {
    /// The one that resolved last; none while links are being resolved.
    loading: Option<String>,
    failed: HashSet<String>,
}

impl Tries {
    /// The links not to ask again. Called at the start of an attempt.
    pub(in crate::engine) fn start(&self, id: i64) -> HashSet<String> {
        let mut all = self.0.lock().unwrap();
        let Some(links) = all.get_mut(&id) else {
            return HashSet::new();
        };
        links.loading = None;
        links.failed.clone()
    }

    pub(in crate::engine) fn resolved(&self, id: i64, url: &str) {
        let mut all = self.0.lock().unwrap();
        all.entry(id).or_default().loading = Some(url.to_string());
    }

    /// The attempts of a download have ended in a failure. Returns whether one of `urls`, its
    /// links, is still to be tried; if none is, all count again the next time.
    pub(in crate::engine) fn go_on(&self, id: i64, urls: &[String]) -> bool {
        let mut all = self.0.lock().unwrap();
        let Some(mut links) = all.remove(&id) else {
            return false;
        };
        let Some(url) = links.loading.take() else {
            return false;
        };
        links.failed.insert(url);
        let left = urls.iter().any(|u| !links.failed.contains(u));
        if left {
            all.insert(id, links);
        }
        left
    }

    pub(in crate::engine) fn forget(&self, id: i64) {
        self.0.lock().unwrap().remove(&id);
    }
}
