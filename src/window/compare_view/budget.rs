//! Comparison retains two textures, with at most one secure decode in flight.
use gtk::{gdk, prelude::*};

pub(super) const LIMIT: usize = 384 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Budget {
    used: usize,
}

impl Budget {
    pub(super) fn admit(
        &mut self,
        texture: &gdk::Texture,
        decoded_bytes: Option<usize>,
    ) -> Result<(), String> {
        let (width, height) = (texture.width(), texture.height());
        let format = texture.format();
        let host_pixel = storage_bytes(format);
        let layout = Layout {
            width: width as usize,
            height: height as usize,
            host_pixel,
            decoded_bytes,
        };
        self.charge(layout).map_err(|cost| format!(
            "{width} × {height}, {format:?}, decoded storage {} and estimated upload · {} MiB requested, {} MiB free in the comparison",
            decoded_bytes.map_or_else(|| "estimated".into(), |bytes| format!("{bytes} B")),
            cost.div_ceil(1024 * 1024),
            (LIMIT - self.used) / (1024 * 1024),
        ))
    }

    fn charge(&mut self, layout: Layout) -> Result<(), usize> {
        let cost = layout.cost().ok_or(usize::MAX)?;
        if cost > LIMIT - self.used {
            return Err(cost);
        }
        self.used += cost;
        Ok(())
    }
}

struct Layout {
    width: usize,
    height: usize,
    host_pixel: usize,
    decoded_bytes: Option<usize>,
}

impl Layout {
    fn cost(&self) -> Option<usize> {
        if self.width == 0 || self.height == 0 {
            return None;
        }
        let packed = self
            .width
            .checked_mul(self.host_pixel)?
            .checked_mul(self.height)?;
        let host = match self.decoded_bytes {
            Some(bytes) => packed.max(bytes),
            // Existing GDK textures expose their format, but not a row stride
            // on the supported GTK floor. Charge 64-byte aligned rows.
            None => self
                .width
                .checked_mul(self.host_pixel)?
                .checked_add(63)?
                .checked_div(64)?
                .checked_mul(64)?
                .checked_mul(self.height)?,
        };
        // Account for RGB/grayscale expansion. This is a retention estimate
        // for one upload, not a measurement of compositor or driver VRAM.
        let upload = self
            .width
            .checked_mul(self.height)?
            .checked_mul(if self.host_pixel > 4 {
                self.host_pixel.next_power_of_two()
            } else {
                4
            })?;
        host.checked_add(upload)
    }
}

fn storage_bytes(format: gdk::MemoryFormat) -> usize {
    use gdk::MemoryFormat::*;
    match format {
        G8 | A8 => 1,
        G16 | A16 | A16Float | G8a8 | G8a8Premultiplied => 2,
        R8g8b8 | B8g8r8 => 3,
        R8g8b8a8
        | R8g8b8a8Premultiplied
        | B8g8r8a8
        | B8g8r8a8Premultiplied
        | A8r8g8b8
        | A8r8g8b8Premultiplied
        | A8b8g8r8
        | R8g8b8x8
        | B8g8r8x8
        | X8r8g8b8
        | X8b8g8r8
        | G16a16
        | G16a16Premultiplied
        | A32Float => 4,
        R16g16b16 | R16g16b16Float => 6,
        R16g16b16a16
        | R16g16b16a16Premultiplied
        | R16g16b16a16Float
        | R16g16b16a16FloatPremultiplied => 8,
        R32g32b32Float => 12,
        _ => 16,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_and_asymmetric_photos_fit_but_precision_and_stride_are_charged() {
        let rgb = |width, height| Layout {
            width,
            height,
            host_pixel: 3,
            decoded_bytes: None,
        };
        let mut budget = Budget::default();
        for (width, height) in [(1920, 1080), (1921, 1089), (4000, 3000), (4000, 3000)] {
            budget.charge(rgb(width, height)).unwrap();
        }
        let mut budget = Budget::default();
        budget.charge(rgb(8000, 6000)).unwrap();
        budget.charge(rgb(2000, 1400)).unwrap();
        assert!(budget.charge(rgb(4000, 3000)).is_err());

        let padded = Layout {
            width: 7,
            height: 13,
            host_pixel: 3,
            decoded_bytes: Some(64 * 13),
        };
        assert_eq!(padded.cost(), Some(64 * 13 + 7 * 13 * 4));
        let high_precision = Layout {
            width: 6000,
            height: 4000,
            host_pixel: 8,
            decoded_bytes: None,
        };
        assert!(Budget::default().charge(high_precision).is_ok());
        let maxed = Layout {
            width: usize::MAX,
            height: 2,
            host_pixel: 16,
            decoded_bytes: None,
        };
        assert!(maxed.cost().is_none());
    }
}
