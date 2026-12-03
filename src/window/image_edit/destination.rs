//! Shared destination choice for new image files.
use adw::prelude::*;
use gtk::glib;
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

const ACTION_CSS: &str = "
    window.pivra-output-dialog .response-area { padding: 0; }
    window.pivra-output-dialog .message-area { padding-bottom: 18px; }
    window.pivra-output-dialog .message-area > .child { padding-left: 18px; padding-right: 18px; }
    .pivra-output-actions button.source { background-color: #1a5fb4; color: white; }
    .pivra-output-actions button.choose { background-color: #f8d458; color: #201600; }
    .pivra-output-actions button.cancel { background-color: #a51d2d; color: white; }
    .pivra-output-actions button.source:hover { background-color: #1c71d8; }
    .pivra-output-actions button.choose:hover { background-color: #ffe481; }
    .pivra-output-actions button.cancel:hover { background-color: #c01c28; }
    .pivra-output-actions button.source:active { background-color: #144985; }
    .pivra-output-actions button.choose:active { background-color: #e8ba3e; }
    .pivra-output-actions button.cancel:active { background-color: #861824; }
    .pivra-output-actions button:disabled { opacity: 0.55; }
";

pub(super) fn buttons(dialog: &adw::MessageDialog, body: &gtk::Box) -> (gtk::Button, gtk::Button) {
    thread_local! {
        static STYLED: std::cell::RefCell<glib::WeakRef<gtk::gdk::Display>> = Default::default();
    }
    // These dialogs use a custom action group, so the theme's empty
    // response area must not reserve a second footer.
    dialog.add_css_class("pivra-output-dialog");
    let display = body.display();
    STYLED.with_borrow_mut(|styled| {
        if styled.upgrade().as_ref() != Some(&display) {
            let css = gtk::CssProvider::new();
            css.load_from_string(ACTION_CSS);
            gtk::style_context_add_provider_for_display(
                &display,
                &css,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            styled.set(Some(&display));
        }
    });
    let actions = gtk::Box::new(gtk::Orientation::Vertical, 6);
    actions.set_homogeneous(true);
    actions.set_margin_top(6);
    actions.add_css_class("pivra-output-actions");
    let [source, choose, cancel] = [
        ("Source Folder", "output-source-folder", "source"),
        ("Choose Destination…", "output-choose-folder", "choose"),
        ("Cancel", "output-cancel", "cancel"),
    ]
    .map(|(label, name, class)| {
        let button = gtk::Button::builder()
            .label(label)
            .name(name)
            .css_classes([class])
            .build();
        actions.append(&button);
        button
    });
    dialog.set_close_response("cancel");
    let owner = dialog.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(dialog) = owner.upgrade() {
            dialog.close();
        }
    });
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
