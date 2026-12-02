//! Menus for the strip's compact control row. Reuse the window actions.
use gtk::{gio, prelude::*};

pub(crate) const SELECTION_ACTIONS: [(&str, &str); 2] = [
    ("Batch Convert…", "convert-selected-images"),
    ("Clear Selection", "clear-thumbnail-selection"),
];

fn selection_actions() -> gio::Menu {
    let menu = gio::Menu::new();
    for (title, name) in SELECTION_ACTIONS {
        menu.append(Some(title), Some(&format!("win.{name}")));
    }
    menu
}

pub(super) fn select_toggle() -> gtk::ToggleButton {
    gtk::ToggleButton::builder()
        .name("thumbnail-select-mode")
        .label("Select")
        .tooltip_text("Select multiple thumbnails (Ctrl+click also works)")
        .build()
}

pub(super) fn batch_button() -> gtk::Button {
    gtk::Button::builder()
        .name("thumbnail-batch-convert")
        .label("Batch Convert…")
        .tooltip_text("Convert the selected still images")
        .action_name("win.convert-selected-images")
        .visible(false)
        .build()
}

pub(super) fn sort_button() -> gtk::MenuButton {
    let menu = gio::Menu::new();
    for (id, label) in pivra::media_sort::Order::OPTIONS {
        let item = gio::MenuItem::new(Some(label), None);
        item.set_action_and_target_value(Some("win.media-sort"), Some(&id.to_variant()));
        menu.append_item(&item);
    }
    gtk::MenuButton::builder()
        .name("thumbnail-sort")
        .icon_name("view-sort-ascending-symbolic")
        .tooltip_text("Sort Thumbnails")
        .menu_model(&menu)
        .build()
}

pub(super) fn selection_button(count: &gtk::Label) -> gtk::MenuButton {
    let button = gtk::MenuButton::builder()
        .name("thumbnail-selection-actions")
        .icon_name("selection-mode-symbolic")
        .tooltip_text("Actions for Marked Thumbnails")
        .menu_model(&selection_actions())
        .build();
    button.add_css_class("pivra-thumbnail-marked");
    count
        .bind_property("visible", &button, "visible")
        .sync_create()
        .build();
    button
}
