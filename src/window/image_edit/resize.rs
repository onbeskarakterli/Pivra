//! Native size controls for applying a non-destructive edit or exporting a PNG.

use super::super::{ImageView, undo::Undo};
use adw::prelude::*;
use gtk::gio;
use pivra::image_edit::export::{self, Size};
use std::{cell::Cell, rc::Rc};

pub(super) const ACTION: &str = "resize-image";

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
        let (w, h) = edit.size((texture.width(), texture.height()));
        let original = Size(w, h);
        let source_supported = Size(texture.width(), texture.height()).valid();
        let dialog = adw::MessageDialog::new(
            Some(&window),
            Some("Resize Image"),
            Some(&format!("Original size · {w} × {h} px")),
        );
        dialog.set_destroy_with_parent(true);
        dialog.add_responses(&[
            ("cancel", "Cancel"),
            ("export", "Export PNG"),
            ("apply", "Apply"),
        ]);
        dialog.set_close_response("cancel");
        dialog.set_default_response(Some("apply"));
        dialog.set_response_appearance("apply", adw::ResponseAppearance::Suggested);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let width = gtk::SpinButton::with_range(1., f64::from(export::MAX_EDGE), 1.);
        width.set_widget_name("resize-width");
        let height = gtk::SpinButton::with_range(1., f64::from(export::MAX_EDGE), 1.);
        height.set_widget_name("resize-height");
        let percent = gtk::SpinButton::with_range(1., 3200., 1.);
        percent.set_widget_name("resize-percent");
        let lock = gtk::CheckButton::with_label("Lock aspect ratio");
        lock.set_active(true);
        for (label, field) in [
            ("Width (px)", &width),
            ("Height (px)", &height),
            ("Scale (%)", &percent),
        ] {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            let label = gtk::Label::new(Some(label));
            label.set_hexpand(true);
            label.set_xalign(0.);
            row.append(&label);
            row.append(field);
            content.append(&row);
        }
        content.append(&lock);
        let reset = gtk::Button::with_label("Reset Dimensions");
        content.append(&reset);
        let estimate = gtk::Label::new(None);
        content.append(&estimate);
        dialog.set_extra_child(Some(&content));
        let busy = Rc::new(Cell::new(false));
        width.set_value(f64::from(w));
        height.set_value(f64::from(h));
        percent.set_value(100.);
        let update = Rc::new({
            let (width, height, percent, lock) = (
                width.downgrade(),
                height.downgrade(),
                percent.downgrade(),
                lock.downgrade(),
            );
            let (dialog, estimate) = (dialog.downgrade(), estimate.downgrade());
            move |field| {
                let (
                    Some(width),
                    Some(height),
                    Some(percent),
                    Some(lock),
                    Some(dialog),
                    Some(estimate),
                ) = (
                    width.upgrade(),
                    height.upgrade(),
                    percent.upgrade(),
                    lock.upgrade(),
                    dialog.upgrade(),
                    estimate.upgrade(),
                )
                else {
                    return;
                };
                if busy.replace(true) {
                    return;
                }
                let size = match field {
                    0 if lock.is_active() => original.by_width(width.value_as_int()),
                    1 if lock.is_active() => original.by_height(height.value_as_int()),
                    2 => original.scale(percent.value()),
                    3 => original,
                    _ => Size(width.value_as_int(), height.value_as_int()),
                };
                width.set_value(f64::from(size.0));
                height.set_value(f64::from(size.1));
                if field != 2 {
                    percent.set_value(f64::from(size.0) * 100. / f64::from(original.0));
                }
                let valid = source_supported && size.valid();
                dialog.set_response_enabled("export", valid);
                dialog.set_response_enabled(
                    "apply",
                    valid && (size.0, size.1) != (original.0, original.1),
                );
                estimate.set_text(&if valid {
                    format!("Output · {} × {} px", size.0, size.1)
                } else {
                    "Image editing is limited to 24 MP and 32768 pixels per edge".into()
                });
                busy.set(false);
            }
        });
        for (index, field) in [&width, &height, &percent].into_iter().enumerate() {
            let update = update.clone();
            field.connect_value_changed(move |_| update(index));
        }
        let reset_size = update.clone();
        reset.connect_clicked(move |_| reset_size(3));
        lock.connect_toggled(move |_| update(0));
        lock.emit_by_name::<()>("toggled", &[]);
        let input = std::cell::RefCell::new(Some((source, texture, edit)));
        let parent = window.downgrade();
        let notify = undo.clone();
        let revision = view.edit_revision();
        let view = view.clone();
        dialog.connect_response(None, move |_, response| {
            let Some((source, texture, edit)) = input.borrow_mut().take() else {
                return;
            };
            let size = Size(width.value_as_int(), height.value_as_int());
            if !source_supported || !size.valid() || view.edit_revision() != revision {
                return;
            }
            if response == "apply" && (size.0, size.1) != (original.0, original.1) {
                view.resize_image(size);
            } else if response == "export"
                && let Some(parent) = parent.upgrade()
            {
                super::save::choose(
                    &parent,
                    source,
                    texture,
                    edit,
                    size,
                    export::Format::Png,
                    notify.clone(),
                );
            }
        });
        dialog.present();
    });
    window.add_action(&action);
}
