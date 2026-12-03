//! Bounded history for one still-image editing session.
use super::Edit;
use std::collections::VecDeque;

const LIMIT: usize = 32;

#[derive(Default)]
pub struct History {
    baseline: Edit,
    previous: VecDeque<Edit>,
}

impl History {
    pub fn baseline(&self) -> Edit {
        self.baseline
    }

    pub fn establish(&mut self, baseline: Edit) {
        self.baseline = baseline;
        self.previous.clear();
    }

    pub fn record(&mut self, before: Edit, after: Edit) {
        if before == after {
            return;
        }
        if self.previous.len() == LIMIT {
            self.previous.pop_front();
        }
        self.previous.push_back(before);
    }

    pub fn can_undo(&self) -> bool {
        !self.previous.is_empty()
    }

    pub fn undo(&mut self) -> Option<Edit> {
        self.previous.pop_back()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image_edit::{Crop, Operation, export::Size};

    #[test]
    fn undo_restores_committed_states_and_retains_saved_baseline() {
        let source = (64, 32);
        let mut history = History::default();
        let original = Edit::default();
        let turned = original.apply(Operation::Clockwise, source);
        let cropped = turned.cropped(
            Crop {
                x: 8,
                y: 4,
                width: 20,
                height: 40,
            },
            source,
        );
        let resized = cropped.resized(Size(10, 20), source);
        history.record(original, turned);
        history.record(turned, cropped);
        history.record(cropped, cropped);
        history.record(cropped, resized);
        assert_eq!(resized.size(source), (10, 20));
        for expected in [cropped, turned, original] {
            assert_eq!(history.undo(), Some(expected));
        }
        assert!(!history.can_undo());
        history.establish(turned);
        assert_eq!(history.baseline(), turned);
        assert_eq!(history.undo(), None);
    }

    #[test]
    fn bounded_undo_keeps_baseline_when_older_edits_are_evicted() {
        let baseline = Edit::default();
        let mut history = History::default();
        for n in 0..=LIMIT {
            history.record(
                baseline.resized(Size(30 + n as i32, 20), (64, 32)),
                baseline.resized(Size(31 + n as i32, 20), (64, 32)),
            );
        }
        let remaining: Vec<_> = std::iter::from_fn(|| history.undo()).collect();
        assert_eq!(remaining.len(), LIMIT);
        assert_ne!(*remaining.last().unwrap(), history.baseline());
        assert_eq!(history.baseline(), baseline);
    }
}
