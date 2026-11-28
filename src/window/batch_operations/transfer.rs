//! Local, identity-checked transfer and inverse operations.
use gtk::{gio, glib, prelude::*};
use pivra::rename::move_no_replace;
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    fs::{self, File, Metadata, OpenOptions},
    io::{self, BufRead, BufReader},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Copy)]
pub(super) enum Collision<'a> {
    Skip,
    KeepBoth,
    Overwrite(&'a Conflicts),
}

#[derive(Default)]
pub(super) struct Conflicts {
    pub count: usize,
    replaceable: HashMap<OsString, Replacement>,
}

impl Conflicts {
    pub(super) fn replaceable_count(&self) -> usize {
        self.replaceable.len()
    }
}

struct Replacement {
    file: File,
    expected: Metadata,
}

impl Replacement {
    fn validate(&self, to: &Directory, name: &OsStr, source: &Metadata) -> io::Result<()> {
        let unchanged = content_stamp(&self.file.metadata()?) == content_stamp(&self.expected)
            && fs::symlink_metadata(to.descriptor_path().join(name)).is_ok_and(|current| {
                current.is_file() && content_stamp(&current) == content_stamp(&self.expected)
            });
        if !unchanged || inode(source) == inode(&self.expected) {
            return Err(io::Error::other(format!(
                "{} changed after confirmation or is the source file",
                name.to_string_lossy()
            )));
        }
        Ok(())
    }

    fn displace(&self, to: &Directory, name: &OsStr, source: &Metadata) -> io::Result<Staging> {
        let mut prior = Staging::new(to)?;
        to.current()?;
        self.validate(to, name, source)?;
        // Linux cannot replace a path conditionally on its inode. Move the
        // entry aside, verify what was moved, then publish with NOREPLACE.
        // An unexpected entry can never be discarded as the approved file.
        move_no_replace(&to.file, name, &prior.dir, OsStr::new("payload"))?;
        prior.keep_on_drop = true;
        if !fs::symlink_metadata(prior.path())
            .is_ok_and(|meta| meta.is_file() && data_stamp(&meta) == data_stamp(&self.expected))
        {
            return Err(restore_displaced(
                &prior,
                to,
                name,
                "The destination changed during replacement",
            ));
        }
        Ok(prior)
    }
}

#[derive(Debug)]
pub(super) struct PreservedDestination(String);

impl std::fmt::Display for PreservedDestination {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PreservedDestination {}

fn restore_displaced(prior: &Staging, to: &Directory, name: &OsStr, message: &str) -> io::Error {
    match move_no_replace(&prior.dir, OsStr::new("payload"), &to.file, name) {
        Ok(()) => io::Error::other(format!("{message} · destination restored")),
        Err(error) => io::Error::other(PreservedDestination(format!(
            "{message} · {error} · Prior destination preserved at {}",
            prior.original_path().display()
        ))),
    }
}

fn open_entry(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(0x200000 | 0x20000) // O_PATH | O_NOFOLLOW
        .open(path)
}

pub(super) struct Directory {
    path: PathBuf,
    file: File,
}

impl Directory {
    pub(super) fn open(path: PathBuf) -> io::Result<Arc<Self>> {
        let file = File::open(&path)?;
        if !file.metadata()?.is_dir() {
            return Err(io::Error::other("The selected destination is not a folder"));
        }
        Ok(Arc::new(Self { path, file }))
    }

    pub(super) fn inspect_conflicts(
        &self,
        sources: &[io::Result<Source>],
        moving: bool,
    ) -> io::Result<Conflicts> {
        self.current()?;
        let destination = self.descriptor_path();
        let mut conflicts = Conflicts::default();
        for source in sources.iter().filter_map(|source| source.as_ref().ok()) {
            // Moving a file back to its own folder cannot use either policy.
            if moving && source.is_in(self)? {
                continue;
            }
            let path = destination.join(source.name());
            if let Ok(meta) = fs::symlink_metadata(&path) {
                conflicts.count += 1;
                if meta.is_file()
                    && let Ok(file) = open_entry(&path)
                    && let Ok(held) = file.metadata()
                    && content_stamp(&held) == content_stamp(&meta)
                    && inode(&held) != inode(&source.file.metadata()?)
                {
                    conflicts.replaceable.insert(
                        source.name().to_owned(),
                        Replacement {
                            file,
                            expected: held,
                        },
                    );
                }
            }
        }
        Ok(conflicts)
    }

    fn current(&self) -> io::Result<()> {
        if inode(&self.file.metadata()?) != inode(&fs::metadata(&self.path)?) {
            return Err(io::Error::other("The folder changed"));
        }
        Ok(())
    }

    fn descriptor_path(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.file.as_raw_fd()))
    }
}

pub(super) struct Source {
    path: PathBuf,
    dir: Arc<Directory>,
    file: File,
}

impl Source {
    pub(super) fn capture(path: PathBuf) -> io::Result<Self> {
        let dir = Directory::open(
            path.parent()
                .ok_or_else(|| io::Error::other("Missing source folder"))?
                .to_owned(),
        )?;
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::other("Missing source filename"))?;
        let file = open_entry(&dir.descriptor_path().join(name))?;
        if !file.metadata()?.is_file() {
            return Err(io::Error::other(
                "Only regular files can be copied or moved",
            ));
        }
        Ok(Self { path, dir, file })
    }

    fn check_current(&self) -> io::Result<Metadata> {
        self.dir.current()?;
        let held = self.file.metadata()?;
        if inode(&held)
            != inode(&fs::symlink_metadata(
                self.dir.descriptor_path().join(self.name()),
            )?)
        {
            return Err(io::Error::other("The source file changed"));
        }
        Ok(held)
    }

    fn name(&self) -> &OsStr {
        self.path.file_name().expect("captured filename")
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    fn is_in(&self, directory: &Directory) -> io::Result<bool> {
        Ok(inode(&self.dir.file.metadata()?) == inode(&directory.file.metadata()?))
    }

    pub(super) fn transfer(
        &self,
        to: &Arc<Directory>,
        moving: bool,
        collision: Collision<'_>,
        cancel: &gio::Cancellable,
    ) -> io::Result<ResultFile> {
        self.transfer_as(to, self.name(), moving, collision, cancel)
    }

    fn transfer_as(
        &self,
        to: &Arc<Directory>,
        name: &OsStr,
        moving: bool,
        collision: Collision<'_>,
        cancel: &gio::Cancellable,
    ) -> io::Result<ResultFile> {
        cancelled(cancel)?;
        let original = self.check_current()?;
        to.current()?;
        if moving && self.is_in(to)? {
            return Err(io::Error::other("The file is already in that folder"));
        }
        let replacement = match collision {
            Collision::Overwrite(conflicts) => conflicts.replaceable.get(name),
            _ => None,
        };
        if let Some(replacement) = replacement {
            replacement.validate(to, name, &original)?;
        } else if moving && original.dev() == to.file.metadata()?.dev() {
            let held = self.file.try_clone()?;
            let result = publish(to, name, collision, |candidate| {
                cancelled(cancel)?;
                self.check_current()?;
                move_no_replace(&self.dir.file, self.name(), &to.file, candidate)?;
                if inode(&fs::symlink_metadata(to.descriptor_path().join(candidate))?)
                    != inode(&original)
                {
                    return Err(rollback(
                        &to.file,
                        candidate,
                        &self.dir,
                        self.name(),
                        "The source changed during the move",
                    ));
                }
                Ok(())
            });
            match result {
                Ok(name) => {
                    return Ok(ResultFile {
                        name: to.path.join(name),
                        file: held,
                        removed_source: true,
                        replaced_destination: false,
                        warning: None,
                    });
                }
                Err(error) if error.raw_os_error() == Some(18) => {} // EXDEV, including mount boundaries
                Err(error) => return Err(error),
            }
        }

        if replacement.is_none() && !matches!(collision, Collision::KeepBoth) {
            match fs::symlink_metadata(to.descriptor_path().join(name)) {
                Ok(_) => return Err(io::Error::from(io::ErrorKind::AlreadyExists)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        let stage = Staging::new(to)?;
        let from = PathBuf::from(format!("/proc/self/fd/{}", self.file.as_raw_fd()));
        gio::File::for_path(&from)
            .copy(
                &gio::File::for_path(stage.path()),
                gio::FileCopyFlags::ALL_METADATA,
                Some(cancel),
                None,
            )
            .map_err(io::Error::other)?;
        let copied = File::open(stage.path())?;
        let verified = copied.metadata()?;
        if content_stamp(&self.check_current()?) != content_stamp(&original)
            || verified.len() != original.len()
        {
            return Err(io::Error::other("The source changed while copying"));
        }
        if moving {
            verify_copy(&from, &stage.path(), cancel)?;
        }
        cancelled(cancel)?;
        let displaced = replacement
            .map(|replacement| replacement.displace(to, name, &original))
            .transpose()?;
        let candidate = publish(to, name, collision, |candidate| {
            cancelled(cancel)?;
            if content_stamp(&self.check_current()?) != content_stamp(&original) {
                return Err(io::Error::other("The source changed before publishing"));
            }
            move_no_replace(&stage.dir, OsStr::new("payload"), &to.file, candidate)
        })
        .map_err(|error| match &displaced {
            Some(old) => restore_displaced(old, to, name, &error.to_string()),
            None => error,
        })?;
        let output = to.path.join(candidate);
        let retire_failure = if moving {
            self.retire(&original, &output, &verified).err()
        } else {
            None
        };
        let removed_source = moving && retire_failure.is_none();
        let mut warning =
            retire_failure.map(|error| format!("Copied to {} · {error}", output.display()));
        if let Some(old) = displaced {
            let recovery = if warning.is_some() {
                true
            } else {
                let expected = &replacement.expect("displaced replacement").expected;
                !fs::symlink_metadata(old.path())
                    .is_ok_and(|meta| data_stamp(&meta) == data_stamp(expected))
                    || fs::remove_file(old.path()).is_err()
            };
            if recovery {
                warning.get_or_insert_with(String::new).push_str(&format!(
                    " · Prior destination preserved at {}",
                    old.original_path().display()
                ));
            }
        }
        Ok(ResultFile {
            name: output,
            file: copied,
            removed_source,
            replaced_destination: replacement.is_some(),
            warning,
        })
    }

    fn retire(&self, original: &Metadata, output: &Path, verified: &Metadata) -> io::Result<()> {
        if content_stamp(&self.check_current()?) != content_stamp(original) {
            return Err(io::Error::other("The original changed and was kept"));
        }
        let mut retired = Staging::new(&self.dir)?;
        retired.keep_on_drop = true;
        move_no_replace(
            &self.dir.file,
            self.name(),
            &retired.dir,
            OsStr::new("payload"),
        )?;
        // A rename may change ctime. Identity, size and data mtime must match.
        let retire = || -> io::Result<()> {
            let source = fs::symlink_metadata(retired.path())?;
            if data_stamp(&source) != data_stamp(original)
                || data_stamp(&fs::symlink_metadata(output)?) != data_stamp(verified)
            {
                return Err(io::Error::other("The source or copied file changed"));
            }
            fs::remove_file(retired.path())
        };
        retire().map_err(|error| {
            rollback(
                &retired.dir,
                OsStr::new("payload"),
                &self.dir,
                self.name(),
                &format!(
                    "{error}; preserved source at {}",
                    retired.original_path().display()
                ),
            )
        })
    }
}

pub(super) struct ResultFile {
    pub name: PathBuf,
    file: File,
    pub removed_source: bool,
    pub replaced_destination: bool,
    pub warning: Option<String>,
}

pub(super) struct Moved {
    original: PathBuf,
    original_dir: Arc<Directory>,
    destination: Source,
}

impl Moved {
    pub(super) fn new(source: Source, to: Arc<Directory>, result: ResultFile) -> Option<Self> {
        if !result.removed_source || result.replaced_destination {
            return None;
        }
        Some(Self {
            original: source.path,
            original_dir: source.dir,
            destination: Source {
                path: result.name,
                dir: to,
                file: result.file,
            },
        })
    }

    pub(super) fn undo(&self) -> io::Result<(PathBuf, PathBuf)> {
        let name = self.original.file_name().expect("original filename");
        let result = self.destination.transfer_as(
            &self.original_dir,
            name,
            true,
            Collision::Skip,
            &gio::Cancellable::new(),
        )?;
        if let Some(warning) = result.warning {
            return Err(io::Error::other(warning));
        }
        Ok((self.destination.path.clone(), self.original.clone()))
    }
}

fn publish(
    to: &Directory,
    name: &OsStr,
    collision: Collision<'_>,
    mut commit: impl FnMut(&OsStr) -> io::Result<()>,
) -> io::Result<OsString> {
    let mut candidate = name.to_owned();
    for suffix in 2..=1025 {
        to.current()?;
        match commit(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(error)
                if error.kind() == io::ErrorKind::AlreadyExists
                    && matches!(collision, Collision::KeepBoth) =>
            {
                candidate = unique_name(name, suffix);
            }
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "No available filename",
    ))
}

fn unique_name(filename: &OsStr, suffix: usize) -> OsString {
    let name = Path::new(filename);
    let mut stem = name.file_stem().unwrap_or(filename).to_owned();
    stem.push(format!(" ({suffix})"));
    if let Some(extension) = name.extension() {
        stem.push(".");
        stem.push(extension);
    }
    stem
}

fn rollback(
    from: &File,
    name: &OsStr,
    to: &Directory,
    original: &OsStr,
    message: &str,
) -> io::Error {
    match move_no_replace(from, name, &to.file, original) {
        Ok(()) => io::Error::other(format!("{message} · original retained")),
        Err(error) => io::Error::other(format!("{message} · rollback failed: {error}")),
    }
}

fn inode(meta: &Metadata) -> (u64, u64) {
    (meta.dev(), meta.ino())
}
fn data_stamp(meta: &Metadata) -> ((u64, u64), u64, i64, i64) {
    (inode(meta), meta.len(), meta.mtime(), meta.mtime_nsec())
}
fn content_stamp(meta: &Metadata) -> (((u64, u64), u64, i64, i64), i64, i64) {
    (data_stamp(meta), meta.ctime(), meta.ctime_nsec())
}

fn cancelled(token: &gio::Cancellable) -> io::Result<()> {
    token.set_error_if_cancelled().map_err(io::Error::other)
}

fn verify_copy(from: &Path, to: &Path, cancel: &gio::Cancellable) -> io::Result<()> {
    let (mut left, mut right) = (
        BufReader::new(File::open(from)?),
        BufReader::new(File::open(to)?),
    );
    loop {
        cancelled(cancel)?;
        let (a, b) = (left.fill_buf()?, right.fill_buf()?);
        let count = a.len().min(b.len());
        if a.is_empty() != b.is_empty() || a[..count] != b[..count] {
            return Err(io::Error::other("Copied bytes differ from the original"));
        }
        if count == 0 {
            return Ok(());
        }
        left.consume(count);
        right.consume(count);
    }
}

struct Staging {
    root: PathBuf,
    parent: PathBuf,
    dir: File,
    keep_on_drop: bool,
}

impl Staging {
    fn new(parent: &Directory) -> io::Result<Self> {
        let root = glib::mkdtemp(parent.descriptor_path().join(".pivra-transfer-XXXXXX"))
            .ok_or_else(io::Error::last_os_error)?;
        let dir = File::open(&root).inspect_err(|_| {
            let _ = fs::remove_dir(&root);
        })?;
        Ok(Self {
            root,
            parent: parent.path.clone(),
            dir,
            keep_on_drop: false,
        })
    }

    fn path(&self) -> PathBuf {
        self.root.join("payload")
    }
    fn original_path(&self) -> PathBuf {
        self.parent
            .join(self.root.file_name().expect("staging directory name"))
            .join("payload")
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.keep_on_drop {
            let _ = fs::remove_file(self.path());
        }
        let _ = fs::remove_dir(&self.root);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_only_approved_copy_and_move_conflicts() {
        for moving in [false, true] {
            let from = tempfile::tempdir().unwrap();
            let to = tempfile::tempdir().unwrap();
            let item = from.path().join("source.png");
            let target = to.path().join("source.png");
            fs::write(&item, b"source").unwrap();
            fs::write(&target, b"old destination").unwrap();
            let paths = [
                item.clone(),
                from.path().join("free.png"),
                from.path().join("late.png"),
            ];
            fs::write(&paths[1], b"free source").unwrap();
            fs::write(&paths[2], b"late source").unwrap();
            let sources = paths.map(Source::capture);
            let folder = Directory::open(to.path().to_owned()).unwrap();
            let conflicts = folder.inspect_conflicts(&sources, moving).unwrap();
            assert_eq!((conflicts.count, conflicts.replaceable_count()), (1, 1));
            let policy = Collision::Overwrite(&conflicts);
            let cancel = gio::Cancellable::new();
            fs::write(to.path().join("late.png"), b"late destination").unwrap();
            let [source, free, late] = sources.map(Result::unwrap);
            let replaced = source.transfer(&folder, moving, policy, &cancel).unwrap();
            assert!(replaced.replaced_destination && replaced.warning.is_none());
            assert_eq!(replaced.removed_source, moving);
            assert_eq!(item.exists(), !moving);
            assert_eq!(fs::read(&target).unwrap(), b"source");
            assert!(Moved::new(source, folder.clone(), replaced).is_none());
            let result = free.transfer(&folder, moving, policy, &cancel).unwrap();
            assert!(!result.replaced_destination && result.warning.is_none());
            assert_eq!(fs::read(&result.name).unwrap(), b"free source");
            if moving {
                Moved::new(free, folder.clone(), result)
                    .unwrap()
                    .undo()
                    .unwrap();
                assert_eq!(
                    fs::read(from.path().join("free.png")).unwrap(),
                    b"free source"
                );
                assert_eq!(fs::read(&target).unwrap(), b"source");
            }
            assert_eq!(
                late.transfer(&folder, moving, policy, &cancel)
                    .err()
                    .unwrap()
                    .kind(),
                io::ErrorKind::AlreadyExists
            );
            assert_eq!(
                fs::read(to.path().join("late.png")).unwrap(),
                b"late destination"
            );
            assert!(fs::read_dir(to.path()).unwrap().all(|p| {
                !p.unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".pivra-")
            }));
        }
    }

    #[test]
    fn cannot_authorize_hardlinks_symlinks_directories_or_sockets() {
        let from = tempfile::tempdir().unwrap();
        let to = tempfile::tempdir().unwrap();
        let names = ["same.png", "link.png", "dir.png", "socket.png"];
        let sources = names.map(|name| {
            let path = from.path().join(name);
            fs::write(&path, name).unwrap();
            Source::capture(path)
        });
        fs::hard_link(from.path().join(names[0]), to.path().join(names[0])).unwrap();
        std::os::unix::fs::symlink(from.path().join(names[1]), to.path().join(names[1])).unwrap();
        fs::create_dir(to.path().join(names[2])).unwrap();
        let _socket = std::os::unix::net::UnixListener::bind(to.path().join(names[3])).unwrap();
        let folder = Directory::open(to.path().to_owned()).unwrap();
        let conflicts = folder.inspect_conflicts(&sources, false).unwrap();
        assert_eq!((conflicts.count, conflicts.replaceable_count()), (4, 0));
        for source in sources.map(Result::unwrap) {
            let token = gio::Cancellable::new();
            for moving in [false, true] {
                assert_eq!(
                    source
                        .transfer(&folder, moving, Collision::Overwrite(&conflicts), &token)
                        .err()
                        .unwrap()
                        .kind(),
                    io::ErrorKind::AlreadyExists
                );
                assert_eq!(
                    fs::read(source.path()).unwrap(),
                    source.name().as_encoded_bytes()
                );
            }
        }
        assert_eq!(fs::read_dir(to.path()).unwrap().count(), 4);
    }

    #[test]
    fn changed_destination_and_failed_or_cancelled_copy_never_replace_it() {
        let from = tempfile::tempdir().unwrap();
        let to = tempfile::tempdir().unwrap();
        let original = from.path().join("source.png");
        let destination = to.path().join("source.png");
        fs::write(&original, b"original").unwrap();
        fs::write(&destination, b"existing").unwrap();
        let sources = [Source::capture(original.clone())];
        let folder = Directory::open(to.path().to_owned()).unwrap();
        let conflicts = folder.inspect_conflicts(&sources, false).unwrap();
        let source = sources[0].as_ref().unwrap();
        let token = gio::Cancellable::new();
        token.cancel();
        assert!(
            source
                .transfer(&folder, false, Collision::Overwrite(&conflicts), &token)
                .is_err()
        );
        assert_eq!(fs::read(&destination).unwrap(), b"existing");
        let token = gio::Cancellable::new();
        fs::rename(&original, from.path().join("held")).unwrap();
        fs::write(&original, b"unexpected source").unwrap();
        assert!(
            source
                .transfer(&folder, false, Collision::Overwrite(&conflicts), &token)
                .is_err()
        );
        assert_eq!(fs::read(&destination).unwrap(), b"existing");
        let same_path = Source::capture(original).unwrap();
        fs::rename(&destination, to.path().join("held")).unwrap();
        fs::write(&destination, b"late replacement").unwrap();
        assert!(
            same_path
                .transfer(&folder, true, Collision::Overwrite(&conflicts), &token)
                .is_err()
        );
        assert_eq!(fs::read(destination).unwrap(), b"late replacement");
        assert_eq!(fs::read(same_path.path()).unwrap(), b"unexpected source");
    }

    #[test]
    fn rollback_never_replaces_an_entry_that_appears_during_publication() {
        let from = tempfile::tempdir().unwrap();
        let to = tempfile::tempdir().unwrap();
        let item = from.path().join("source.png");
        let target = to.path().join("source.png");
        fs::write(&item, b"source").unwrap();
        fs::write(&target, b"existing").unwrap();
        let sources = [Source::capture(item)];
        let folder = Directory::open(to.path().to_owned()).unwrap();
        let conflicts = folder.inspect_conflicts(&sources, false).unwrap();
        let source = sources[0].as_ref().unwrap();
        let saved = conflicts.replaceable.get(source.name()).unwrap();
        let old = saved
            .displace(&folder, source.name(), &source.check_current().unwrap())
            .unwrap();
        assert!(
            restore_displaced(&old, &folder, source.name(), "Cancelled")
                .to_string()
                .contains("destination restored")
        );
        drop(old);
        assert_eq!(fs::read(&target).unwrap(), b"existing");
        let conflicts = folder.inspect_conflicts(&sources, false).unwrap();
        let saved = conflicts.replaceable.get(source.name()).unwrap();
        let old = saved
            .displace(&folder, source.name(), &source.check_current().unwrap())
            .unwrap();
        fs::write(&target, b"arrived during publish").unwrap();
        let error = restore_displaced(&old, &folder, source.name(), "Publication failed");
        assert!(error.get_ref().unwrap().is::<PreservedDestination>());
        let recovery = old.original_path();
        drop(old);
        assert_eq!(fs::read(&target).unwrap(), b"arrived during publish");
        assert_eq!(fs::read(recovery).unwrap(), b"existing");
    }

    #[test]
    fn advisory_check_counts_existing_names_in_a_mixed_batch() {
        let from = tempfile::tempdir().unwrap();
        let to = tempfile::tempdir().unwrap();
        let sources = ["photo.png", "video.mp4"].map(|name| {
            let path = from.path().join(name);
            fs::write(&path, name).unwrap();
            Source::capture(path)
        });
        let folder = Directory::open(to.path().to_owned()).unwrap();
        for moving in [false, true] {
            assert_eq!(folder.inspect_conflicts(&sources, moving).unwrap().count, 0);
        }
        // Even a dangling symlink occupies the filename.
        std::os::unix::fs::symlink("missing-target", to.path().join("photo.png")).unwrap();
        for moving in [false, true] {
            assert_eq!(folder.inspect_conflicts(&sources, moving).unwrap().count, 1);
        }
        let original_folder = Directory::open(from.path().to_owned()).unwrap();
        assert_eq!(
            original_folder
                .inspect_conflicts(&sources, true)
                .unwrap()
                .count,
            0
        );
        assert_eq!(
            original_folder
                .inspect_conflicts(&sources, false)
                .unwrap()
                .count,
            2
        );
    }

    #[test]
    fn destination_created_after_check_is_never_overwritten() {
        for moving in [false, true] {
            let from = tempfile::tempdir().unwrap();
            let to = tempfile::tempdir().unwrap();
            let item = from.path().join("source.png");
            fs::write(&item, b"original").unwrap();
            let sources = [Source::capture(item.clone())];
            let folder = Directory::open(to.path().to_owned()).unwrap();
            assert_eq!(folder.inspect_conflicts(&sources, moving).unwrap().count, 0);
            let arrived = to.path().join("source.png");
            fs::write(&arrived, b"late arrival").unwrap();
            let error = sources[0]
                .as_ref()
                .unwrap()
                .transfer(&folder, moving, Collision::Skip, &gio::Cancellable::new())
                .err()
                .unwrap();
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(fs::read(&arrived).unwrap(), b"late arrival");
            assert_eq!(fs::read(&item).unwrap(), b"original");
            assert_eq!(fs::read_dir(to.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn transfer_copies_unicode_and_never_clobbers() {
        let from = tempfile::tempdir().unwrap();
        let to = tempfile::tempdir().unwrap();
        let source = from.path().join("çekim.png");
        let destination = to.path().join("çekim.png");
        fs::write(&source, b"media data").unwrap();
        fs::write(&destination, b"unrelated").unwrap();
        let file = Source::capture(source.clone()).unwrap();
        let folder = Directory::open(to.path().to_owned()).unwrap();
        let token = gio::Cancellable::new();
        assert_eq!(
            file.transfer(&folder, false, Collision::Skip, &token)
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        let copied = file
            .transfer(&folder, false, Collision::KeepBoth, &token)
            .unwrap();
        assert_eq!(copied.name.file_name().unwrap(), "çekim (2).png");
        assert_eq!(fs::read(copied.name).unwrap(), b"media data");
        assert_eq!(fs::read(destination).unwrap(), b"unrelated");
        assert_eq!(fs::read(&source).unwrap(), b"media data");
        assert!(
            file.transfer(&file.dir, true, Collision::KeepBoth, &token)
                .is_err()
        );
        token.cancel();
        assert!(
            file.transfer(&folder, false, Collision::KeepBoth, &token)
                .is_err()
        );
        assert_eq!(fs::read_dir(to.path()).unwrap().count(), 2);
    }

    #[test]
    fn transfer_rejects_replaced_source_and_move_undo_collision() {
        let from = tempfile::tempdir().unwrap();
        let to = tempfile::tempdir().unwrap();
        let source = from.path().join("source.png");
        fs::write(&source, b"first").unwrap();
        let old = Source::capture(source.clone()).unwrap();
        fs::rename(&source, from.path().join("original")).unwrap();
        fs::write(&source, b"replacement").unwrap();
        let folder = Directory::open(to.path().to_owned()).unwrap();
        let token = gio::Cancellable::new();
        assert!(
            old.transfer(&folder, true, Collision::Skip, &token)
                .is_err()
        );
        assert!(fs::read_dir(to.path()).unwrap().next().is_none());
        let actual = Source::capture(source.clone()).unwrap();
        let result = actual
            .transfer(&folder, true, Collision::Skip, &token)
            .unwrap();
        let moved = result.name.clone();
        let record = Moved::new(actual, folder, result).unwrap();
        assert!(!source.exists());
        fs::write(&source, b"collision").unwrap();
        assert!(record.undo().is_err());
        assert_eq!(fs::read(&source).unwrap(), b"collision");
        assert_eq!(fs::read(&moved).unwrap(), b"replacement");
        fs::remove_file(&source).unwrap();
        record.undo().unwrap();
        assert_eq!(fs::read(&source).unwrap(), b"replacement");
        assert!(!moved.exists());
        assert!(record.undo().is_err());
    }

    #[test]
    #[ignore = "requires PIVRA_CROSS_MOUNT_DIR on a writable filesystem distinct from TMPDIR"]
    fn transfer_cross_mount_validates_before_source_retirement_and_undo() {
        let from = tempfile::tempdir().unwrap();
        let to = tempfile::tempdir_in(std::env::var_os("PIVRA_CROSS_MOUNT_DIR").unwrap()).unwrap();
        assert_ne!(
            fs::metadata(from.path()).unwrap().dev(),
            fs::metadata(to.path()).unwrap().dev()
        );
        let source = from.path().join("cross.png");
        let bytes = vec![0x92; 100_123];
        fs::write(&source, &bytes).unwrap();
        let token = gio::Cancellable::new();
        let folder = Directory::open(to.path().to_owned()).unwrap();
        let actual = Source::capture(source.clone()).unwrap();
        let result = actual
            .transfer(&folder, true, Collision::Skip, &token)
            .unwrap();
        let moved = result.name.clone();
        assert!(!source.exists());
        assert_eq!(fs::read(&moved).unwrap(), bytes);
        Moved::new(actual, folder, result).unwrap().undo().unwrap();
        assert_eq!(fs::read(source).unwrap(), bytes);
        assert!(fs::read_dir(to.path()).unwrap().next().is_none());
    }
}
