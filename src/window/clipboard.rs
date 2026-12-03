//! Desktop clipboard actions. No filesystem transfer or image decode.
use super::{FileContext, undo::Undo};
use crate::image_view::ImageView;
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
};

pub(super) const PATH: &str = "copy-file-path";
pub(super) const PATHS: &str = "copy-selected-paths";
pub(super) const FILES: &str = "copy-files";
pub(super) const IMAGE: &str = "copy-image";

fn path_text(paths: &[PathBuf]) -> Option<String> {
    if paths.is_empty() {
        return None;
    }
    let mut payload = String::new();
    for path in paths {
        let path = path
            .to_str()
            .filter(|text| path.is_absolute() && !text.contains(['\n', '\r']))?;
        if !payload.is_empty() {
            payload.push('\n');
        }
        payload.push_str(path);
    }
    Some(payload)
}

fn install_paths(window: &adw::ApplicationWindow, view: &ImageView, notify: &Rc<Undo>) {
    let action = gio::SimpleAction::new(PATHS, None);
    action.set_enabled(false);
    if let Some(clear) = window.lookup_action("clear-thumbnail-selection") {
        let action = action.downgrade();
        let selection = view.clone();
        clear.connect_notify_local(Some("state"), move |_, _| {
            if let Some(action) = action.upgrade() {
                action.set_enabled(path_text(&selection.marked_thumbnails()).is_some());
            }
        });
    }
    let owner = window.downgrade();
    let view = view.clone();
    let notify = notify.clone();
    action.connect_activate(move |_, _| {
        if let Some(window) = owner.upgrade() {
            let paths = view.marked_thumbnails();
            if let Some(text) = path_text(&paths) {
                window.clipboard().set_text(&text);
                notify.notify(&format!("{} paths copied", paths.len()));
            }
        }
    });
    window.add_action(&action);
}

fn payloads(files: &[gio::File]) -> (String, String) {
    let uris: Vec<_> = files.iter().map(|file| file.uri()).collect();
    (
        format!("{}\r\n", uris.join("\r\n")),
        format!("copy\n{}", uris.join("\n")),
    )
}

fn files_provider(paths: &[PathBuf]) -> gdk::ContentProvider {
    let files: Vec<_> = paths.iter().map(gio::File::for_path).collect();
    let (standard, gnome) = payloads(&files);
    gdk::ContentProvider::new_union(&[
        gdk::ContentProvider::for_bytes("text/uri-list", &glib::Bytes::from_owned(standard)),
        gdk::ContentProvider::for_bytes(
            "x-special/gnome-copied-files",
            &glib::Bytes::from_owned(gnome),
        ),
        gdk::ContentProvider::for_value(&gdk::FileList::from_array(&files).to_value()),
    ])
}

pub(super) fn update_image_action(window: &adw::ApplicationWindow, view: &ImageView, path: &Path) {
    if let Some(action) = window
        .lookup_action(IMAGE)
        .and_downcast::<gio::SimpleAction>()
    {
        action.set_enabled(view.clipboard_texture(path).is_some());
    }
}

pub(super) fn install(
    window: &adw::ApplicationWindow,
    context: Rc<RefCell<FileContext>>,
    view: &ImageView,
    notifications: &Rc<Undo>,
) {
    install_paths(window, view, notifications);
    for (name, kind, targeted) in [
        (PATH, PATH, false),
        (FILES, FILES, false),
        (IMAGE, IMAGE, false),
        ("copy-thumbnail-path", PATH, true),
        ("copy-thumbnail-file", FILES, true),
    ] {
        let action = gio::SimpleAction::new(name, targeted.then_some(glib::VariantTy::STRING));
        action.set_enabled(name != IMAGE);
        let window_weak = window.downgrade();
        let context = context.clone();
        let notifications = notifications.clone();
        let view = view.clone();
        action.connect_activate(move |_, value| {
            let Some(window) = window_weak.upgrade() else {
                return;
            };
            let path = {
                let context = context.borrow();
                if targeted {
                    context.thumbnail_path(value)
                } else {
                    context
                        .collection
                        .current()
                        .map(|item| item.path().to_owned())
                }
            };
            let Some(path) = path else { return };
            let clipboard = window.clipboard();
            let (result, message) = match kind {
                PATH => {
                    clipboard.set_text(&path.to_string_lossy());
                    (Ok(()), "File path copied".into())
                }
                FILES => {
                    let mut paths = if targeted {
                        Vec::new()
                    } else {
                        view.marked_thumbnails()
                    };
                    if paths.is_empty() {
                        paths.push(path);
                    }
                    let message = if paths.len() == 1 {
                        "File copied to clipboard".into()
                    } else {
                        format!("{} files copied to clipboard", paths.len())
                    };
                    (
                        clipboard.set_content(Some(&files_provider(&paths))),
                        message,
                    )
                }
                IMAGE => {
                    let Some(texture) = view.clipboard_texture(&path) else {
                        return;
                    };
                    let content = gdk::ContentProvider::for_value(&texture.to_value());
                    (
                        clipboard.set_content(Some(&content)),
                        "Image copied to clipboard".into(),
                    )
                }
                _ => unreachable!(),
            };
            match result {
                Ok(()) => notifications.notify(&message),
                Err(error) => {
                    notifications.notify(&format!("Could not copy to clipboard: {error}"))
                }
            }
        });
        window.add_action(&action);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_paths_keep_catalog_order_and_reject_ambiguous_names() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        let files = [
            PathBuf::from("/tmp/çekim #1.png"),
            PathBuf::from("/tmp/second.mp4"),
        ];
        assert_eq!(
            path_text(&files).as_deref(),
            Some("/tmp/çekim #1.png\n/tmp/second.mp4")
        );
        for bad in [
            PathBuf::from("relative"),
            PathBuf::from("/tmp/one\ntwo"),
            PathBuf::from("/tmp/one\rtwo"),
            PathBuf::from(OsStr::from_bytes(b"/tmp/\xff")),
        ] {
            assert!(path_text(&[files[0].clone(), bad]).is_none());
        }
        assert!(path_text(&[]).is_none());
    }

    #[test]
    fn file_clipboard_payloads_keep_uri_encoding_order_and_copy_intent() {
        let files = [
            gio::File::for_path("/tmp/çekim #1.png"),
            gio::File::for_path("/tmp/second.mp4"),
        ];
        let (standard, gnome) = payloads(&files);
        assert_eq!(
            standard,
            "file:///tmp/%C3%A7ekim%20%231.png\r\nfile:///tmp/second.mp4\r\n"
        );
        assert_eq!(
            gnome,
            "copy\nfile:///tmp/%C3%A7ekim%20%231.png\nfile:///tmp/second.mp4"
        );
    }
}
