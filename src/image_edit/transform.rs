//! Orientation applied after the decoder has normalized EXIF orientation.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Edit {
    pub turns: u8,
    pub mirror: bool,
}

#[derive(Clone, Copy)]
pub enum Operation {
    Clockwise,
    Counterclockwise,
    Horizontal,
    Vertical,
    Reset,
}

impl Operation {
    pub fn map_center(self, (x, y): (f64, f64)) -> (f64, f64) {
        match self {
            Self::Clockwise => (1. - y, x),
            Self::Counterclockwise => (y, 1. - x),
            Self::Horizontal => (1. - x, y),
            Self::Vertical => (x, 1. - y),
            Self::Reset => (0.5, 0.5),
        }
    }
}

impl Edit {
    pub fn apply(self, op: Operation) -> Self {
        match op {
            Operation::Clockwise | Operation::Counterclockwise => {
                let clockwise = matches!(op, Operation::Clockwise) != self.mirror;
                Self {
                    turns: (self.turns + if clockwise { 1 } else { 3 }) % 4,
                    ..self
                }
            }
            Operation::Horizontal => Self {
                mirror: !self.mirror,
                ..self
            },
            Operation::Vertical => Self {
                turns: (self.turns + 2) % 4,
                mirror: !self.mirror,
            },
            Operation::Reset => Self::default(),
        }
    }

    pub fn size(self, (width, height): (i32, i32)) -> (i32, i32) {
        if self.turns % 2 == 0 {
            (width, height)
        } else {
            (height, width)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_composes_in_display_axes_and_resets() {
        let original = Edit::default();
        let turned = original.apply(Operation::Clockwise);
        assert_eq!(turned.size((41, 65)), (65, 41));
        assert_eq!(turned.apply(Operation::Counterclockwise), original);
        assert_eq!(
            (0..4).fold(original, |edit, _| edit.apply(Operation::Clockwise)),
            original
        );
        let mirrored = original.apply(Operation::Horizontal);
        assert_eq!(mirrored.apply(Operation::Horizontal), original);
        let clockwise_after_mirror = mirrored.apply(Operation::Clockwise);
        assert_eq!(clockwise_after_mirror.turns, 3);
        assert!(clockwise_after_mirror.mirror);
        assert_eq!(turned.apply(Operation::Vertical).turns, 3);
        assert_eq!(clockwise_after_mirror.apply(Operation::Reset), original);
    }

    #[test]
    fn manual_rotation_preserves_pixel_scale_and_aspect() {
        use crate::viewing::{Transform, ViewMode};
        let original = (320., 160.);
        let rotated = (160., 320.);
        let viewport = (120., 100.);
        let mut transform = Transform::default();
        assert!(transform.zoom(original, viewport, ViewMode::Actual, (60., 50.), -1.));
        transform.reframe(original, rotated, viewport, |p| {
            Operation::Clockwise.map_center(p)
        });
        let g = transform
            .geometry(rotated, viewport, ViewMode::Actual)
            .unwrap();
        assert_eq!((g.width, g.height), (192., 384.));
        assert_eq!((g.x, g.y), (-36., -142.));
    }
}
