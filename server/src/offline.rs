//! Downloaded ("offline") playlists: every track of them is kept in the media cache, so it
//! starts at once and keeps playing when YouTube is slow. The files count against
//! CCYT_CACHE_MB but are never removed to make room; when the kept files alone fill the
//! cache, downloading stops until room is made (a playlist is no longer downloaded or
//! CCYT_CACHE_MB is raised).

use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use crate::cache::Kind;
use crate::AppState;

/// Audio ids of every track in a downloaded playlist.
pub fn wanted(s: &AppState) -> HashSet<String> {
    s.playlists
        .map
        .lock()
        .unwrap()
        .values()
        .filter(|p| p.offline)
        .flat_map(|p| p.tracks.iter().map(|t| t.id.clone()))
        .collect()
}

/// Runs for the whole server life: downloads what is missing whenever a playlist changes
/// (`s.offline_wake`) and every 10 minutes (to retry tracks that failed).
pub async fn run(s: Arc<AppState>) {
    let Some(cache) = s.cache.clone() else { return };
    loop {
        let ids = wanted(&s);
        cache.set_keep(ids.clone());
        let mut missing: Vec<String> = ids.into_iter().filter(|id| !cache.has(Kind::Audio, id)).collect();
        missing.sort();
        let mut done = 0;
        let mut full = false;
        let mut failed = std::collections::HashSet::new();
        for id in missing {
            // the playlist may have changed meanwhile
            if !wanted(&s).contains(&id) || cache.has(Kind::Audio, &id) {
                continue;
            }
            if cache.kept_bytes() >= cache.max_bytes() {
                full = true;
                break;
            }
            let res = match s.yt.stream_info(&id, false, false).await {
                Ok(si) => cache.fetch(Kind::Audio, &id, si).await,
                Err(e) => Err(e),
            };
            match res {
                Ok(true) => {
                    done += 1;
                    s.web.notify("playlists", "*");
                }
                Ok(false) => {}
                Err(e) => {
                    warn!("offline", "could not download {id}: {e:#}");
                    failed.insert(id.clone());
                    s.offline_failed.lock().unwrap().insert(id);
                    s.web.notify("playlists", "*");
                }
            }
        }
        // after a whole pass only the tracks that failed in it stay marked
        if !full {
            *s.offline_failed.lock().unwrap() = failed;
        }
        if full && !s.offline_full.swap(true, Ordering::Relaxed) {
            warn!("offline", "the cache is full of downloaded playlists: raise CCYT_CACHE_MB to download more");
            s.web.notify("playlists", "*");
        } else if !full && s.offline_full.swap(false, Ordering::Relaxed) {
            s.web.notify("playlists", "*");
        }
        if done > 0 {
            good!("offline", "downloaded {done} track(s) of playlists");
        }
        let _ = tokio::time::timeout(Duration::from_secs(600), s.offline_wake.notified()).await;
    }
}
