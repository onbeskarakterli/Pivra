//! Native context menu for operations on marked thumbnails.
use adw::prelude::*;
use gtk::{gdk, gio, glib};

pub(super) fn install(window: &adw::ApplicationWindow, strip: &gtk::ScrolledWindow) {
    let model = gio::Menu::new();
    model.append(Some("Batch Convert…"), Some("win.convert-selected-images"));
    model.append(
        Some("Clear Selection"),
        Some("win.clear-thumbnail-selection"),
    );
    let menu = gtk::PopoverMenu::from_model(Some(&model));
    menu.set_widget_name("thumbnail-selection-menu");
    menu.set_has_arrow(false);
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
