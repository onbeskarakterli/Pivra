//! Shared save, destination selection and off-thread still-image encoding.
use super::super::{ImageView, undo::Undo};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use pivra::{
    image_cache::FileKey,
    image_edit::{
        Edit,
        export::{self, Format, Size},
    },
};
use std::{
    path::{Path, PathBuf},
    rc::Rc,
};

pub(super) const CONVERT: &str = "convert-image";
pub(super) const SAVE: &str = "save-image";
pub(super) const SAVE_AS: &str = "save-image-as";
pub(super) const DISCARD: &str = "discard-image-edits";

type Finished = Box<dyn FnOnce(bool)>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Save,
    SaveAs,
    Resized,
    Convert,
}

impl Kind {
    fn title(self) -> &'static str {
        match self {
            Self::Save => "Save Image",
            Self::SaveAs => "Save Image As",
            Self::Resized => "Save Resized Image",
            Self::Convert => "Convert Image",
        }
    }
}

fn original_format(path: &Path) -> Option<Format> {
    [Format::Png, Format::Jpeg(90)]
        .into_iter()
        .find(|format| format.accepts(path))
}

pub(super) fn install(window: &adw::ApplicationWindow, view: &ImageView, undo: &Rc<Undo>) {
    for (name, kind) in [
        (CONVERT, Kind::Convert),
        (SAVE, Kind::Save),
        (SAVE_AS, Kind::SaveAs),
    ] {
        let action = gio::SimpleAction::new(name, None);
        let owner = window.downgrade();
        let view = view.clone();
        let undo = undo.clone();
        action.connect_activate(move |_, _| {
            if let Some(window) = owner.upgrade() {
                request(&window, &view, undo.clone(), kind, Box::new(|_| {}));
            }
        });
        window.add_action(&action);
    }
    let discard = gio::SimpleAction::new(DISCARD, None);
    let source = view.clone();
    discard.connect_activate(move |_, _| source.discard_edits());
    window.add_action(&discard);
    let reload = gio::SimpleAction::new("reload-saved-image", None);
    let saved_view = view.clone();
    let owner = window.downgrade();
    reload.connect_activate(move |_, _| {
        if let Some(window) = owner.upgrade() {
            if let Some(key) = saved_view.edit_key() {
                saved_view.invalidate_cache_paths(&[key.path]);
            }
            saved_view.invalidate_thumbnails();
            if let Some(action) = window.lookup_action("reload-media") {
                action.activate(None);
            }
        }
    });
    window.add_action(&reload);
    let weak = window.downgrade();
    let update = move || {
        use super::session::{BUSY, DIRTY, state};
        let Some(window) = weak.upgrade() else { return };
        let available = state(&window, "image-edit-supported")
            && !state(&window, BUSY)
            && !state(&window, "file-operation-busy")
            && !super::crop::active(&window)
            && !super::super::slideshow::active(&window);
        let dirty = state(&window, DIRTY) && state(&window, "image-edit-ready");
        for (name, enabled) in [
            (CONVERT, available),
            (SAVE, available && dirty),
            (SAVE_AS, available),
            (DISCARD, available && dirty),
        ] {
            if let Some(action) = window
                .lookup_action(name)
                .and_downcast::<gio::SimpleAction>()
            {
                action.set_enabled(enabled);
            }
        }
    };
    for (name, property) in [
        ("image-edit-supported", "state"),
        ("image-edit-ready", "state"),
        (super::session::BUSY, "state"),
        ("file-operation-busy", "state"),
        (super::session::DIRTY, "state"),
        ("slideshow", "state"),
        ("cancel-image-crop", "enabled"),
    ] {
        if let Some(action) = window.lookup_action(name) {
            let update = update.clone();
            action.connect_notify_local(Some(property), move |_, _| update());
        }
    }
    update();
}

pub(super) fn request(
    window: &adw::ApplicationWindow,
    view: &ImageView,
    notify: Rc<Undo>,
    mut kind: Kind,
    finished: Finished,
) {
    use super::session::{BUSY, DIRTY, set, state};
    if !state(window, "image-edit-ready")
        || state(window, BUSY)
        || state(window, "file-operation-busy")
        || super::crop::active(window)
        || super::super::slideshow::active(window)
    {
        finished(false);
        return;
    }
    if kind == Kind::Save && !state(window, DIRTY) {
        finished(false);
        return;
    }
    let Some((source, texture, edit)) = super::source(window, view) else {
        finished(false);
        return;
    };
    if !Size(texture.width(), texture.height()).valid() {
        notify.notify("Image saving is limited to 24 MP and 32768 pixels per edge");
        finished(false);
        return;
    }
    set(window, BUSY, true);
    let owner = window.downgrade();
    let verified_key = view.edit_key();
    let view = view.clone();
    let revision = view.edit_revision();
    let finished: Finished = Box::new(move |success| {
        let current = if let Some(window) = owner.upgrade() {
            let saves_edits = matches!(kind, Kind::Save | Kind::SaveAs);
            let current = success && (!saves_edits || view.mark_edit_saved(revision, edit));
            set(&window, BUSY, false);
            current
        } else {
            false
        };
        finished(current);
    });
    let (w, h) = edit.size((texture.width(), texture.height()));
    let output = Output {
        source,
        texture,
        edit,
        size: Size(w, h),
    };
    if kind == Kind::Save
        && let Some(format) = original_format(&output.source)
        && let Some(key) = verified_key.filter(|key| key.path == output.source)
    {
        let dialog = adw::MessageDialog::new(
            Some(window),
            Some("Replace the Original Image?"),
            Some("This saves your edits over the original file."),
        );
        dialog.add_responses(&[("cancel", "Cancel"), ("replace", "Replace Original")]);
        dialog.set_response_appearance("replace", adw::ResponseAppearance::Destructive);
        dialog.set_close_response("cancel");
        dialog.set_default_response(Some("cancel"));
        dialog.set_destroy_with_parent(true);
        let owner = window.downgrade();
        let reply = std::cell::RefCell::new(Some((output, key, finished)));
        dialog.connect_response(None, move |_, response| {
            let Some((output, key, finished)) = reply.borrow_mut().take() else {
                return;
            };
            let Some(window) = owner.upgrade().filter(|_| response == "replace") else {
                finished(false);
                return;
            };
            let Some(permit) = export::Permit::acquire() else {
                notify.notify("Another image export is in progress");
                finished(false);
                return;
            };
            run(
                &window,
                output,
                Destination::Original(key),
                format,
                permit,
                notify.clone(),
                finished,
            );
        });
        dialog.present();
        return;
    }
    if kind == Kind::Save {
        kind = Kind::SaveAs;
    }
    format_dialog(window, output, kind, notify, finished);
}

fn format_dialog(
    window: &adw::ApplicationWindow,
    output: Output,
    kind: Kind,
    notify: Rc<Undo>,
    finished: Finished,
) {
    let Size(w, h) = output.size;
    let dialog = adw::MessageDialog::new(
        Some(window),
        Some(kind.title()),
        Some(&format!("{w} × {h} px")),
    );
    dialog.set_destroy_with_parent(true);
    dialog.add_responses(&[("cancel", "Cancel"), ("continue", "Choose Destination…")]);
    dialog.set_response_appearance("continue", adw::ResponseAppearance::Suggested);
    dialog.set_close_response("cancel");
    let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let select = gtk::DropDown::from_strings(&["PNG (lossless)", "JPEG"]);
    select.set_widget_name("export-format");
    let quality = gtk::SpinButton::with_range(1., 100., 1.);
    quality.set_value(90.);
    let options = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    options.append(&gtk::Label::new(Some("JPEG quality")));
    options.append(&quality);
    let alpha = gtk::Label::new(Some("Transparent pixels are composited on white."));
    alpha.set_wrap(true);
    options.set_visible(false);
    alpha.set_visible(false);
    body.append(&select);
    body.append(&options);
    body.append(&alpha);
    select.connect_selected_notify(move |select| {
        options.set_visible(select.selected() == 1);
        alpha.set_visible(select.selected() == 1);
    });
    let source_folder =
        (kind == Kind::SaveAs).then(|| super::destination::append_choices(&body, &dialog));
    dialog.set_extra_child(Some(&body));
    let reply = std::cell::RefCell::new(Some((output, finished)));
    let owner = window.downgrade();
    dialog.connect_response(None, move |_, response| {
        let Some((output, finished)) = reply.borrow_mut().take() else {
            return;
        };
        let Some(window) = owner.upgrade().filter(|_| response == "continue") else {
            finished(false);
            return;
        };
        let format = if select.selected() == 1 {
            Format::Jpeg(quality.value_as_int() as u8)
        } else {
            Format::Png
        };
        if source_folder
            .as_ref()
            .is_some_and(gtk::CheckButton::is_active)
        {
            save_in_source(&window, output, format, notify.clone(), finished);
        } else {
            choose_destination(&window, output, format, kind, notify.clone(), finished);
        }
    });
    dialog.present();
}

struct Output {
    source: PathBuf,
    texture: gdk::Texture,
    edit: Edit,
    size: Size,
}

enum Destination {
    New(PathBuf),
    Original(FileKey),
}

pub(super) fn choose(
    window: &adw::ApplicationWindow,
    source: PathBuf,
    texture: gdk::Texture,
    edit: Edit,
    size: Size,
    format: Format,
    notify: Rc<Undo>,
) {
    choose_destination(
        window,
        Output {
            source,
            texture,
            edit,
            size,
        },
        format,
        Kind::Resized,
        notify,
        Box::new(|_| {}),
    );
}

fn save_in_source(
    window: &adw::ApplicationWindow,
    output: Output,
    format: Format,
    notify: Rc<Undo>,
    finished: Finished,
) {
    let Some(directory) = super::destination::Folder::Source
        .for_source(&output.source)
        .ok()
    else {
        notify.notify("The source has no local containing folder");
        finished(false);
        return;
    };
    let dialog = adw::MessageDialog::new(
        Some(window),
        Some("Save in Source Folder"),
        Some(&directory.to_string_lossy()),
    );
    dialog.set_destroy_with_parent(true);
    dialog.add_responses(&[("cancel", "Cancel"), ("save", "Save")]);
    dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
    dialog.set_close_response("cancel");
    let name = gtk::Entry::new();
    name.set_widget_name("output-source-filename");
    let stem = output
        .source
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();
    let stem: String = stem
        .chars()
        .filter(|character| !character.is_control())
        .take(48)
        .collect();
    name.set_text(&format!("{stem}-edited.{}", format.extension()));
    name.set_activates_default(true);
    dialog.set_default_response(Some("save"));
    let owner = window.downgrade();
    let reply = std::cell::RefCell::new(Some((output, finished)));
    let field = name.clone();
    dialog.connect_response(None, move |_, response| {
        let Some((output, finished)) = reply.borrow_mut().take() else {
            return;
        };
        let Some(window) = owner.upgrade().filter(|_| response == "save") else {
            finished(false);
            return;
        };
        let Some(target) = super::destination::source_filename(&output.source, &field.text())
            .filter(|target| format.accepts(target))
        else {
            notify.notify(&format!(
                "Enter a filename ending in .{}",
                format.extension()
            ));
            finished(false);
            return;
        };
        let Some(permit) = export::Permit::acquire() else {
            notify.notify("Another image export is in progress");
            finished(false);
            return;
        };
        run(
            &window,
            output,
            Destination::New(target),
            format,
            permit,
            notify.clone(),
            finished,
        );
    });
    dialog.set_extra_child(Some(&name));
    dialog.present();
}

fn choose_destination(
    window: &adw::ApplicationWindow,
    output: Output,
    format: Format,
    kind: Kind,
    notify: Rc<Undo>,
    finished: Finished,
) {
    let Some(permit) = export::Permit::acquire() else {
        notify.notify("Another image export is in progress");
        finished(false);
        return;
    };
    let stem = output
        .source
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();
    let chooser = gtk::FileDialog::builder()
        .title(kind.title())
        .modal(true)
        .initial_name(format!(
            "{stem}-{}.{}",
            if kind == Kind::Convert {
                "converted"
            } else {
                "edited"
            },
            format.extension()
        ))
        .build();
    chooser.set_initial_folder(output.source.parent().map(gio::File::for_path).as_ref());
    let owner = window.downgrade();
    chooser.save(Some(window), gio::Cancellable::NONE, move |result| {
        let (Ok(destination), Some(window)) = (result, owner.upgrade().filter(|w| w.is_visible()))
        else {
            finished(false);
            return;
        };
        let Some(path) = destination.path() else {
            notify.notify("Choose a local destination");
            finished(false);
            return;
        };
        if !format.accepts(&path) {
            notify.notify(&format!("Choose a .{} filename", format.extension()));
            finished(false);
            return;
        }
        run(
            &window,
            output,
            Destination::New(path),
            format,
            permit,
            notify,
            finished,
        );
    });
}

fn run(
    window: &adw::ApplicationWindow,
    output: Output,
    destination: Destination,
    format: Format,
    permit: export::Permit,
    notify: Rc<Undo>,
    finished: Finished,
) {
    let cancel = gio::Cancellable::new();
    let reload = matches!(destination, Destination::Original(_)).then(|| output.source.clone());
    let progress = adw::MessageDialog::new(Some(window), Some("Saving image…"), None);
    progress.set_destroy_with_parent(true);
    progress.add_response("cancel", "Cancel");
    progress.set_close_response("cancel");
    let stop = cancel.clone();
    progress.connect_response(None, move |_, _| stop.cancel());
    let stop = cancel.clone();
    let closing = window.connect_close_request(move |_| {
        stop.cancel();
        glib::Propagation::Proceed
    });
    let hold = window.application().map(|app| app.hold());
    let window = window.downgrade();
    progress.present();
    let worker_cancel = cancel.clone();
    let job = gio::spawn_blocking(move || {
        let _permit = permit;
        let pixels = export::pixels(&output.texture, output.edit, output.size, &worker_cancel)?;
        match destination {
            Destination::New(path) => export::write(&pixels, &path, format, &worker_cancel),
            Destination::Original(key) => {
                export::write_original(&pixels, &key, format, &worker_cancel)
            }
        }
    });
    glib::MainContext::default().spawn_local(async move {
        let _hold = hold;
        let result = job.await;
        if let Some(window) = window.upgrade() {
            window.disconnect(closing);
        }
        let was_cancelled = cancel.is_cancelled();
        progress.close();
        match result {
            Ok(Ok(())) => {
                notify.notify("Image saved");
                finished(true);
                if let Some(window) = window.upgrade()
                    && let Some(path) = reload
                    && window
                        .lookup_action("context-media")
                        .and_then(|action| action.state())
                        .is_some_and(|uri| {
                            uri.str() == Some(gio::File::for_path(&path).uri().as_str())
                        })
                    && let Some(action) = window.lookup_action("reload-saved-image")
                {
                    action.activate(None);
                }
            }
            Ok(Err(error)) => {
                if !was_cancelled || error.kind() != std::io::ErrorKind::Interrupted {
                    notify.notify(&format!("Could not save image · {error}"));
                }
                finished(false);
            }
            Err(_) => {
                notify.notify("Could not save image");
                finished(false);
            }
        }
    });
}
