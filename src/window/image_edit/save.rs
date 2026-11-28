//! Native destination selection and progress for single-image export.

use super::super::{ImageView, undo::Undo};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use pivra::image_edit::{
    Edit,
    export::{self, Format, Size},
};
use std::{path::PathBuf, rc::Rc};

pub(super) const ACTION: &str = "export-image";

pub(super) fn install(window: &adw::ApplicationWindow, view: &ImageView, undo: &Rc<Undo>) {
    let action = gio::SimpleAction::new(ACTION, None);
    let owner = window.downgrade();
    let view = view.clone();
    let undo = undo.clone();
    action.connect_activate(move |_, _| {
        let Some(window) = owner.upgrade() else {
            return;
        };
        if super::crop::active(&window) || super::super::slideshow::active(&window) {
            return;
        }
        let Some((source, texture, edit)) = super::source(&window, &view) else {
            return;
        };
        if !Size(texture.width(), texture.height()).valid() {
            undo.notify("Image editing is limited to 24 MP and 32768 pixels per edge");
            return;
        }
        let (w, h) = edit.size((texture.width(), texture.height()));
        let dialog = adw::MessageDialog::new(
            Some(&window),
            Some("Export Image"),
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
        dialog.set_extra_child(Some(&body));
        let selected = std::cell::RefCell::new(Some((source, texture)));
        let owner = window.downgrade();
        let notify = undo.clone();
        dialog.connect_response(None, move |_, response| {
            let Some((source, texture)) = selected.borrow_mut().take() else {
                return;
            };
            if response == "continue"
                && let Some(window) = owner.upgrade()
            {
                let format = if select.selected() == 1 {
                    Format::Jpeg(quality.value_as_int() as u8)
                } else {
                    Format::Png
                };
                choose(
                    &window,
                    source,
                    texture,
                    edit,
                    Size(w, h),
                    format,
                    notify.clone(),
                );
            }
        });
        dialog.present();
    });
    window.add_action(&action);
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
    let Some(permit) = export::Permit::acquire() else {
        notify.notify("Another image export is in progress");
        return;
    };
    let cancel = gio::Cancellable::new();
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    let chooser = gtk::FileDialog::builder()
        .title("Export Image")
        .modal(true)
        .initial_name(format!("{stem}-edited.{}", format.extension()))
        .build();
    chooser.set_initial_folder(source.parent().map(gio::File::for_path).as_ref());
    let owner = window.downgrade();
    let token = cancel.clone();
    chooser.save(Some(window), Some(&cancel), move |result| {
        let (Ok(destination), Some(window)) =
            (result, owner.upgrade().filter(|win| win.is_visible()))
        else {
            return;
        };
        let Some(path) = destination.path() else {
            notify.notify("Choose a local destination");
            return;
        };
        if !format.accepts(&path) {
            notify.notify(&format!("Choose a .{} filename", format.extension()));
            return;
        }
        let progress = adw::MessageDialog::new(Some(&window), Some("Exporting image…"), None);
        progress.add_response("cancel", "Cancel");
        progress.set_close_response("cancel");
        let stop = token.clone();
        progress.connect_response(None, move |_, _| stop.cancel());
        let stop = token.clone();
        let closing = window.connect_close_request(move |_| {
            stop.cancel();
            glib::Propagation::Proceed
        });
        let hold = window.application().map(|app| app.hold());
        let window = window.downgrade();
        progress.present();
        let worker_cancel = token.clone();
        let job = gio::spawn_blocking(move || {
            let _permit = permit;
            let pixels = export::pixels(&texture, edit, size, &worker_cancel)?;
            export::write(&pixels, &path, format, &worker_cancel)
        });
        glib::MainContext::default().spawn_local(async move {
            let _hold = hold;
            let result = job.await;
            if let Some(window) = window.upgrade() {
                window.disconnect(closing);
            }
            let was_cancelled = token.is_cancelled();
            progress.close();
            match result {
                Ok(Ok(())) => notify.notify("Image saved"),
                _ if was_cancelled => {}
                Ok(Err(error)) => notify.notify(&format!("Could not export image · {error}")),
                Err(_) => notify.notify("Could not export image"),
            }
        });
    });
}
