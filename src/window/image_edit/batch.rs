//! Thumbnail batch coordination with one secure decode and encoder at a time.
use super::super::{
    ImageView,
    batch_operations::{MAX_BATCH_FILES, within_batch_limit},
    slideshow,
    undo::Undo,
};
use super::destination::{self, Folder};
use adw::prelude::*;
use gtk::{gio, glib};
use pivra::image_edit::{Operation as Transform, export};
use std::{path::PathBuf, rc::Rc};

#[path = "batch/conflicts.rs"]
mod conflicts;
#[path = "batch/options.rs"]
mod options;
#[path = "batch/processing.rs"]
mod processing;

use options::Controls;
use processing::{Collision, Operation, Options, Outcome, Resize};

pub(super) const ACTION: &str = "convert-selected-images";
pub(super) const RESIZE: &str = "resize-selected-images";
pub(super) const ROTATE: &str = "rotate-selected-images";
pub(super) const FLIP: &str = "flip-selected-images";
pub(super) const SANITIZE: &str = "sanitize-selected-images";

pub(super) const ROTATIONS: &[(&str, &str)] = &[
    ("batch-clockwise", "Rotate Clockwise"),
    ("batch-counterclockwise", "Rotate Counterclockwise"),
    ("batch-half-turn", "Rotate 180°"),
];
pub(super) const FLIPS: &[(&str, &str)] = &[
    ("batch-horizontal", "Flip Horizontally"),
    ("batch-vertical", "Flip Vertically"),
];

fn operation(action: &str, target: Option<&str>) -> Option<(Operation, &'static str)> {
    Some(match (action, target) {
        (ACTION, None) => (Operation::Convert(100.), "Batch Convert"),
        (RESIZE, None) => (Operation::Resize(Resize::Percent(100.)), "Batch Resize"),
        (ROTATE, Some("batch-clockwise")) => (Operation::Rotate(1), ROTATIONS[0].1),
        (ROTATE, Some("batch-counterclockwise")) => (Operation::Rotate(3), ROTATIONS[1].1),
        (ROTATE, Some("batch-half-turn")) => (Operation::Rotate(2), ROTATIONS[2].1),
        (FLIP, Some("batch-horizontal")) => (Operation::Flip(Transform::Horizontal), FLIPS[0].1),
        (FLIP, Some("batch-vertical")) => (Operation::Flip(Transform::Vertical), FLIPS[1].1),
        (SANITIZE, None) => (Operation::Sanitize, "Remove Metadata"),
        _ => return None,
    })
}

pub(super) fn install(window: &adw::ApplicationWindow, view: &ImageView, undo: &Rc<Undo>) {
    for name in [ACTION, RESIZE, ROTATE, FLIP, SANITIZE] {
        let parameter = matches!(name, ROTATE | FLIP).then_some(glib::VariantTy::STRING);
        let action = gio::SimpleAction::new(name, parameter);
        action.set_enabled(false);
        let owner = window.downgrade();
        let selection = view.clone();
        let notify = undo.clone();
        action.connect_activate(move |_, target| {
            let Some((operation, title)) = operation(name, target.and_then(glib::Variant::str))
            else {
                return;
            };
            let Some(window) = owner.upgrade() else {
                return;
            };
            let paths = selection.marked_thumbnails();
            if paths.len() > 1 && within_batch_limit(&notify, paths.len()) {
                configure(&window, paths, operation, title, notify.clone());
            }
        });
        window.add_action(&action);
    }

    let owner = window.downgrade();
    let selection = view.clone();
    let update = move || {
        let Some(window) = owner.upgrade() else {
            return;
        };
        let paths = selection.marked_thumbnails();
        let available = (2..=MAX_BATCH_FILES).contains(&paths.len()) && !slideshow::active(&window);
        let still = available
            && paths
                .iter()
                .any(|path| super::super::compare_view::candidate(path));
        let metadata = available && paths.iter().any(|path| Operation::Sanitize.candidate(path));
        for (name, enabled) in [
            (ACTION, still),
            (RESIZE, still),
            (ROTATE, still),
            (FLIP, still),
            (SANITIZE, metadata),
        ] {
            if let Some(action) = window
                .lookup_action(name)
                .and_downcast::<gio::SimpleAction>()
            {
                action.set_enabled(enabled);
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
}

fn configure(
    window: &adw::ApplicationWindow,
    paths: Vec<PathBuf>,
    operation: Operation,
    title: &str,
    notify: Rc<Undo>,
) {
    let mut candidates = paths.iter().filter(|path| operation.candidate(path));
    let Some(example) = candidates.next() else {
        return;
    };
    let (content, controls) = Controls::new(operation, example.clone());
    let eligible = candidates.count() + 1;
    let mut body = format!(
        "{eligible} supported file types out of {} selected. Unsupported and animated media are skipped.",
        paths.len()
    );
    if matches!(operation, Operation::Sanitize) {
        body.push_str("

JPEG and PNG are re-encoded in sRGB with orientation applied and embedded metadata omitted. JPEG output is lossy. Filenames, visible image content and sidecar files are outside this operation.");
    }
    let dialog = adw::MessageDialog::new(Some(window), Some(title), Some(&body));
    dialog.set_destroy_with_parent(true);
    dialog.add_response("cancel", "Cancel");
    dialog.set_close_response("cancel");
    let (source, picker) = destination::buttons(&content);
    dialog.set_extra_child(Some(&content));
    let paths = Rc::new(std::cell::RefCell::new(Some(paths)));
    let select = {
        let dialog = dialog.downgrade();
        let owner = window.downgrade();
        move |source: bool| {
            let (Some(window), Some(dialog)) = (owner.upgrade(), dialog.upgrade()) else {
                return;
            };
            let options = controls.options();
            if let Operation::Resize(Resize::Exact(size)) = options.operation
                && !size.valid()
            {
                dialog.set_body("Choose dimensions within the 24 MP output limit.");
                return;
            }
            let Some(paths) = paths.borrow_mut().take() else {
                return;
            };
            dialog.close();
            if source {
                start(&window, paths, Folder::Source, options, notify.clone());
            } else {
                choose(&window, paths, options, notify.clone());
            }
        }
    };
    let select = Rc::new(select);
    let in_source = select.clone();
    source.connect_clicked(move |_| in_source(true));
    picker.connect_clicked(move |_| select(false));
    dialog.present();
}

fn choose(
    window: &adw::ApplicationWindow,
    paths: Vec<PathBuf>,
    options: Options,
    notify: Rc<Undo>,
) {
    let dialog = gtk::FileDialog::builder()
        .title("Choose Image Output Destination")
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
        start(&window, paths, Folder::Chosen(directory), options, notify);
    });
}

fn start(
    window: &adw::ApplicationWindow,
    paths: Vec<PathBuf>,
    folder: Folder,
    options: Options,
    notify: Rc<Undo>,
) {
    let Some(permit) = export::Permit::acquire() else {
        notify.notify("Another image export is in progress");
        return;
    };
    if options.collision != Collision::Overwrite {
        run(
            window,
            paths,
            folder,
            options,
            notify,
            permit,
            conflicts::Replacements::new(),
        );
        return;
    }
    let cancel = gio::Cancellable::new();
    let dialog = progress(window, "Checking existing output files…", &cancel);
    let sources = paths.clone();
    let scan_folder = folder.clone();
    let token = cancel.clone();
    let inspect =
        gio::spawn_blocking(move || conflicts::inspect(&sources, &scan_folder, options, &token));
    let owner = window.downgrade();
    dialog.present();
    glib::MainContext::default().spawn_local(async move {
        let result = inspect.await;
        let cancelled = cancel.is_cancelled();
        dialog.close();
        let Some(window) = owner.upgrade().filter(|window| window.is_visible() && !cancelled) else { return };
        let approved = match result {
            Ok(Ok(approved)) => approved,
            Ok(Err(error)) => {
                notify.notify(&format!("Could not check output destinations · {error}"));
                return;
            }
            Err(_) => {
                notify.notify("Could not check output destinations");
                return;
            }
        };
        if approved.is_empty() {
            run(&window, paths, folder, options, notify, permit, approved);
            return;
        }
        let prompt = adw::MessageDialog::new(Some(&window), Some("Overwrite Existing Outputs?"), Some(&format!(
            "Replace {} existing destination file(s) listed below? Existing sources and other conflicts will be left intact. Replacement cannot be undone.", approved.len()
        )));
        prompt.set_destroy_with_parent(true);
        prompt.set_modal(true);
        prompt.add_responses(&[("cancel", "Cancel"), ("overwrite", "Overwrite")]);
        prompt.set_default_response(Some("cancel"));
        prompt.set_close_response("cancel");
        prompt.set_response_appearance("overwrite", adw::ResponseAppearance::Destructive);
        prompt.set_extra_child(Some(&details(&conflicts::paths(&approved))));
        let state = std::cell::RefCell::new(Some((paths, folder, notify, permit, approved)));
        let owner = window.downgrade();
        prompt.connect_response(None, move |_, response| {
            let Some((paths, folder, notify, permit, approved)) = state.borrow_mut().take() else { return };
            if response == "overwrite" && let Some(window) = owner.upgrade().filter(|window| window.is_visible()) {
                run(&window, paths, folder, options, notify, permit, approved);
            }
        });
        prompt.present();
    });
}

fn progress(
    window: &adw::ApplicationWindow,
    title: &str,
    cancel: &gio::Cancellable,
) -> adw::MessageDialog {
    let dialog = adw::MessageDialog::new(Some(window), Some(title), None);
    dialog.set_destroy_with_parent(true);
    dialog.add_response("cancel", "Cancel");
    dialog.set_close_response("cancel");
    let stop = cancel.clone();
    dialog.connect_response(None, move |_, _| stop.cancel());
    let stop = cancel.clone();
    dialog.connect_destroy(move |_| stop.cancel());
    dialog
}

fn run(
    window: &adw::ApplicationWindow,
    paths: Vec<PathBuf>,
    folder: Folder,
    options: Options,
    notify: Rc<Undo>,
    permit: export::Permit,
    mut approved: conflicts::Replacements,
) {
    let cancel = gio::Cancellable::new();
    let dialog = progress(window, "Processing images…", &cancel);
    let stop = cancel.clone();
    let close = window.connect_close_request(move |_| {
        stop.cancel();
        glib::Propagation::Proceed
    });
    let stop = cancel.clone();
    let destroy = window.connect_destroy(move |_| stop.cancel());
    let hold = window.application().map(|app| app.hold());
    let owner = window.downgrade();
    dialog.present();
    glib::MainContext::default().spawn_local(async move {
        let (_permit, _hold) = (permit, hold);
        let total = paths.len();
        let (mut done, mut unsupported, mut existing) = (0, 0, 0);
        let mut failed = Vec::new();
        for (index, path) in paths.into_iter().enumerate() {
            if cancel.is_cancelled() {
                break;
            }
            dialog.set_body(&format!("File {} of {total}", index + 1));
            let filename = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let folder = folder.clone();
            let replacement = approved.remove(&path);
            let worker_cancel = cancel.clone();
            let job = gio::spawn_blocking(move || {
                let directory = folder.for_source(&path)?;
                processing::process(
                    &path,
                    directory,
                    options,
                    replacement.as_ref(),
                    &worker_cancel,
                )
            });
            match job.await {
                Ok(Ok(Outcome::Written)) => done += 1,
                Ok(Ok(Outcome::Unsupported)) => unsupported += 1,
                Ok(Ok(Outcome::Existing)) => existing += 1,
                _ if cancel.is_cancelled() => break,
                Ok(Err(error)) => failed.push(format!("{filename} — {error}")),
                Err(_) => failed.push(format!("{filename} — File worker failed")),
            }
        }
        let window = owner.upgrade();
        if let Some(window) = window.as_ref() {
            window.disconnect(close);
            window.disconnect(destroy);
        }
        let skipped = unsupported + existing;
        let cancelled = total - done - skipped - failed.len();
        dialog.close();
        let mut result = format!(
            "{done} {} · {skipped} skipped · {} failed",
            options.operation.suffix().replace('-', " "),
            failed.len()
        );
        if skipped != 0 {
            result.push_str(&format!(
                " · {unsupported} unsupported, {existing} already exist"
            ));
        }
        if cancelled != 0 {
            result.push_str(&format!(" · {cancelled} cancelled"));
        }
        if let Some(window) = window.filter(|window| window.is_visible()) {
            notify.notify(&result);
            if !failed.is_empty() {
                show_errors(&window, &result, &failed);
            }
        }
    });
}

fn show_errors(window: &adw::ApplicationWindow, summary: &str, errors: &[String]) {
    let dialog = adw::MessageDialog::new(
        Some(window),
        Some("Image Processing Results"),
        Some(summary),
    );
    dialog.set_destroy_with_parent(true);
    dialog.add_response("close", "Close");
    dialog.set_close_response("close");
    dialog.set_extra_child(Some(&details(&errors.join("\n"))));
    dialog.present();
}

fn details(text: &str) -> gtk::ScrolledWindow {
    let details = gtk::Label::builder()
        .label(text)
        .xalign(0.)
        .wrap(true)
        .selectable(true)
        .build();
    gtk::ScrolledWindow::builder()
        .min_content_height(100)
        .max_content_height(220)
        .propagate_natural_height(true)
        .child(&details)
        .build()
}
