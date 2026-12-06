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
    pub fn inspect_original(expected: &FileKey) -> io::Result<Option<Self>> {
        use io::Read;
        // A replaced input or a non-regular object must not drive the encoder.
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(0x800) // Linux O_NONBLOCK
            .open(&expected.path)?;
        if !expected.matches_regular(&file.metadata()?, false) {
            return Err(io::Error::other("The original changed since it was opened"));
        }
        let mut header = [0; 8];
        match file.read_exact(&mut header) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(error) => return Err(error),
        }
        if !expected.matches_regular(&file.metadata()?, false) {
            return Err(io::Error::other(
                "The original changed while checking its format",
            ));
        }
        Ok([Self::Png, Self::Jpeg(90)]
            .into_iter()
            .find(|format| format.accepts(&expected.path) && format.matches_signature(&header)))
    }

    fn matches_signature(self, bytes: &[u8]) -> bool {
        match self {
            Self::Png => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            Self::Jpeg(_) => bytes.starts_with(&[0xff, 0xd8, 0xff]),
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg(_) => "JPEG",
        }
    }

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

/// A replaceable directory entry recorded before the user authorizes a batch.
pub struct ExistingDestination {
    key: FileKey,
    directory: (u64, u64),
}

impl ExistingDestination {
    pub fn inspect(target: &Path) -> io::Result<Option<Self>> {
        let metadata = match fs::symlink_metadata(target) {
            Ok(metadata) if metadata.is_file() => metadata,
            Ok(_) => return Ok(None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let parent = target
            .parent()
            .ok_or_else(|| io::Error::other("Missing destination folder"))?;
        let directory = fs::metadata(parent)?;
        Ok(Some(Self {
            key: FileKey::from_metadata(target, &metadata)?,
            directory: (directory.dev(), directory.ino()),
        }))
    }

    pub fn path(&self) -> &Path {
        &self.key.path
    }

    pub fn identity(&self) -> (u64, u64) {
        self.key.identity()
    }
}

enum Replacement<'a> {
    Original(&'a FileKey),
    Destination(&'a ExistingDestination),
}

pub fn write_replacing(
    image: &gdk_pixbuf::Pixbuf,
    expected: &ExistingDestination,
    format: Format,
    cancel: &gio::Cancellable,
) -> io::Result<()> {
    write_output(
        image,
        expected.path(),
        format,
        false,
        Some(Replacement::Destination(expected)),
        cancel,
    )
}

pub fn can_replace_original(key: &FileKey) -> bool {
    use std::os::unix::fs::MetadataExt;
    fs::symlink_metadata(&key.path)
        .is_ok_and(|metadata| key.matches_regular(&metadata, false) && metadata.nlink() == 1)
}

pub fn write_original(
    image: &gdk_pixbuf::Pixbuf,
    expected: &FileKey,
    format: Format,
    cancel: &gio::Cancellable,
) -> io::Result<()> {
    write_output(
        image,
        &expected.path,
        format,
        false,
        Some(Replacement::Original(expected)),
        cancel,
    )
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
    replace: Option<Replacement<'_>>,
    cancel: &gio::Cancellable,
) -> io::Result<()> {
    stage_and_publish(target, format, keep_both, replace, cancel, |stream| {
        encode(image, format, stream, cancel)
    })
}

fn stage_and_publish(
    target: &Path,
    format: Format,
    keep_both: bool,
    replace: Option<Replacement<'_>>,
    cancel: &gio::Cancellable,
    encode: impl FnOnce(&gio::UnixOutputStream) -> io::Result<()>,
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
    if let Some(Replacement::Destination(expected)) = &replace
        && expected.directory != (held.dev(), held.ino())
    {
        return Err(io::Error::other(
            "The destination folder changed after confirmation",
        ));
    }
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
    encode(&stream)?;
    stream.close(Some(cancel)).map_err(io::Error::other)?;
    cancelled(cancel)?;
    let current = fs::metadata(parent)?;
    if (held.dev(), held.ino()) != (current.dev(), current.ino()) {
        return Err(io::Error::other("The destination folder changed"));
    }
    if let Some(replace) = replace {
        return replacement::publish(
            &directory,
            &fd,
            &staged,
            &mut temporary,
            name,
            target,
            replace,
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
    fn source_budget_still_applies_to_small_outputs() {
        assert!(Size(6_000, 4_000).valid());
        assert!(!Size(6_001, 4_000).valid());
        assert!(!Size(32_769, 1).valid());
        assert!(!Size(0, 100).valid());

        // TextureDownloader reads the entire source even for a tiny crop.
        assert!(!Size(8_000, 6_000).valid());
        assert!(Size(400, 300).valid());
    }

    #[test]
    fn original_save_as_format_requires_verified_bytes_and_matching_extension() {
        let temp = tempfile::tempdir().unwrap();
        for (name, fixture, expected) in [
            ("photo.png", "wide.png", Some(Format::Png)),
            ("photo.jpeg", "no-exif.jpg", Some(Format::Jpeg(90))),
            ("mismatched.jpg", "wide.png", None),
            ("unsupported.bmp", "wide.png", None),
        ] {
            let path = temp.path().join(name);
            fs::copy(Path::new("tests/fixtures/images").join(fixture), &path).unwrap();
            let key = FileKey::read(&path).unwrap();
            assert_eq!(Format::inspect_original(&key).unwrap(), expected);
            fs::write(&path, b"changed").unwrap();
            assert!(Format::inspect_original(&key).is_err());
        }
    }

    #[test]
    fn failed_or_cancelled_encoding_never_displaces_an_approved_output() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("edited.png");
        fs::write(&target, b"existing output").unwrap();
        let approved = ExistingDestination::inspect(&target).unwrap().unwrap();
        for fail in [true, false] {
            let token = gio::Cancellable::new();
            let result = stage_and_publish(
                &target,
                Format::Png,
                false,
                Some(Replacement::Destination(&approved)),
                &token,
                |stream| {
                    let (written, error) = stream
                        .write_all(b"partial image", gio::Cancellable::NONE)
                        .map_err(io::Error::other)?;
                    assert_eq!(written, 13);
                    assert!(error.is_none());
                    if fail {
                        return Err(io::Error::other("controlled encoder failure"));
                    }
                    token.cancel();
                    Ok(())
                },
            );
            assert!(result.is_err());
            assert_eq!(fs::read(&target).unwrap(), b"existing output");
            assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn approved_output_replacement_checks_identity_directory_and_cancellation() {
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path().join("selected");
        fs::create_dir(&parent).unwrap();
        let target = parent.join("edited.png");
        let keeper = temp.path().join("keeper.png");
        fs::write(&keeper, b"original").unwrap();
        fs::write(&target, b"approved destination").unwrap();
        let plan = ExistingDestination::inspect(&target).unwrap().unwrap();
        let image = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 3, 2).unwrap();
        image.fill(0x9acae8ff);
        let token = gio::Cancellable::new();
        let cancelled = gio::Cancellable::new();
        cancelled.cancel();
        assert!(write_replacing(&image, &plan, Format::Png, &cancelled).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"approved destination");
        assert_eq!(fs::read_dir(&parent).unwrap().count(), 1);
        write_replacing(&image, &plan, Format::Png, &token).unwrap();
        assert_eq!(gdk_pixbuf::Pixbuf::from_file(&target).unwrap().width(), 3);
        assert!(write_replacing(&image, &plan, Format::Png, &token).is_err());
        assert_eq!(fs::read_dir(&parent).unwrap().count(), 1);

        let plan = ExistingDestination::inspect(&target).unwrap().unwrap();
        fs::rename(&parent, temp.path().join("retired")).unwrap();
        fs::create_dir(&parent).unwrap();
        fs::write(&target, b"late arrival").unwrap();
        assert!(write_replacing(&image, &plan, Format::Png, &token).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"late arrival");
        fs::remove_file(&target).unwrap();
        std::os::unix::fs::symlink(&keeper, &target).unwrap();
        assert!(ExistingDestination::inspect(&target).unwrap().is_none());
        assert_eq!(fs::read(&keeper).unwrap(), b"original");
    }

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
    fn original_save_refuses_hard_links_and_symlinks() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("photo.png");
        let alias = folder.path().join("alias.png");
        let link = folder.path().join("link.png");
        let image = gdk_pixbuf::Pixbuf::new(gdk_pixbuf::Colorspace::Rgb, true, 8, 2, 4).unwrap();
        let token = gio::Cancellable::new();
        write(&image, &source, Format::Png, &token).unwrap();
        let bytes = fs::read(&source).unwrap();
        fs::hard_link(&source, &alias).unwrap();
        std::os::unix::fs::symlink(&source, &link).unwrap();
        for path in [&source, &alias, &link] {
            let key = FileKey::read(path).unwrap();
            assert!(!can_replace_original(&key));
            assert!(write_original(&image, &key, Format::Png, &token).is_err());
            assert_eq!(fs::read(path).unwrap(), bytes);
        }
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 3);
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
