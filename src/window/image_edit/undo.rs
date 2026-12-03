//! Window action for edit history and the contextual keyboard route.
use super::{ImageView, crop, session};
use adw::prelude::*;
use gtk::gio;

pub(super) const ACTION: &str = "undo-image-edit";

pub(in super::super) fn install(window: &adw::ApplicationWindow, view: &ImageView) {
    let action = gio::SimpleAction::new(ACTION, None);
    let player = view.clone();
    action.connect_activate(move |_, _| player.undo_edit());
    window.add_action(&action);
    let update = {
        let owner = window.downgrade();
        let action = action.downgrade();
        move || {
            let (Some(window), Some(action)) = (owner.upgrade(), action.upgrade()) else {
                return;
            };
            action.set_enabled(
                session::state(&window, "image-edit-can-undo")
                    && session::state(&window, "image-edit-ready")
                    && !session::state(&window, session::BUSY)
                    && !session::state(&window, "file-operation-busy")
                    && !crop::active(&window)
                    && !super::super::slideshow::active(&window)
                    && !window
                        .lookup_action("close-comparison")
                        .is_some_and(|action| action.is_enabled()),
            );
        }
    };
    for (name, property) in [
        ("image-edit-can-undo", "state"),
        ("image-edit-ready", "state"),
        (session::BUSY, "state"),
        ("file-operation-busy", "state"),
        ("slideshow", "state"),
        (crop::CANCEL, "enabled"),
        ("close-comparison", "enabled"),
    ] {
        if let Some(dependency) = window.lookup_action(name) {
            let update = update.clone();
            dependency.connect_notify_local(Some(property), move |_, _| update());
        }
    }
    update();
}

pub(in super::super) fn from_shortcut(window: &adw::ApplicationWindow) {
    if super::super::editing(window) {
        return;
    }
    if let Some(action) = window
        .lookup_action(ACTION)
        .filter(|action| action.is_enabled())
    {
        action.activate(None);
    } else if let Some(action) = window.lookup_action("undo") {
        action.activate(None);
    }
}
