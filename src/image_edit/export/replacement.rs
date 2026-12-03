//! Publish confirmed image edits without overwriting an unverified directory entry.
use super::{Format, Replacement, Temporary, cancelled, move_no_replace};
use gtk::gio;
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
};

pub(super) fn publish(
    directory: &File,
    directory_fd: &Path,
    staged: &File,
    temporary: &mut Temporary,
    name: &OsStr,
    target: &Path,
    replace: Replacement<'_>,
    format: Format,
    output: &File,
    cancel: &gio::Cancellable,
) -> io::Result<()> {
    let (expected, original) = match replace {
        Replacement::Original(key) => (key, true),
        Replacement::Destination(destination) => (&destination.key, false),
    };
    let changed = if original {
        "The original changed. Use Save As to keep your edits."
    } else {
        "The destination changed after confirmation"
    };
    let source_path = directory_fd.join(name);
    let mut source = OpenOptions::new()
        .read(true)
        .custom_flags(0x20000 | 0x800) // O_NOFOLLOW | O_NONBLOCK
        .open(&source_path)?;
    let metadata = source.metadata()?;
    if !expected.matches_regular(&metadata, false) {
        return Err(io::Error::other(changed));
    }
    if original {
        let mut signature = [0; 8];
        let count = source.read(&mut signature)?;
        let same_format = match format {
            Format::Png => count == 8 && signature == *b"\x89PNG\r\n\x1a\n",
            Format::Jpeg(_) => count >= 3 && signature.starts_with(&[0xff, 0xd8, 0xff]),
        };
        if !same_format {
            return Err(io::Error::other(
                "The original format cannot safely be replaced. Use Save As.",
            ));
        }
    }
    output.set_permissions(fs::Permissions::from_mode(
        metadata.permissions().mode() & 0o777,
    ))?;
    output.sync_all()?;
    cancelled(cancel)?;
    if !expected.matches_regular(&fs::symlink_metadata(&source_path)?, false) {
        return Err(io::Error::other(changed));
    }

    // Linux lacks an identity-conditional rename. Move the entry aside, check
    // what was moved, then publish only if the name is still free.
    let original = OsStr::new("original");
    move_no_replace(directory, name, staged, original)?;
    temporary.keep_original = true;
    let verified = fs::symlink_metadata(temporary.path.join(original))
        .is_ok_and(|displaced| expected.matches_regular(&displaced, true));
    let commit = if verified {
        cancelled(cancel)
            .and_then(|_| move_no_replace(staged, OsStr::new("image"), directory, name))
    } else {
        Err(io::Error::other(changed))
    };
    match commit {
        Ok(()) => {
            temporary.keep_original = false;
            Ok(())
        }
        Err(error) => {
            if move_no_replace(staged, original, directory, name).is_ok() {
                temporary.keep_original = false;
                return Err(error);
            }
            let recovery = fs::read_link(&temporary.path)
                .or_else(|_| temporary.path.canonicalize())
                .unwrap_or_else(|_| {
                    target
                        .parent()
                        .unwrap_or(Path::new("."))
                        .join(temporary.path.file_name().unwrap_or_default())
                });
            Err(io::Error::other(format!(
                "{error} · The prior file is preserved at {}",
                recovery.join(original).display()
            )))
        }
    }
}
