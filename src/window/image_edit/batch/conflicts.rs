//! Gather only the existing output entries a user can authorize replacing.
use super::{Folder, Options};
use gtk::{gio, prelude::*};
use pivra::image_edit::export::ExistingDestination;
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

pub(super) type Replacements = HashMap<PathBuf, ExistingDestination>;

pub(super) fn inspect(
    sources: &[PathBuf],
    folder: &Folder,
    options: Options,
    cancel: &gio::Cancellable,
) -> io::Result<Replacements> {
    let check = || cancel.set_error_if_cancelled().map_err(io::Error::other);
    let mut protected = HashSet::new();
    for source in sources {
        check()?;
        match fs::metadata(source) {
            Ok(metadata) => {
                protected.insert((metadata.dev(), metadata.ino()));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }

    let mut approved = Replacements::new();
    let mut targets = HashSet::new();
    for source in sources
        .iter()
        .filter(|source| options.operation.candidate(source))
    {
        check()?;
        let target = folder.for_source(source)?.join(options.output(source));
        if let Some(entry) = ExistingDestination::inspect(&target)?
            && !protected.contains(&entry.identity())
            && targets.insert(target)
        {
            approved.insert(source.clone(), entry);
        }
    }
    Ok(approved)
}

pub(super) fn paths(entries: &Replacements) -> String {
    let mut paths: Vec<&Path> = entries.values().map(ExistingDestination::path).collect();
    paths.sort_unstable();
    paths
        .iter()
        .map(|path| format!("{path:?}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::image_edit::batch::processing::{Collision, Operation};
    use pivra::image_edit::export::Format;

    #[test]
    fn approval_excludes_selected_sources_hardlinks_symlinks_and_directories() {
        let temp = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let sources = [
            temp.path().join("first.jpg"),
            temp.path().join("second.jpg"),
            temp.path().join("third.jpg"),
            temp.path().join("fourth.jpg"),
            other.path().join("first.jpg"),
        ];
        for path in &sources {
            fs::write(path, b"source").unwrap();
        }
        fs::hard_link(&sources[1], temp.path().join("first-converted.png")).unwrap();
        std::os::unix::fs::symlink(&sources[1], temp.path().join("second-converted.png")).unwrap();
        fs::create_dir(temp.path().join("third-converted.png")).unwrap();
        let writable = temp.path().join("fourth-converted.png");
        let remote_output = other.path().join("first-converted.png");
        for path in [&writable, &remote_output] {
            fs::write(path, b"output").unwrap();
        }
        let cancel = gio::Cancellable::new();
        let options = Options {
            operation: Operation::Convert(100.),
            format: Format::Png,
            collision: Collision::Overwrite,
        };
        let approved = inspect(&sources, &Folder::Source, options, &cancel).unwrap();
        assert_eq!(approved.len(), 2);
        assert_eq!(approved.get(&sources[3]).unwrap().path(), writable);
        assert_eq!(approved.get(&sources[4]).unwrap().path(), remote_output);
        assert_eq!(fs::read(&sources[1]).unwrap(), b"source");
        cancel.cancel();
        assert!(inspect(&sources, &Folder::Source, options, &cancel).is_err());
    }
}
