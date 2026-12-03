//! Save a dirty image under a new filename in its verified original format.
use super::super::destination::{self, Folder};
use super::{Destination, Finished, Format, Output, Undo, confirm_original, export, run};
use adw::prelude::*;
use gtk::{gio, glib};
use pivra::image_cache::FileKey;
use std::{
    cell::RefCell,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    rc::Rc,
};

pub(super) fn show(
    window: &adw::ApplicationWindow,
    output: Output,
    key: Option<FileKey>,
    notify: Rc<Undo>,
    finished: Finished,
) {
    let source_path = output.source.clone();
    let original = source_path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let dialog = adw::MessageDialog::new(Some(window), Some("Save As"), None);
    dialog.set_destroy_with_parent(true);
    dialog.set_modal(true);

    let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let name = gtk::Entry::new();
    name.set_widget_name("output-source-filename");
    name.set_text(&original);
    let label = gtk::Label::builder()
        .label("Filename")
        .xalign(0.)
        .mnemonic_widget(&name)
        .build();
    name.update_property(&[gtk::accessible::Property::Label("Filename")]);
    let info = gtk::Label::new(Some("Checking original file format…"));
    info.set_widget_name("save-as-format");
    info.set_wrap(true);
    info.set_xalign(0.);
    let warning = gtk::Label::builder()
        .name("save-as-filename-warning")
        .xalign(0.)
        .wrap(true)
        .css_classes(["warning"])
        .build();
    body.append(&label);
    body.append(&name);
    body.append(&info);
    body.append(&warning);
    let (here, elsewhere) = destination::buttons(&dialog, &body);
    dialog.set_extra_child(Some(&body));

    let verified = Rc::new(RefCell::new(None::<(FileKey, Format, bool)>));
    let refresh = {
        let here = here.downgrade();
        let elsewhere = elsewhere.downgrade();
        let warning = warning.downgrade();
        let source = source_path.clone();
        let verified = verified.clone();
        move |field: &gtk::Entry| {
            let (Some(here), Some(elsewhere), Some(warning)) =
                (here.upgrade(), elsewhere.upgrade(), warning.upgrade())
            else {
                return;
            };
            let text = field.text();
            let validated = valid_name(&source, &text);
            let same = validated.is_some_and(|filename| filename.file_name() == source.file_name());
            let verified = verified.borrow();
            let known = verified.is_some();
            let replaceable = verified
                .as_ref()
                .is_some_and(|(_, _, replaceable)| *replaceable);
            here.set_label(if same {
                "Source Folder / Overwrite"
            } else {
                "Source Folder"
            });
            let error = if validated.is_none() {
                "Enter a valid filename with the original extension."
            } else if same && known && !replaceable {
                "The original cannot safely be replaced. Choose a different filename or folder."
            } else if same {
                "This filename would replace the original in its source folder and requires confirmation."
            } else {
                ""
            };
            warning.set_label(error);
            warning.set_visible(!error.is_empty());
            elsewhere.set_sensitive(known && validated.is_some());
            here.set_sensitive(known && validated.is_some() && (!same || replaceable));
        }
    };
    refresh(&name);
    name.connect_changed(refresh.clone());

    let request = Rc::new(RefCell::new(Some((output, finished))));
    let closing = request.clone();
    dialog.connect_response(None, move |_, _| {
        if let Some((_, finished)) = closing.borrow_mut().take() {
            finished(false);
        }
    });

    let select = {
        let field = name.downgrade();
        let dialog = dialog.downgrade();
        let owner = window.downgrade();
        let source = source_path.clone();
        let verified = verified.clone();
        move |in_source: bool| {
            let (Some(field), Some(dialog), Some(window), Some((key, format, replaceable))) = (
                field.upgrade(),
                dialog.upgrade(),
                owner.upgrade(),
                verified.borrow().clone(),
            ) else {
                return;
            };
            let text = field.text();
            let Some(name) = valid_name(&source, &text) else {
                return;
            };
            let same_name = name.file_name() == source.file_name();
            if in_source && same_name && !replaceable {
                return;
            }
            let Some((output, finished)) = request.borrow_mut().take() else {
                return;
            };
            let name = name.to_owned();
            dialog.close();
            if in_source && same_name {
                confirm_original(&window, output, key, format, notify.clone(), finished, true);
            } else if in_source {
                match Folder::Source.for_source(&output.source) {
                    Ok(directory) => {
                        let target = directory.join(name);
                        write(&window, output, target, format, notify.clone(), finished);
                    }
                    Err(error) => {
                        notify.notify(&error.to_string());
                        finished(false);
                    }
                }
            } else {
                pick(
                    &window,
                    output,
                    name,
                    (key, format),
                    notify.clone(),
                    finished,
                );
            }
        }
    };
    let direct = select.clone();
    here.connect_clicked(move |_| direct(true));
    elsewhere.connect_clicked(move |_| select(false));
    dialog.present();
    name.grab_focus();
    let stem = source_path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();
    name.select_region(0, stem.chars().count() as i32);

    let source = source_path.clone();
    let job = gio::spawn_blocking(move || -> io::Result<_> {
        let key = key
            .filter(|key| key.path == source)
            .ok_or_else(|| io::Error::other("The original file identity is unavailable"))?;
        let format = Format::inspect_original(&key)?;
        let replaceable = export::can_replace_original(&key);
        Ok(format.map(|format| (key, format, replaceable)))
    });
    let field = name.downgrade();
    let info = info.downgrade();
    glib::MainContext::default().spawn_local(async move {
        let result = job.await;
        let (Some(field), Some(info)) = (field.upgrade(), info.upgrade()) else { return };
        match result {
            Ok(Ok(Some(result))) => {
                info.set_text(&format!("File format: {}", result.1.display_name()));
                verified.replace(Some(result));
            }
            Ok(Ok(None)) => info.set_text(
                "Saving in the original format is unsupported. Convert Image can create a PNG or JPEG."
            ),
            Ok(Err(error)) => info.set_text(&format!("Could not verify the original format: {error}")),
            Err(_) => info.set_text("Could not verify the original format."),
        }
        refresh(&field);
    });
}

fn valid_name<'a>(source: &Path, text: &'a str) -> Option<&'a Path> {
    let name = destination::filename(text)?;
    (name.extension().is_some() && name.extension() == source.extension()).then_some(name)
}

fn pick(
    window: &adw::ApplicationWindow,
    output: Output,
    name: PathBuf,
    original: (FileKey, Format),
    notify: Rc<Undo>,
    finished: Finished,
) {
    let dialog = gtk::FileDialog::builder()
        .title("Choose Save As Destination")
        .modal(true)
        .build();
    dialog.set_initial_folder(output.source.parent().map(gio::File::for_path).as_ref());
    let owner = window.downgrade();
    dialog.select_folder(Some(window), gio::Cancellable::NONE, move |result| {
        let (Ok(folder), Some(window)) = (result, owner.upgrade().filter(|w| w.is_visible()))
        else {
            finished(false);
            return;
        };
        let Some(directory) = folder.path() else {
            notify.notify("Choose a local destination");
            finished(false);
            return;
        };
        let (key, format) = original;
        let target = directory.join(name);
        if target.file_name() != output.source.file_name() {
            write(&window, output, target, format, notify, finished);
            return;
        }
        let source = output.source.clone();
        let owner = window.downgrade();
        let job = gio::spawn_blocking(move || same_folder(&source, &directory));
        glib::MainContext::default().spawn_local(async move {
            let comparison = job.await;
            let Some(window) = owner.upgrade().filter(|window| window.is_visible()) else {
                finished(false);
                return;
            };
            match comparison {
                Ok(Ok(true)) => {
                    confirm_original(&window, output, key, format, notify, finished, true)
                }
                Ok(Ok(false)) => write(&window, output, target, format, notify, finished),
                _ => {
                    notify.notify("Could not verify the destination folder");
                    finished(false);
                }
            }
        });
    });
}

fn same_folder(source: &Path, destination: &Path) -> io::Result<bool> {
    let source = fs::metadata(Folder::Source.for_source(source)?)?;
    let destination = fs::metadata(destination)?;
    Ok(source.is_dir()
        && destination.is_dir()
        && (source.dev(), source.ino()) == (destination.dev(), destination.ino()))
}

fn write(
    window: &adw::ApplicationWindow,
    output: Output,
    target: PathBuf,
    format: Format,
    notify: Rc<Undo>,
    finished: Finished,
) {
    let Some(permit) = export::Permit::acquire() else {
        notify.notify("Another image export is in progress");
        finished(false);
        return;
    };
    run(
        window,
        output,
        Destination::New(target),
        format,
        permit,
        notify,
        finished,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folder_aliases_resolve_to_the_same_source_directory() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        let other = dir.path().join("other");
        let alias = dir.path().join("alias");
        fs::create_dir(&real).unwrap();
        fs::create_dir(&other).unwrap();
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        let source = real.join("photo.png");
        assert!(same_folder(&source, &real).unwrap());
        assert!(same_folder(&source, &alias).unwrap());
        assert!(!same_folder(&source, &other).unwrap());
        assert!(same_folder(&source, &dir.path().join("missing")).is_err());
    }

    #[test]
    fn edited_filename_requires_original_extension_and_a_single_basename() {
        let source = Path::new("/photos/original.jpeg");
        assert_eq!(
            valid_name(source, "original.jpeg"),
            Some(Path::new("original.jpeg"))
        );
        assert_eq!(
            valid_name(source, "Edited ş.jpeg"),
            Some(Path::new("Edited ş.jpeg"))
        );
        for name in [
            "Edited.jpg",
            "Edited.png",
            "Edited",
            "../Edited.jpeg",
            "/Edited.jpeg",
            "",
        ] {
            assert!(valid_name(source, name).is_none());
        }
    }
}
