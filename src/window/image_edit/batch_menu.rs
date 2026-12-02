//! Native context menu for operations on marked thumbnails.
use adw::prelude::*;
use gtk::{gdk, glib};

pub(super) fn install(window: &adw::ApplicationWindow, strip: &gtk::ScrolledWindow) {
    let menu = gtk::Popover::builder()
        .has_arrow(false)
        .accessible_role(gtk::AccessibleRole::Menu)
        .build();
    menu.set_widget_name("thumbnail-selection-menu");
    menu.add_css_class("menu");
    menu.set_parent(strip);
    let handle = {
        let menu = menu.downgrade();
        let owner = window.downgrade();
        move |x: f64, y: f64| {
            let (Some(menu), Some(window)) = (menu.upgrade(), owner.upgrade()) else {
                return false;
            };
            if !window
                .lookup_action("clear-thumbnail-selection")
                .is_some_and(|action| action.is_enabled())
            {
                return false;
            }
            if !menu.is_visible() {
                let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
                for (title, name) in crate::image_view::thumbnail_overlay::SELECTION_ACTIONS {
                    let row =
                        super::super::context_menu::rows::action_button(&window, title, name, None);
                    let popup = menu.downgrade();
                    row.connect_clicked(move |_| {
                        if let Some(menu) = popup.upgrade() {
                            menu.popdown();
                        }
                    });
                    content.append(&row);
                }
                menu.set_child(Some(&content));
            }
            menu.set_pointing_to(Some(&gdk::Rectangle::new(
                x.round() as i32,
                y.round() as i32,
                1,
                1,
            )));
            menu.popup();
            true
        }
    };
    let click = gtk::GestureClick::new();
    click.set_button(3);
    click.set_propagation_phase(gtk::PropagationPhase::Capture);
    let pointer = handle.clone();
    click.connect_pressed(move |gesture, _, x, y| {
        if pointer(x, y) {
            gesture.set_state(gtk::EventSequenceState::Claimed);
        }
    });
    strip.add_controller(click);
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let strip_ref = strip.downgrade();
    keys.connect_key_pressed(move |_, key, _, modifiers| {
        if (key == gdk::Key::Menu
            || key == gdk::Key::F10 && modifiers == gdk::ModifierType::SHIFT_MASK)
            && let Some(strip) = strip_ref.upgrade()
        {
            let center = strip
                .focus_child()
                .and_then(|child| child.compute_bounds(&strip))
                .map_or((f64::from(strip.width()) / 2., 0.), |bounds| {
                    (
                        f64::from(bounds.x() + bounds.width() * 0.5),
                        f64::from(bounds.y()),
                    )
                });
            if handle(center.0, center.1) {
                return glib::Propagation::Stop;
            }
        }
        glib::Propagation::Proceed
    });
    strip.add_controller(keys);
    let popup = menu.downgrade();
    strip.connect_unmap(move |_| {
        if let Some(menu) = popup.upgrade() {
            menu.popdown();
        }
    });
    let popup = menu.downgrade();
    strip.connect_destroy(move |_| {
        if let Some(menu) = popup.upgrade() {
            menu.unparent();
        }
    });
}
