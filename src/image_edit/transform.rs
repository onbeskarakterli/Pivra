//! Orientation applied after the decoder has normalized EXIF orientation.

#[path = "crop.rs"]
mod crop;
pub use crop::Crop;
#[path = "export.rs"]
pub mod export;
#[path = "history.rs"]
pub mod history;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Edit {
    pub turns: u8,
    pub mirror: bool,
    pub crop: Option<Crop>,
    pub resize: Option<(i32, i32)>,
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
    pub fn apply(self, op: Operation, source: (i32, i32)) -> Self {
        let (w, h) = self.oriented_size(source);
        let crop = self.crop.map(|r| match op {
            Operation::Clockwise => Crop {
                x: h - r.y - r.height,
                y: r.x,
                width: r.height,
                height: r.width,
            },
            Operation::Counterclockwise => Crop {
                x: r.y,
                y: w - r.x - r.width,
                width: r.height,
                height: r.width,
            },
            Operation::Horizontal => Crop {
                x: w - r.x - r.width,
                ..r
            },
            Operation::Vertical => Crop {
                y: h - r.y - r.height,
                ..r
            },
            Operation::Reset => r,
        });
        match op {
            Operation::Clockwise | Operation::Counterclockwise => {
                let clockwise = matches!(op, Operation::Clockwise) != self.mirror;
                Self {
                    turns: (self.turns + if clockwise { 1 } else { 3 }) % 4,
                    crop,
                    resize: self.resize.map(|(w, h)| (h, w)),
                    ..self
                }
            }
            Operation::Horizontal => Self {
                mirror: !self.mirror,
                crop,
                ..self
            },
            Operation::Vertical => Self {
                turns: (self.turns + 2) % 4,
                mirror: !self.mirror,
                crop,
                ..self
            },
            Operation::Reset => Self::default(),
        }
    }

    pub fn size(self, source: (i32, i32)) -> (i32, i32) {
        self.resize.unwrap_or_else(|| self.pixel_size(source))
    }

    fn pixel_size(self, source: (i32, i32)) -> (i32, i32) {
        self.crop
            .map_or_else(|| self.oriented_size(source), Crop::size)
    }

    pub fn resized(mut self, size: export::Size, source: (i32, i32)) -> Self {
        if size.valid() {
            let dimensions = (size.0, size.1);
            self.resize = (dimensions != self.pixel_size(source)).then_some(dimensions);
        }
        self
    }

    pub fn cropped(mut self, bounds: Crop, source: (i32, i32)) -> Self {
        let displayed = self.size(source);
        if bounds == Crop::full(displayed)
            || bounds.x < 0
            || bounds.y < 0
            || bounds.width <= 0
            || bounds.height <= 0
            || bounds.x.saturating_add(bounds.width) > displayed.0
            || bounds.y.saturating_add(bounds.height) > displayed.1
        {
            return self;
        }
        let original = self
            .crop
            .unwrap_or_else(|| Crop::full(self.oriented_size(source)));
        // Map the visible edit back to complete source pixels. Export still
        // samples the original texture only once, at the edited output size.
        let axis = |start: i32, length: i32, pixels: i32, shown: i32| {
            let shown = i64::from(shown);
            let pixels = i64::from(pixels);
            let lo = i64::from(start) * pixels / shown;
            let hi = (i64::from(start + length) * pixels + shown - 1) / shown;
            (lo as i32, (hi - lo) as i32)
        };
        let (x, width) = axis(bounds.x, bounds.width, original.width, displayed.0);
        let (y, height) = axis(bounds.y, bounds.height, original.height, displayed.1);
        let crop = Crop {
            x: original.x + x,
            y: original.y + y,
            width,
            height,
        };
        self.crop = (crop != Crop::full(self.oriented_size(source))).then_some(crop);
        if self.resize.is_some() {
            self = self.resized(export::Size(bounds.width, bounds.height), source);
        }
        self
    }

    pub fn oriented_size(self, (width, height): (i32, i32)) -> (i32, i32) {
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
        let turned = original.apply(Operation::Clockwise, (41, 65));
        assert_eq!(turned.size((41, 65)), (65, 41));
        assert_eq!(
            turned.apply(Operation::Counterclockwise, (41, 65)),
            original
        );
        assert_eq!(
            (0..4).fold(original, |edit, _| edit
                .apply(Operation::Clockwise, (41, 65))),
            original
        );
        let mirrored = original.apply(Operation::Horizontal, (41, 65));
        assert_eq!(mirrored.apply(Operation::Horizontal, (41, 65)), original);
        let clockwise_after_mirror = mirrored.apply(Operation::Clockwise, (41, 65));
        assert_eq!(clockwise_after_mirror.turns, 3);
        assert!(clockwise_after_mirror.mirror);
        assert_eq!(turned.apply(Operation::Vertical, (41, 65)).turns, 3);
        assert_eq!(
            clockwise_after_mirror.apply(Operation::Reset, (41, 65)),
            original
        );
    }

    #[test]
    fn resize_composes_with_a_crop_in_display_coordinates_and_rotation() {
        let image = (64, 32);
        let half = Edit::default().resized(export::Size(32, 16), image);
        let crop = half.cropped(
            Crop {
                x: 4,
                y: 1,
                width: 10,
                height: 5,
            },
            image,
        );
        assert_eq!(
            crop.crop,
            Some(Crop {
                x: 8,
                y: 2,
                width: 20,
                height: 10
            })
        );
        assert_eq!(crop.size(image), (10, 5));
        assert_eq!(crop.apply(Operation::Clockwise, image).size(image), (5, 10));
        assert_eq!(crop.cropped(Crop::full((10, 5)), image), crop);
        assert_eq!(half.resized(export::Size(64, 32), image), Edit::default());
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
