//! Shared destination choice for new image files.
use adw::prelude::*;
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Clone)]
pub(super) enum Folder {
    Source,
    Chosen(PathBuf),
}

impl Folder {
    pub(super) fn for_source<'a>(&'a self, path: &'a Path) -> io::Result<&'a Path> {
        match self {
            Self::Source => path
                .parent()
                .filter(|parent| parent.is_absolute())
                .ok_or_else(|| io::Error::other("The source has no local containing folder")),
            Self::Chosen(directory) => Ok(directory),
        }
    }
}

pub(super) fn append_choices(body: &gtk::Box, dialog: &adw::MessageDialog) -> gtk::CheckButton {
    let title = gtk::Label::builder()
        .label("Output Destination")
        .xalign(0.)
        .css_classes(["heading"])
        .build();
    let source = gtk::CheckButton::with_label("Source Folder");
    source.set_widget_name("output-source-folder");
    let other = gtk::CheckButton::with_label("Choose Destination…");
    other.set_group(Some(&source));
    other.set_active(true);
    body.append(&title);
    body.append(&source);
    body.append(&other);
    let dialog = dialog.downgrade();
    source.connect_toggled(move |source| {
        if let Some(dialog) = dialog.upgrade() {
            dialog.set_response_label(
                "continue",
                if source.is_active() {
                    "Continue"
                } else {
                    "Choose Destination…"
                },
            );
        }
    });
    source
}

pub(super) fn source_filename(source: &Path, name: &str) -> Option<PathBuf> {
    let name = name.trim();
    let mut parts = Path::new(name).components();
    let std::path::Component::Normal(filename) = parts.next()? else {
        return None;
    };
    if parts.next().is_some() || filename != name || name.chars().any(char::is_control) {
        return None;
    }
    Some(Folder::Source.for_source(source).ok()?.join(filename))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_folder_resolves_each_path_and_rejects_non_basename_output() {
        let home = Path::new("/media/a/photo.jpg");
        assert_eq!(
            Folder::Source.for_source(home).unwrap(),
            Path::new("/media/a")
        );
        assert_eq!(
            Folder::Source
                .for_source(Path::new("/media/b/photo.jpg"))
                .unwrap(),
            Path::new("/media/b")
        );
        assert!(Folder::Source.for_source(Path::new("photo.jpg")).is_err());
        assert_eq!(
            source_filename(home, "edited ç.png").as_deref(),
            Some(Path::new("/media/a/edited ç.png"))
        );
        for name in [
            "",
            ".",
            "..",
            "/absolute.png",
            "../outside.png",
            "sub/file.png",
            "./name.jpg",
            "line\nbreak.png",
            "escape.png/",
        ] {
            assert!(source_filename(home, name).is_none());
        }
    }
}
