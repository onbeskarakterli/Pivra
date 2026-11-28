//! Crop geometry in decoder-normalized, edited pixel coordinates.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crop {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Crop {
    pub fn full((width, height): (i32, i32)) -> Self {
        Self {
            x: 0,
            y: 0,
            width,
            height,
        }
    }

    pub fn size(self) -> (i32, i32) {
        (self.width, self.height)
    }

    pub fn drag(
        self,
        size: (i32, i32),
        edge: (i8, i8),
        delta: (f64, f64),
        ratio: Option<f64>,
    ) -> Self {
        let (w, h) = (f64::from(size.0), f64::from(size.1));
        let (x, y, rw, rh) = (
            f64::from(self.x),
            f64::from(self.y),
            f64::from(self.width),
            f64::from(self.height),
        );
        let (right, bottom) = (x + rw, y + rh);
        if edge == (0, 0) {
            return Self {
                x: (x + delta.0).round().clamp(0., w - rw) as i32,
                y: (y + delta.1).round().clamp(0., h - rh) as i32,
                ..self
            };
        }
        let axis = |start: f64, end: f64, limit: f64, side: i8, change: f64| match side {
            -1 => ((start + change).clamp(0., end - 1.), end, end, end),
            1 => (
                start,
                (end + change).clamp(start + 1., limit),
                start,
                limit - start,
            ),
            _ => {
                let center = (start + end) / 2.;
                (start, end, center, 2. * center.min(limit - center))
            }
        };
        let (left, right, anchor_x, limit_w) = axis(x, right, w, edge.0, delta.0);
        let (top, bottom, anchor_y, limit_h) = axis(y, bottom, h, edge.1, delta.1);
        let (left, top, width, height) = if let Some(ratio) = ratio {
            let width = match edge {
                (0, _) => (bottom - top) * ratio,
                (_, 0) => right - left,
                _ => (right - left).min((bottom - top) * ratio),
            }
            .min(limit_w)
            .min(limit_h * ratio);
            let height = width / ratio;
            let start = |anchor, size, side| match side {
                -1 => anchor - size,
                1 => anchor,
                _ => anchor - size / 2.,
            };
            (
                start(anchor_x, width, edge.0),
                start(anchor_y, height, edge.1),
                width,
                height,
            )
        } else {
            (left, top, right - left, bottom - top)
        };
        Self::rounded(size, (left, top, width, height))
    }

    pub fn fit_ratio(self, ratio: f64) -> Self {
        let width = f64::from(self.width).min(f64::from(self.height) * ratio);
        let height = width / ratio;
        let fitted = Self::rounded(
            self.size(),
            (
                (f64::from(self.width) - width) / 2.,
                (f64::from(self.height) - height) / 2.,
                width,
                height,
            ),
        );
        Self {
            x: self.x + fitted.x,
            y: self.y + fitted.y,
            ..fitted
        }
    }

    pub fn rounded(image: (i32, i32), (x, y, w, h): (f64, f64, f64, f64)) -> Self {
        let left = (x.round() as i32).clamp(0, image.0 - 1);
        let top = (y.round() as i32).clamp(0, image.1 - 1);
        let right = ((x + w).round() as i32).clamp(left + 1, image.0);
        let bottom = ((y + h).round() as i32).clamp(top + 1, image.1);
        Self {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_and_lock_ratio_in_source_pixels() {
        let r = Crop::full((400, 200)).fit_ratio(1.);
        assert_eq!(
            r,
            Crop {
                x: 100,
                y: 0,
                width: 200,
                height: 200
            }
        );
        let square = r.drag((400, 200), (1, 1), (-80., -40.), Some(1.));
        assert_eq!(square.size(), (120, 120));
        assert_eq!((square.x, square.y), (100, 0));
        let moved = square.drag((400, 200), (0, 0), (900., 900.), None);
        assert_eq!((moved.x, moved.y), (280, 80));
        assert_eq!(
            moved.drag((400, 200), (-1, -1), (900., 900.), None).size(),
            (1, 1)
        );
    }
}
