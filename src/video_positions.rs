//! Bounded per-window video resume positions.
//!
//! Remembers where the user stopped each video so revisiting it resumes near
//! that timestamp. The store is bounded: it retains at most `LIMIT` distinct
//! paths and evicts the least recently remembered entry beyond that, so a long
//! session that watches many videos cannot accumulate unbounded path strings.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

/// Distinct videos whose stop position is retained per window.
pub const LIMIT: usize = 64;

pub struct ResumePositions {
    // Recency order: front is the least recently remembered, back the newest.
    entries: VecDeque<(PathBuf, i64)>,
    limit: usize,
}

impl ResumePositions {
    pub fn new() -> Self {
        Self {
            entries: VecDeque::new(),
            limit: LIMIT,
        }
    }

    /// Stored stop timestamp for `path`, or `None` when never remembered.
    /// Paths are unique in the store, so a forward scan is sufficient.
    pub fn get(&self, path: &Path) -> Option<i64> {
        self.entries
            .iter()
            .find(|(candidate, _)| candidate == path)
            .map(|(_, timestamp)| *timestamp)
    }

    /// Remember the stop timestamp for `path`, refreshing its recency and
    /// evicting the least recently remembered entry when the bound is exceeded.
    pub fn remember(&mut self, path: PathBuf, timestamp: i64) {
        self.entries.retain(|(candidate, _)| candidate != &path);
        self.entries.push_back((path, timestamp));
        while self.entries.len() > self.limit {
            self.entries.pop_front();
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(name: &str) -> PathBuf {
        PathBuf::from(name)
    }

    #[test]
    fn remembers_and_returns_stopped_timestamp() {
        let mut store = ResumePositions::new();
        assert_eq!(store.get(&path("a.mp4")), None);
        assert!(store.is_empty());
        store.remember(path("a.mp4"), 3_000);
        assert_eq!(store.get(&path("a.mp4")), Some(3_000));
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn re_membering_refreshes_timestamp_without_duplicates() {
        let mut store = ResumePositions::new();
        store.remember(path("a.mp4"), 1_000);
        store.remember(path("b.mp4"), 2_000);
        store.remember(path("a.mp4"), 5_000);
        assert_eq!(store.len(), 2);
        assert_eq!(store.get(&path("a.mp4")), Some(5_000));
    }

    #[test]
    fn stays_bounded_under_many_videos() {
        let mut store = ResumePositions::new();
        for index in 0..(LIMIT + 40) {
            store.remember(path(&index.to_string()), index as i64);
        }
        assert_eq!(store.len(), LIMIT);
    }

    #[test]
    fn evicts_least_recently_remembered_first() {
        let mut store = ResumePositions::new();
        for index in 0..LIMIT {
            store.remember(path(&index.to_string()), index as i64);
        }
        // Touch the oldest entry so it becomes the most recently remembered.
        store.remember(path("0"), -1);
        // One more insertion exceeds the bound and must evict the next oldest.
        store.remember(path("overflow"), 99);
        assert_eq!(store.len(), LIMIT);
        assert_eq!(store.get(&path("0")), Some(-1));
        assert_eq!(store.get(&path("1")), None);
        assert_eq!(store.get(&path("overflow")), Some(99));
    }
}
