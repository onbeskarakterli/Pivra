//! Guard window-local selection changes while an edited photo has unsaved work.
use super::{ImageView, save};
use crate::window::{FileContext, undo::Undo};
use adw::prelude::*;
use gtk::{gio, glib};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const LEAVE: &str = "request-leave-edited-image";
pub(in super::super) const CLOSE: &str = "close";
pub(in super::super) const DIRTY: &str = "image-edit-dirty";
pub(in super::super) const BUSY: &str = "image-save-busy";

pub(super) fn set(window: &adw::ApplicationWindow, name: &str, value: bool) {
    if let Some(action) = window
        .lookup_action(name)
        .and_downcast::<gio::SimpleAction>()
    {
        action.set_state(&value.to_variant());
    }
}

pub(in super::super) fn state(window: &adw::ApplicationWindow, name: &str) -> bool {
    window
        .lookup_action(name)
        .and_then(|action| action.state())
        .and_then(|state| state.get::<bool>())
        .unwrap_or(false)
}

pub(in super::super) fn guard(
    window: &adw::ApplicationWindow,
    action: &str,
    target: Option<&glib::Variant>,
) -> bool {
    if state(window, BUSY) {
        return true;
    }
    if !state(window, DIRTY) {
        return false;
    }
    if let Some(leave) = window.lookup_action(LEAVE) {
        leave.activate(Some(
            &(action, target.cloned().into_iter().collect::<Vec<_>>()).to_variant(),
        ));
    }
    true
}

pub(in super::super) fn before_close(window: &adw::ApplicationWindow) {
    // Connect ahead of window/view cleanup so Cancel cannot retire the viewer.
    window.connect_close_request(|window| {
        if guard(window, CLOSE, None) {
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
}

pub(super) fn install(
    window: &adw::ApplicationWindow,
    view: &ImageView,
    undo: &Rc<Undo>,
    title: &adw::WindowTitle,
    context: Rc<RefCell<FileContext>>,
) {
    for name in [DIRTY, BUSY] {
        let action = gio::SimpleAction::new_stateful(name, None, &false.to_variant());
        action.set_enabled(false);
        window.add_action(&action);
    }

    let owner = window.downgrade();
    let title = title.downgrade();
    window
        .lookup_action(DIRTY)
        .unwrap()
        .connect_notify_local(Some("state"), move |_, _| {
            let (Some(window), Some(title)) = (owner.upgrade(), title.upgrade()) else {
                return;
            };
            let apply = {
                let context = context.clone();
                move || {
                    if let Ok(context) = context.try_borrow() {
                        super::super::update_title_text(&window, &title, &context);
                        true
                    } else {
                        false
                    }
                }
            };
            if !apply() {
                glib::idle_add_local_once(move || {
                    apply();
                });
            }
        });

    let leave = gio::SimpleAction::new(
        LEAVE,
        Some(<(String, Vec<glib::Variant>)>::static_variant_type().as_ref()),
    );
    let owner = window.downgrade();
    let view = view.clone();
    let undo = undo.clone();
    let showing = Rc::new(Cell::new(false));
    leave.connect_activate(move |_, value| {
        let (Some(window), Some((action, target))) = (
            owner.upgrade(),
            value.and_then(|v| v.get::<(String, Vec<glib::Variant>)>()),
        ) else {
            return;
        };
        if showing.replace(true) {
            return;
        }
        let dialog = adw::MessageDialog::new(
            Some(&window),
            Some("Unsaved Changes"),
            Some("Do you want to save your changes before leaving this image?"),
        );
        dialog.set_widget_name("unsaved-image-changes");
        dialog.set_destroy_with_parent(true);
        dialog.add_responses(&[
            ("cancel", "Cancel"),
            ("discard", "Discard Changes"),
            ("save-as", "Save As…"),
            ("save", "Save"),
        ]);
        dialog.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        dialog.set_close_response("cancel");
        dialog.set_default_response(Some("cancel"));
        let owner = owner.clone();
        let reply = RefCell::new(Some((action, target)));
        let (showing, view, undo) = (showing.clone(), view.clone(), undo.clone());
        dialog.connect_response(None, move |_, response| {
            let Some((action, target)) = reply.borrow_mut().take() else {
                return;
            };
            showing.set(false);
            let Some(window) = owner.upgrade() else {
                return;
            };
            let owner = owner.clone();
            let resume = move |success| {
                if success {
                    // Dispatch only once the decision dialog is out of the way.
                    glib::idle_add_local_once(move || {
                        if let Some(window) = owner.upgrade().filter(|w| w.is_visible())
                            && !state(&window, DIRTY)
                        {
                            if action == CLOSE {
                                window.close();
                            } else if let Some(action) = window.lookup_action(&action) {
                                action.activate(target.first());
                            }
                        }
                    });
                }
            };
            match response {
                "save" | "save-as" => {
                    super::crop::close(&window);
                    save::request(
                        &window,
                        &view,
                        undo.clone(),
                        if response == "save" {
                            save::Kind::Save
                        } else {
                            save::Kind::SaveAs
                        },
                        Box::new(resume),
                    );
                }
                "discard" => {
                    super::crop::close(&window);
                    view.discard_edits();
                    resume(true);
                }
                _ => {}
            }
        });
        dialog.present();
    });
    window.add_action(&leave);
}
