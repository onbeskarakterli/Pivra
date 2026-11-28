//! Encodes edits from the existing decoded texture on a bounded worker.

use super::Edit;
use crate::rename::move_no_replace;
use gtk::{gdk, gdk_pixbuf, gio, glib, prelude::*};
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io,
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

pub const MAX_EDGE: i32 = 32_768;
const MAX_PIXELS: i64 = 24_000_000;
static EXPORT_ACTIVE: AtomicBool = AtomicBool::new(false);

pub struct Permit;

impl Permit {
    pub fn acquire() -> Option<Self> {
        EXPORT_ACTIVE
            .compare_exchange(false, true, Ordering::Relaxed, Ordering::Relaxed)
            .ok()
            .map(|_| Self)
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        EXPORT_ACTIVE.store(false, Ordering::Relaxed);
    }
}

#[derive(Clone, Copy)]
pub struct Size(pub i32, pub i32);

impl Size {
    pub fn valid(self) -> bool {
        (1..=MAX_EDGE).contains(&self.0)
            && (1..=MAX_EDGE).contains(&self.1)
            && i64::from(self.0) * i64::from(self.1) <= MAX_PIXELS
    }

    pub fn scale(self, percent: f64) -> Self {
        let factor = percent / 100.;
        Self(scaled(self.0, factor), scaled(self.1, factor))
    }

    pub fn by_width(self, width: i32) -> Self {
        Self(width, scaled(self.1, f64::from(width) / f64::from(self.0)))
    }

    pub fn by_height(self, height: i32) -> Self {
        Self(
            scaled(self.0, f64::from(height) / f64::from(self.1)),
            height,
        )
    }
}

fn scaled(value: i32, factor: f64) -> i32 {
    (f64::from(value) * factor)
        .round()
        .clamp(1., f64::from(i32::MAX)) as i32
}

fn cancelled(cancel: &gio::Cancellable) -> io::Result<()> {
    cancel.set_error_if_cancelled().map_err(io::Error::other)
}

pub fn pixels(
    texture: &gdk::Texture,
    edit: Edit,
    size: Size,
    cancel: &gio::Cancellable,
) -> io::Result<gdk_pixbuf::Pixbuf> {
    cancelled(cancel)?;
    let source = (texture.width(), texture.height());
    if !Size(source.0, source.1).valid() || !size.valid() {
        return Err(io::Error::other(
            "Image editing is limited to 24 MP and 32768 pixels per edge",
        ));
    }
    let mut download = gdk::TextureDownloader::new(texture);
    download.set_format(gdk::MemoryFormat::R8g8b8a8);
    download.set_color_state(&gdk::ColorState::srgb());
    let (bytes, stride) = download.download_bytes();
    let row = source.0 as usize * 4;
    if stride < row
        || stride > i32::MAX as usize
        || (source.1 as usize - 1)
            .checked_mul(stride)
            .and_then(|n| n.checked_add(row))
            .is_none_or(|needed| needed > bytes.len())
        || bytes.len() > (MAX_PIXELS as usize * 4 + MAX_EDGE as usize * 64)
    {
        return Err(io::Error::other("Invalid decoded pixel buffer"));
    }
    cancelled(cancel)?;
    let mut image = gdk_pixbuf::Pixbuf::from_bytes(
        &bytes,
        gdk_pixbuf::Colorspace::Rgb,
        true,
        8,
        source.0,
        source.1,
        stride as i32,
    );
    drop(bytes);
    let rotation = match edit.turns {
        1 => Some(gdk_pixbuf::PixbufRotation::Clockwise),
        2 => Some(gdk_pixbuf::PixbufRotation::Upsidedown),
        3 => Some(gdk_pixbuf::PixbufRotation::Counterclockwise),
        _ => None,
    };
    if let Some(rotation) = rotation {
        image = image
            .rotate_simple(rotation)
            .ok_or_else(|| io::Error::other("Could not rotate the image"))?;
    }
    if edit.mirror {
        cancelled(cancel)?;
        image = image
            .flip(true)
            .ok_or_else(|| io::Error::other("Could not mirror the image"))?;
    }
    if let Some(crop) = edit.crop {
        if crop.x < 0
            || crop.y < 0
            || crop.width <= 0
            || crop.height <= 0
            || crop
                .x
                .checked_add(crop.width)
                .is_none_or(|end| end > image.width())
            || crop
                .y
                .checked_add(crop.height)
                .is_none_or(|end| end > image.height())
        {
            return Err(io::Error::other("Invalid source crop"));
        }
        image = image.new_subpixbuf(crop.x, crop.y, crop.width, crop.height);
    }
    if (image.width(), image.height()) != (size.0, size.1) {
        cancelled(cancel)?;
        image = image
            .scale_simple(size.0, size.1, gdk_pixbuf::InterpType::Hyper)
            .ok_or_else(|| io::Error::other("Could not resample the image"))?;
    }
    cancelled(cancel)?;
    Ok(image)
}

pub fn write_png(
    image: &gdk_pixbuf::Pixbuf,
    target: &Path,
    cancel: &gio::Cancellable,
) -> io::Result<()> {
    cancelled(cancel)?;
    let parent = target
        .parent()
        .ok_or_else(|| io::Error::other("Missing destination folder"))?;
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::other("Missing output filename"))?;
    let directory = File::open(parent)?;
    let held = directory.metadata()?;
    let fd = PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd()));
    let temporary = Temporary(
        glib::mkdtemp(fd.join(".pivra-image-export-XXXXXX"))
            .ok_or_else(io::Error::last_os_error)?,
    );
    let staged = File::open(&temporary.0)?;
    let output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(temporary.0.join("image"))?;
    let stream = gio::UnixOutputStream::take_fd(output.into());
    image
        .save_to_streamv(&stream, "png", &[], Some(cancel))
        .map_err(io::Error::other)?;
    stream.close(Some(cancel)).map_err(io::Error::other)?;
    cancelled(cancel)?;
    let current = fs::metadata(parent)?;
    if (held.dev(), held.ino()) != (current.dev(), current.ino()) {
        return Err(io::Error::other("The destination folder changed"));
    }
    move_no_replace(&staged, OsStr::new("image"), &directory, name).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Choose a new filename. Existing files are kept",
            )
        } else {
            error
        }
    })
}

struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join("image"));
        let _ = fs::remove_dir(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaling_and_ratio_bounds() {
        let landscape = Size(800, 400);
        assert_eq!(landscape.by_width(200).1, 100);
        assert_eq!(landscape.by_height(800).0, 1600);
        let portrait = Size(170, 230).scale(50.);
        assert_eq!((portrait.0, portrait.1), (85, 115));
        assert!(!Size(32_768, 32_768).valid());
        assert!(!Size(0, 100).valid());
        assert!(!Size(1024, i32::MAX).valid());
    }

    #[test]
    fn png_output_is_atomic_and_preserves_existing_files_on_failure() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("büyüt.png");
        let image = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 7, 13).unwrap();
        image.fill(0x00ffff80);
        let cancel = gio::Cancellable::new();
        write_png(&image, &path, &cancel).unwrap();
        let loaded = gdk_pixbuf::Pixbuf::from_file(&path).unwrap();
        assert_eq!(
            (loaded.width(), loaded.height(), loaded.has_alpha()),
            (7, 13, true)
        );
        let original = fs::read(&path).unwrap();
        image.fill(0x000000ff);
        assert_eq!(
            write_png(&image, &path, &cancel).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        cancel.cancel();
        assert!(write_png(&image, &folder.path().join("cancelled.png"), &cancel).is_err());
        assert_eq!(fs::read(path).unwrap(), original);
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }
}
