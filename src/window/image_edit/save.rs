//! Native destination selection and progress for single-image export.

use super::super::undo::Undo;
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use pivra::image_edit::{
    Edit,
    export::{self, Size},
};
use std::{path::PathBuf, rc::Rc};

pub(super) fn choose(
    window: &adw::ApplicationWindow,
    source: PathBuf,
    texture: gdk::Texture,
    edit: Edit,
    size: Size,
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
        .initial_name(format!("{stem}-edited.png"))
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
        if !path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
        {
            notify.notify("Choose a .png filename");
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
            export::write_png(&pixels, &path, &worker_cancel)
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
