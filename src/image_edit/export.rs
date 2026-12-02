//! Encodes edits from the existing decoded texture on a bounded worker.

use super::Edit;
use crate::image_cache::FileKey;
#[path = "export/replacement.rs"]
mod replacement;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg(u8),
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg(_) => "jpg",
        }
    }

    pub fn accepts(self, path: &Path) -> bool {
        path.extension().is_some_and(|extension| {
            extension.eq_ignore_ascii_case(self.extension())
                || matches!(self, Self::Jpeg(_)) && extension.eq_ignore_ascii_case("jpeg")
        })
    }
}

pub fn write(
    image: &gdk_pixbuf::Pixbuf,
    target: &Path,
    format: Format,
    cancel: &gio::Cancellable,
) -> io::Result<()> {
    write_with_policy(image, target, format, false, cancel)
}

pub fn write_original(
    image: &gdk_pixbuf::Pixbuf,
    expected: &FileKey,
    format: Format,
    cancel: &gio::Cancellable,
) -> io::Result<()> {
    write_output(image, &expected.path, format, false, Some(expected), cancel)
}

pub fn write_with_policy(
    image: &gdk_pixbuf::Pixbuf,
    target: &Path,
    format: Format,
    keep_both: bool,
    cancel: &gio::Cancellable,
) -> io::Result<()> {
    write_output(image, target, format, keep_both, None, cancel)
}

fn write_output(
    image: &gdk_pixbuf::Pixbuf,
    target: &Path,
    format: Format,
    keep_both: bool,
    original: Option<&FileKey>,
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
    let mut temporary = Temporary {
        path: glib::mkdtemp(fd.join(".pivra-image-export-XXXXXX"))
            .ok_or_else(io::Error::last_os_error)?,
        keep_original: false,
    };
    let staged = File::open(&temporary.path)?;
    let output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(temporary.path.join("image"))?;
    let stream = gio::UnixOutputStream::take_fd(output.try_clone()?.into());
    encode(image, format, &stream, cancel)?;
    stream.close(Some(cancel)).map_err(io::Error::other)?;
    cancelled(cancel)?;
    let current = fs::metadata(parent)?;
    if (held.dev(), held.ino()) != (current.dev(), current.ino()) {
        return Err(io::Error::other("The destination folder changed"));
    }
    if let Some(expected) = original {
        return replacement::publish(
            &directory,
            &fd,
            &staged,
            &mut temporary,
            name,
            target,
            expected,
            format,
            &output,
            cancel,
        );
    }
    let mut candidate = name.to_owned();
    for suffix in 2..=1025 {
        cancelled(cancel)?;
        match move_no_replace(&staged, OsStr::new("image"), &directory, &candidate) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && keep_both => {
                let mut next = target.file_stem().unwrap_or_default().to_owned();
                next.push(format!(" ({suffix}).{}", format.extension()));
                candidate = next;
            }
            result => return result,
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "No available output filename",
    ))
}

fn encode(
    image: &gdk_pixbuf::Pixbuf,
    format: Format,
    stream: &gio::UnixOutputStream,
    cancel: &gio::Cancellable,
) -> io::Result<()> {
    let flattened = if matches!(format, Format::Jpeg(_)) && image.has_alpha() {
        let (width, height) = (image.width(), image.height());
        let background =
            gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, false, 8, width, height)
                .ok_or_else(|| io::Error::other("Could not allocate the JPEG background"))?;
        background.fill(0xffff_ffff);
        image.composite(
            &background,
            0,
            0,
            width,
            height,
            0.,
            0.,
            1.,
            1.,
            gdk_pixbuf::InterpType::Nearest,
            255,
        );
        Some(background)
    } else {
        None
    };
    let image = flattened.as_ref().unwrap_or(image);
    let result = match format {
        Format::Png => image.save_to_streamv(stream, "png", &[], Some(cancel)),
        Format::Jpeg(quality) => image.save_to_streamv(
            stream,
            "jpeg",
            &[("quality", &quality.clamp(1, 100).to_string())],
            Some(cancel),
        ),
    };
    result.map_err(io::Error::other)
}

struct Temporary {
    path: PathBuf,
    keep_original: bool,
}

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.path.join("image"));
        if !self.keep_original {
            let _ = fs::remove_file(self.path.join("original"));
            let _ = fs::remove_dir(&self.path);
        }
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
        write(&image, &path, Format::Png, &cancel).unwrap();
        let loaded = gdk_pixbuf::Pixbuf::from_file(&path).unwrap();
        assert_eq!(
            (loaded.width(), loaded.height(), loaded.has_alpha()),
            (7, 13, true)
        );
        let original = fs::read(&path).unwrap();
        image.fill(0x000000ff);
        assert_eq!(
            write(&image, &path, Format::Png, &cancel)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        cancel.cancel();
        assert!(
            write(
                &image,
                &folder.path().join("cancelled.png"),
                Format::Png,
                &cancel
            )
            .is_err()
        );
        assert_eq!(fs::read(path).unwrap(), original);
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn original_save_requires_unchanged_source_and_never_touches_cancelled_output() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("photo.png");
        let image = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 7, 13).unwrap();
        image.fill(0x00ffff80);
        let token = gio::Cancellable::new();
        write(&image, &path, Format::Png, &token).unwrap();
        let original = fs::read(&path).unwrap();
        let key = FileKey::read(&path).unwrap();
        let edited = image
            .rotate_simple(gdk_pixbuf::PixbufRotation::Clockwise)
            .unwrap();

        let cancelled = gio::Cancellable::new();
        cancelled.cancel();
        assert!(write_original(&edited, &key, Format::Png, &cancelled).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        write_original(&edited, &key, Format::Png, &token).unwrap();
        let result = gdk_pixbuf::Pixbuf::from_file(&path).unwrap();
        assert_eq!((result.width(), result.height()), (13, 7));

        let key = FileKey::read(&path).unwrap();
        let external = b"replacement written by another program";
        fs::write(&path, external).unwrap();
        assert!(write_original(&edited, &key, Format::Png, &token).is_err());
        assert_eq!(fs::read(&path).unwrap(), external);
        let key = FileKey::read(&path).unwrap();
        assert!(write_original(&edited, &key, Format::Png, &token).is_err());
        assert_eq!(fs::read(&path).unwrap(), external);
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn keep_both_publishes_a_new_unicode_name_without_touching_a_conflict() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("çekim-converted.png");
        fs::write(&path, b"existing").unwrap();
        let image = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 4, 7).unwrap();
        image.fill(0x00ffff80);
        write_with_policy(&image, &path, Format::Png, true, &gio::Cancellable::new()).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"existing");
        let output =
            gdk_pixbuf::Pixbuf::from_file(folder.path().join("çekim-converted (2).png")).unwrap();
        assert_eq!((output.width(), output.height()), (4, 7));
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
    }
    #[test]
    fn jpeg_flattens_transparency_on_white_and_has_correct_dimensions() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("photo.jpg");
        let image = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 23, 31).unwrap();
        image.fill(0x00000000);
        write(&image, &path, Format::Jpeg(90), &gio::Cancellable::new()).unwrap();
        assert!(fs::read(&path).unwrap().starts_with(&[0xff, 0xd8, 0xff]));
        let result = gdk_pixbuf::Pixbuf::from_file(path).unwrap();
        assert_eq!(
            (result.width(), result.height(), result.has_alpha()),
            (23, 31, false)
        );
        assert!(
            result.read_pixel_bytes().as_ref()[..3]
                .iter()
                .all(|component| *component > 250)
        );
    }
}
