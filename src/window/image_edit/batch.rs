//! Thumbnail selection conversion with one secure decode and one encoder at a time.

use super::super::{ImageView, batch_operations::within_batch_limit, undo::Undo};
use adw::prelude::*;
use gtk::{gio, glib};
use pivra::image_edit::{
    Edit,
    export::{self, Format, Size},
};
use std::{
    io,
    path::{Path, PathBuf},
    rc::Rc,
};

pub(super) const ACTION: &str = "convert-selected-images";

pub(super) fn install(window: &adw::ApplicationWindow, view: &ImageView, undo: &Rc<Undo>) {
    let action = gio::SimpleAction::new(ACTION, None);
    let weak_action = action.downgrade();
    let owner = window.downgrade();
    let selection = view.clone();
    let direct = view.thumbnail_batch_button();
    let update = move || {
        if let (Some(action), Some(window)) = (weak_action.upgrade(), owner.upgrade()) {
            let paths = selection.marked_thumbnails();
            let eligible = paths.iter().filter(|path| possible_still(path)).count();
            let available = !super::super::slideshow::active(&window) && paths.len() <= 128;
            action.set_enabled(available && eligible != 0);
            if let Some(button) = direct.upgrade() {
                button.set_visible(available && eligible >= 2);
            }
        }
    };
    for name in ["clear-thumbnail-selection", "slideshow"] {
        if let Some(action) = window.lookup_action(name) {
            let update = update.clone();
            action.connect_notify_local(Some("state"), move |_, _| update());
        }
    }
    update();
    let owner = window.downgrade();
    let view = view.clone();
    let undo = undo.clone();
    action.connect_activate(move |_, _| {
        let Some(window) = owner.upgrade() else {
            return;
        };
        let paths = view.marked_thumbnails();
        if paths.is_empty() || !within_batch_limit(&undo, paths.len()) {
            return;
        }
        let dialog = adw::MessageDialog::new(
            Some(&window),
            Some("Batch Convert"),
            Some(&format!(
                "{} marked files. Unsupported and animated media are skipped.",
                paths.len()
            )),
        );
        dialog.set_destroy_with_parent(true);
        dialog.add_responses(&[("cancel", "Cancel"), ("continue", "Choose Destination…")]);
        dialog.set_close_response("cancel");
        dialog.set_response_appearance("continue", adw::ResponseAppearance::Suggested);
        let box_ = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let format = gtk::DropDown::from_strings(&["PNG (lossless)", "JPEG"]);
        let quality = gtk::SpinButton::with_range(1., 100., 1.);
        quality.set_value(90.);
        let scale = gtk::SpinButton::with_range(1., 3200., 1.);
        scale.set_value(100.);
        let collision = gtk::DropDown::from_strings(&["Skip Existing", "Keep Both"]);
        let preview = gtk::Label::new(None);
        preview.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        let example = paths[0].clone();
        let label = preview.clone();
        let quality_control = quality.clone();
        let update = move |format: &gtk::DropDown| {
            let jpeg = format.selected() == 1;
            let format = if jpeg { Format::Jpeg(90) } else { Format::Png };
            label.set_text(&format!(
                "Example output · {}",
                output(&example, format).display()
            ));
            quality_control.set_sensitive(jpeg);
        };
        update(&format);
        format.connect_selected_notify(update);
        for (text, chooser) in [
            ("Format", format.upcast_ref::<gtk::Widget>()),
            ("JPEG quality (white background)", quality.upcast_ref()),
            ("Scale (%)", scale.upcast_ref()),
            ("Filename conflicts", collision.upcast_ref()),
        ] {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            let label = gtk::Label::new(Some(text));
            label.set_hexpand(true);
            label.set_xalign(0.);
            row.append(&label);
            row.append(chooser);
            box_.append(&row);
        }
        box_.append(&preview);
        dialog.set_extra_child(Some(&box_));
        let paths = std::cell::RefCell::new(Some(paths));
        let owner = window.downgrade();
        let notify = undo.clone();
        dialog.connect_response(None, move |_, response| {
            let Some(paths) = paths.borrow_mut().take() else {
                return;
            };
            if response == "continue"
                && let Some(window) = owner.upgrade()
            {
                let options = Options {
                    format: if format.selected() == 1 {
                        Format::Jpeg(quality.value_as_int() as u8)
                    } else {
                        Format::Png
                    },
                    percent: scale.value(),
                    keep_both: collision.selected() == 1,
                };
                choose(&window, paths, options, notify.clone());
            }
        });
        dialog.present();
    });
    window.add_action(&action);
}

fn possible_still(path: &Path) -> bool {
    pivra::discovery::supported_photo(path)
        && !path.extension().is_some_and(|ext| {
            ["gif", "apng", "dng"]
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        })
}

#[derive(Clone, Copy)]
struct Options {
    format: Format,
    percent: f64,
    keep_both: bool,
}

fn choose(
    window: &adw::ApplicationWindow,
    paths: Vec<PathBuf>,
    options: Options,
    notify: Rc<Undo>,
) {
    let Some(permit) = export::Permit::acquire() else {
        notify.notify("Another image export is in progress");
        return;
    };
    let dialog = gtk::FileDialog::builder()
        .title("Choose Conversion Destination")
        .modal(true)
        .build();
    let owner = window.downgrade();
    dialog.select_folder(Some(window), gio::Cancellable::NONE, move |result| {
        let (Ok(file), Some(window)) =
            (result, owner.upgrade().filter(|window| window.is_visible()))
        else {
            return;
        };
        let Some(directory) = file.path() else {
            notify.notify("Choose a local destination folder");
            return;
        };
        let dialog = adw::MessageDialog::new(Some(&window), Some("Converting images…"), None);
        dialog.set_destroy_with_parent(true);
        dialog.add_response("cancel", "Cancel");
        dialog.set_close_response("cancel");
        let cancel = gio::Cancellable::new();
        let stop = cancel.clone();
        dialog.connect_response(None, move |_, _| stop.cancel());
        let stop = cancel.clone();
        let close = window.connect_close_request(move |_| {
            stop.cancel();
            glib::Propagation::Proceed
        });
        let hold = window.application().map(|app| app.hold());
        let owner = window.downgrade();
        dialog.present();
        glib::MainContext::default().spawn_local(async move {
            let (_permit, _hold) = (permit, hold);
            let total = paths.len();
            let (mut done, mut skipped, mut failed) = (0, 0, 0);
            let mut first_error = None;
            for (index, path) in paths.into_iter().enumerate() {
                if cancel.is_cancelled() {
                    break;
                }
                dialog.set_body(&format!("File {} of {total}", index + 1));
                let directory = directory.clone();
                let cancel = cancel.clone();
                let worker_cancel = cancel.clone();
                let job = gio::spawn_blocking(move || {
                    convert(&path, &directory, options, &worker_cancel)
                });
                match job.await {
                    Ok(Ok(Some(()))) => done += 1,
                    _ if cancel.is_cancelled() => break,
                    Ok(Ok(None)) => skipped += 1,
                    Ok(Err(error)) => {
                        failed += 1;
                        first_error.get_or_insert_with(|| error.to_string());
                    }
                    Err(_) => {
                        failed += 1;
                        first_error.get_or_insert_with(|| "File worker failed".into());
                    }
                }
            }
            if let Some(window) = owner.upgrade() {
                window.disconnect(close);
            }
            let cancelled = cancel.is_cancelled();
            dialog.close();
            let result = if cancelled { " · Cancelled" } else { "" };
            let error = first_error
                .map(|error| format!(" · {error}"))
                .unwrap_or_default();
            notify.notify(&format!(
                "{done} converted · {skipped} skipped · {failed} failed{result}{error}"
            ));
        });
    });
}

fn output(source: &Path, format: Format) -> PathBuf {
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    let stem: String = stem.chars().take(48).collect();
    PathBuf::from(format!("{stem}-converted.{}", format.extension()))
}

fn convert(
    source: &Path,
    directory: &Path,
    options: Options,
    cancel: &gio::Cancellable,
) -> io::Result<Option<()>> {
    if !possible_still(source) || crate::image_view::animated_source(source) {
        return Ok(None);
    }
    let context = glib::MainContext::new();
    let frame = context
        .with_thread_default(|| context.block_on(crate::image_loader::load(source, cancel)))
        .map_err(io::Error::other)?
        .map_err(io::Error::other)?;
    if frame.delay().is_some() {
        return Ok(None);
    }
    let texture = frame.texture();
    drop(frame);
    let size = Size(texture.width(), texture.height()).scale(options.percent);
    let image = export::pixels(&texture, Edit::default(), size, cancel)?;
    match export::write_with_policy(
        &image,
        &directory.join(output(source, options.format)),
        options.format,
        options.keep_both,
        cancel,
    ) {
        Ok(()) => Ok(Some(())),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_media_skips_before_decoding_and_names_are_distinct() {
        let dir = tempfile::tempdir().unwrap();
        let options = Options {
            format: Format::Jpeg(90),
            percent: 65.,
            keep_both: false,
        };
        for filename in ["video.mp4", "unknown.txt", "animation.gif"] {
            let path = dir.path().join(filename);
            std::fs::write(&path, b"controlled animation or unsupported source").unwrap();
            assert!(
                convert(&path, dir.path(), options, &gio::Cancellable::new())
                    .unwrap()
                    .is_none()
            );
        }
        assert_eq!(
            output(Path::new("Fotoğraf.png"), options.format),
            Path::new("Fotoğraf-converted.jpg")
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
    }
}
