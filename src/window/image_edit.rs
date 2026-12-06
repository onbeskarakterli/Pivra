//! Window actions for non-destructive still-image edits.

use super::ImageView;
use adw::prelude::*;
use gtk::{gdk, gio};
use pivra::image_edit::Operation;

#[path = "image_edit/batch.rs"]
mod batch;
#[path = "image_edit/batch_menu.rs"]
pub(super) mod batch_menu;
#[path = "image_edit/crop.rs"]
mod crop;

#[path = "image_edit/destination.rs"]
mod destination;
#[path = "image_edit/header.rs"]
mod header;
pub(super) use header::install as header_controls;
#[path = "image_edit/resize.rs"]
mod resize;
#[path = "image_edit/save.rs"]
mod save;
#[path = "image_edit/session.rs"]
pub(super) mod session;
#[path = "image_edit/undo.rs"]
mod undo;
pub(super) use undo::{from_shortcut as undo_from_shortcut, install as install_undo};
pub(super) const CROP: &str = crop::OPEN;
pub(super) const RESIZE: &str = resize::ACTION;
pub(super) const CONVERT: &str = save::CONVERT;
pub(super) const SAVE: &str = save::SAVE;
pub(super) const SAVE_AS: &str = save::SAVE_AS;
pub(super) const DISCARD: &str = save::DISCARD;

pub(super) const TRANSFORM: &str = "transform-image";
pub(super) const OPTIONS: [(&str, &str); 5] = [
    ("clockwise", "Rotate Clockwise"),
    ("counterclockwise", "Rotate Counterclockwise"),
    ("horizontal", "Flip Horizontally"),
    ("vertical", "Flip Vertically"),
    ("reset", "Reset Transformations"),
];

fn editable_source(
    view: &ImageView,
    notify: &super::undo::Undo,
) -> Option<(gdk::Texture, pivra::image_edit::Edit)> {
    let (texture, edit) = view.edit_source()?;
    if !pivra::image_edit::export::Size(texture.width(), texture.height()).valid() {
        notify.notify("This image is too large to edit or export. The source limit is 24 MP and 32768 pixels per edge.");
        return None;
    }
    Some((texture, edit))
}

fn source(
    window: &adw::ApplicationWindow,
    view: &ImageView,
    notify: &super::undo::Undo,
) -> Option<(std::path::PathBuf, gdk::Texture, pivra::image_edit::Edit)> {
    let state = window.lookup_action("context-media")?.state()?;
    let path = gio::File::for_uri(state.str()?).path()?;
    let (texture, edit) = editable_source(view, notify)?;
    Some((path, texture, edit))
}

pub(super) fn install(
    window: &adw::ApplicationWindow,
    view: &ImageView,
    undo: &std::rc::Rc<super::undo::Undo>,
    title: &adw::WindowTitle,
    context: std::rc::Rc<std::cell::RefCell<super::FileContext>>,
) {
    header::install_state(window);
    session::install(window, view, undo, title, context);
    batch::install(window, view, undo);
    batch_menu::install(window, view);
    crop::install(window, view, undo);
    resize::install(window, view, undo);
    save::install(window, view, undo);
    let action = gio::SimpleAction::new(TRANSFORM, Some(gtk::glib::VariantTy::STRING));
    let weak = window.downgrade();
    let view = view.clone();
    let notify = undo.clone();
    action.connect_activate(move |_, target| {
        if weak.upgrade().is_none_or(|window| {
            super::slideshow::active(&window)
                || crop::active(&window)
                || session::state(&window, session::BUSY)
        }) {
            return;
        }
        let op = match target.and_then(|value| value.str()) {
            Some("clockwise") => Operation::Clockwise,
            Some("counterclockwise") => Operation::Counterclockwise,
            Some("horizontal") => Operation::Horizontal,
            Some("vertical") => Operation::Vertical,
            Some("reset") => Operation::Reset,
            _ => return,
        };
        if editable_source(&view, &notify).is_some() {
            view.edit_image(op);
        }
    });
    window.add_action(&action);
}

pub(super) fn cancel_crop_key(window: &adw::ApplicationWindow, key: gdk::Key) -> bool {
    if key == gdk::Key::Escape && crop::active(window) {
        crop::close(window);
        return true;
    }
    false
}

pub(super) fn handle_key(
    window: &adw::ApplicationWindow,
    view: &ImageView,
    key: gdk::Key,
    modifiers: gdk::ModifierType,
) -> bool {
    let relevant = modifiers
        & (gdk::ModifierType::SHIFT_MASK
            | gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::SUPER_MASK
            | gdk::ModifierType::META_MASK
            | gdk::ModifierType::HYPER_MASK);
    if key.to_lower() == gdk::Key::s && relevant.contains(gdk::ModifierType::CONTROL_MASK) {
        let action = match relevant - gdk::ModifierType::CONTROL_MASK {
            state if state.is_empty() => SAVE,
            gdk::ModifierType::SHIFT_MASK => SAVE_AS,
            _ => return false,
        };
        if let Some(action) = window
            .lookup_action(action)
            .filter(|action| action.is_enabled())
        {
            action.activate(None);
            return true;
        }
        return false;
    }
    if key.to_lower() != gdk::Key::r
        || (!relevant.is_empty() && relevant != gdk::ModifierType::SHIFT_MASK)
        || crop::active(window)
        || !view.can_edit_image()
    {
        return false;
    }
    let direction = if relevant.is_empty() {
        "clockwise"
    } else {
        "counterclockwise"
    };
    gio::prelude::ActionGroupExt::activate_action(window, TRANSFORM, Some(&direction.to_variant()));
    true
}
