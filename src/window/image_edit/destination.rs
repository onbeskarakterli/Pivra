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

pub(super) fn buttons(body: &gtk::Box) -> (gtk::Button, gtk::Button) {
    // MessageDialog's stock response row is adaptive. Put both immediate
    // destinations in the same vertical line above its native Cancel response.
    let actions = gtk::Box::new(gtk::Orientation::Vertical, 6);
    actions.set_margin_top(6);
    let source = gtk::Button::builder()
        .label("Source Folder")
        .name("output-source-folder")
        .css_classes(["suggested-action"])
        .build();
    let choose = gtk::Button::builder()
        .label("Choose Destination…")
        .name("output-choose-folder")
        .build();
    actions.append(&source);
    actions.append(&choose);
    body.append(&actions);
    (source, choose)
}

pub(super) fn filename(name: &str) -> Option<&Path> {
    let path = Path::new(name);
    let mut parts = path.components();
    let std::path::Component::Normal(filename) = parts.next()? else {
        return None;
    };
    (parts.next().is_none()
        && filename == name
        && name.len() <= 255
        && !name.trim().is_empty()
        && !name.chars().any(char::is_control))
    .then_some(path)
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
        assert_eq!(filename("edited ç.png"), Some(Path::new("edited ç.png")));
        for name in [
            "",
            " ",
            ".",
            "..",
            "/absolute.png",
            "../outside.png",
            "sub/file.png",
            "./name.jpg",
            "line\nbreak.png",
            "escape.png/",
        ] {
            assert!(filename(name).is_none());
        }
    }
}
