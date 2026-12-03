//! Shared pixel transformations and staged publication for still-image batches.
use gtk::{gdk, gio, glib, prelude::*};
use pivra::image_edit::{
    Edit, Operation as Transform,
    export::{self, ExistingDestination, Format, Size},
};
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy)]
pub(super) enum Resize {
    Percent(f64),
    Fit(Size),
    Exact(Size),
}

impl Resize {
    fn dimensions(self, source: Size) -> Size {
        match self {
            Self::Percent(percent) => source.scale(percent),
            Self::Fit(Size(width, height)) => {
                if i64::from(width) * i64::from(source.1) <= i64::from(height) * i64::from(source.0)
                {
                    source.by_width(width)
                } else {
                    source.by_height(height)
                }
            }
            Self::Exact(size) => size,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Convert(f64),
    Resize(Resize),
    Rotate(u8),
    Flip(Transform),
    Sanitize,
}

impl Operation {
    pub(super) fn suffix(self) -> &'static str {
        match self {
            Self::Convert(_) => "converted",
            Self::Resize(_) => "resized",
            Self::Rotate(_) => "rotated",
            Self::Flip(_) => "flipped",
            Self::Sanitize => "metadata-removed",
        }
    }

    pub(super) fn candidate(self, source: &Path) -> bool {
        if matches!(self, Self::Sanitize) {
            Format::Png.accepts(source) || Format::Jpeg(90).accepts(source)
        } else {
            super::super::super::compare_view::candidate(source)
        }
    }

    fn result(self, source: Size) -> (Edit, Size) {
        let edit = match self {
            Self::Rotate(turns) => Edit {
                turns,
                ..Edit::default()
            },
            Self::Flip(transform) => Edit::default().apply(transform, (source.0, source.1)),
            _ => Edit::default(),
        };
        let size = match self {
            Self::Convert(percent) => source.scale(percent),
            Self::Resize(mode) => mode.dimensions(source),
            _ => {
                let (width, height) = edit.size((source.0, source.1));
                Size(width, height)
            }
        };
        (edit, size)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Collision {
    Skip,
    KeepBoth,
    Overwrite,
}

#[derive(Clone, Copy)]
pub(super) struct Options {
    pub(super) operation: Operation,
    pub(super) format: Format,
    pub(super) collision: Collision,
}

impl Options {
    pub(super) fn output(self, source: &Path) -> PathBuf {
        let stem = source.file_stem().unwrap_or_default().to_string_lossy();
        let stem: String = stem.chars().take(48).collect();
        PathBuf::from(format!(
            "{stem}-{}.{}",
            self.operation.suffix(),
            self.format.extension()
        ))
    }

    fn publish(
        self,
        texture: &gdk::Texture,
        source: &Path,
        directory: &Path,
        replacement: Option<&ExistingDestination>,
        cancel: &gio::Cancellable,
    ) -> io::Result<Outcome> {
        let (edit, size) = self
            .operation
            .result(Size(texture.width(), texture.height()));
        // A fresh sRGB pixel buffer carries no source EXIF, XMP, IPTC, or ICC.
        // Glycin's normalized orientation is already present in the pixels.
        let image = export::pixels(texture, edit, size, cancel)?;
        let target = directory.join(self.output(source));
        let result = if let Some(approved) = replacement {
            if approved.path() != target {
                return Err(io::Error::other("The confirmed destination changed"));
            }
            export::write_replacing(&image, approved, self.format, cancel)
        } else {
            export::write_with_policy(
                &image,
                &target,
                self.format,
                self.collision == Collision::KeepBoth,
                cancel,
            )
        };
        match result {
            Ok(()) => Ok(Outcome::Written),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(Outcome::Existing),
            Err(error) => Err(error),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Written,
    Unsupported,
    Existing,
}

pub(super) fn process(
    source: &Path,
    directory: &Path,
    options: Options,
    replacement: Option<&ExistingDestination>,
    cancel: &gio::Cancellable,
) -> io::Result<Outcome> {
    if !options.operation.candidate(source) {
        return Ok(Outcome::Unsupported);
    }
    cancel.set_error_if_cancelled().map_err(io::Error::other)?;
    if !std::fs::metadata(source)?.is_file() {
        return Err(io::Error::other("Source is not a regular file"));
    }
    if crate::image_view::animated_source(source) {
        return Ok(Outcome::Unsupported);
    }
    let context = glib::MainContext::new();
    let frame = context
        .with_thread_default(|| context.block_on(crate::image_loader::load(source, cancel)))
        .map_err(io::Error::other)?
        .map_err(io::Error::other)?;
    if frame.delay().is_some() {
        return Ok(Outcome::Unsupported);
    }
    if let Some(replacement) = replacement
        && pivra::image_cache::FileKey::read(source)?.same_file_as(replacement.identity())
    {
        return Err(io::Error::other(
            "The destination refers to the source file",
        ));
    }
    let texture = frame.texture();
    drop(frame);
    options.publish(&texture, source, directory, replacement, cancel)
}

#[cfg(test)]
#[path = "processing/tests.rs"]
mod tests;
