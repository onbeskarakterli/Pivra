//! Per-session shuffle. The ordinary collection is never reordered.

use super::eligible;
use crate::catalog::MediaCollection;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
};

const HISTORY_LIMIT: usize = 128;

#[derive(Default)]
pub struct Shuffle {
    seen: HashSet<PathBuf>,
    history: VecDeque<PathBuf>,
    cursor: usize,
}

impl Shuffle {
    pub fn target(
        &mut self,
        collection: &MediaCollection,
        forward: bool,
        failed: &HashSet<PathBuf>,
        mut pick: impl FnMut(usize) -> usize,
    ) -> Option<usize> {
        let eligible: Vec<_> = collection
            .items()
            .iter()
            .enumerate()
            .filter(|(_, item)| eligible(item, failed))
            .map(|(index, item)| (item.path(), index))
            .collect();
        let lookup: HashMap<_, _> = eligible.iter().copied().collect();
        self.seen.retain(|path| lookup.contains_key(path.as_path()));
        self.history
            .retain(|path| lookup.contains_key(path.as_path()));
        let current = collection
            .current()
            .map(|item| item.path())
            .filter(|path| lookup.contains_key(path));
        if let Some(path) = current {
            self.seen.insert(path.to_owned());
            if self
                .history
                .get(self.cursor)
                .is_none_or(|entry| entry != path)
            {
                if let Some(index) = self.history.iter().rposition(|entry| entry == path) {
                    self.cursor = index;
                } else {
                    self.record(path);
                }
            }
        } else {
            self.cursor = self.history.len().saturating_sub(1);
        }
        let history_target = if forward && current.is_some() {
            self.cursor
                .checked_add(1)
                .filter(|index| *index < self.history.len())
        } else if !forward && current.is_some() {
            self.cursor.checked_sub(1)
        } else {
            None
        };
        if let Some(index) = history_target {
            self.cursor = index;
            return lookup.get(self.history[index].as_path()).copied();
        }
        if eligible.is_empty() {
            return None;
        }
        let mut unused: Vec<_> = eligible
            .iter()
            .copied()
            .filter(|(path, _)| !self.seen.contains(*path))
            .collect();
        if unused.is_empty() {
            self.seen.clear();
            if eligible.len() > 1
                && let Some(path) = current
            {
                self.seen.insert(path.to_owned());
            }
            unused.extend(
                eligible
                    .into_iter()
                    .filter(|(path, _)| !self.seen.contains(*path)),
            );
        }
        let (path, index) = unused[pick(unused.len())];
        self.seen.insert(path.to_owned());
        self.record(path);
        Some(index)
    }

    fn record(&mut self, path: &Path) {
        if self.history.back().is_none_or(|entry| entry != path) {
            if self.history.len() == HISTORY_LIMIT {
                self.history.pop_front();
            }
            self.history.push_back(path.to_owned());
        }
        self.cursor = self.history.len() - 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::{MediaItem, MediaKind};

    fn photo(name: &str) -> MediaItem {
        MediaItem::new(PathBuf::from(name), MediaKind::Image)
    }

    #[test]
    fn visits_each_candidate_then_loops_without_immediate_repeat() {
        let mut catalog =
            MediaCollection::new(["1.png", "2.png", "3.png", "4.png"].map(photo).to_vec());
        catalog.select(0);
        let mut shuffle = Shuffle::default();
        let failed = HashSet::new();
        let mut result = vec![0];
        for _ in 0..4 {
            let next = shuffle.target(&catalog, true, &failed, |_| 0).unwrap();
            catalog.select(next);
            result.push(next);
        }
        assert_eq!(&result[0..4], &[0, 1, 2, 3]);
        assert_ne!(result[3], result[4]);
        assert_eq!(catalog.items()[0].path(), Path::new("1.png"));
    }

    #[test]
    fn manual_back_and_catalog_reconciliation_use_live_items() {
        let mut catalog = MediaCollection::new(["1.png", "2.png", "3.png"].map(photo).to_vec());
        catalog.select(0);
        let mut shuffle = Shuffle::default();
        let failed = HashSet::new();
        for next in [1, 2] {
            assert_eq!(shuffle.target(&catalog, true, &failed, |_| 0), Some(next));
            catalog.select(next);
        }
        assert_eq!(shuffle.target(&catalog, false, &failed, |_| 0), Some(1));
        catalog.select(1);
        assert_eq!(shuffle.target(&catalog, true, &failed, |_| 0), Some(2));
        let mut reconciled = MediaCollection::new(vec![photo("2.png"), photo("4.png")]);
        reconciled.select(0);
        assert_eq!(shuffle.target(&reconciled, true, &failed, |_| 0), Some(1));
        let only = MediaCollection::new(vec![photo("4.png")]);
        assert_eq!(shuffle.target(&only, true, &failed, |_| 0), Some(0));
        assert!(
            shuffle
                .target(&only, true, &HashSet::from([PathBuf::from("4.png")]), |_| 0)
                .is_none()
        );
    }
}
