//! Compact access to the existing still-image editing actions.
use adw::prelude::*;
use gtk::gio;

const OPERATIONS: [(&str, &str, &str, &str); 6] = [
    (
        "object-rotate-right-symbolic",
        "Rotate Clockwise",
        super::TRANSFORM,
        "clockwise",
    ),
    (
        "object-rotate-left-symbolic",
        "Rotate Counterclockwise",
        super::TRANSFORM,
        "counterclockwise",
    ),
    (
        "object-flip-horizontal-symbolic",
        "Flip Horizontally",
        super::TRANSFORM,
        "horizontal",
    ),
    (
        "object-flip-vertical-symbolic",
        "Flip Vertically",
        super::TRANSFORM,
        "vertical",
    ),
    ("edit-cut-symbolic", "Crop Image", super::CROP, ""),
    ("zoom-fit-best-symbolic", "Resize Image…", super::RESIZE, ""),
];

pub(in super::super) fn install(window: &adw::ApplicationWindow) -> gtk::Box {
    let group = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    group.set_widget_name("image-edit-header");
    group.set_visible(false);
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    buttons.set_widget_name("image-edit-buttons");
    buttons.add_css_class("linked");
    let menu = gio::Menu::new();
    for (icon, label, action, target) in OPERATIONS {
        let detailed_name = format!("win.{action}");
        let button = gtk::Button::from_icon_name(icon);
        button.set_tooltip_text(Some(label));
        let target = (!target.is_empty()).then(|| target.to_variant());
        button.set_action_target_value(target.as_ref());
        button.set_action_name(Some(&detailed_name));
        buttons.append(&button);
        let entry = gio::MenuItem::new(Some(label), None);
        entry.set_action_and_target_value(Some(&detailed_name), target.as_ref());
        menu.append_item(&entry);
    }
    let compact = gtk::MenuButton::builder()
        .icon_name("document-edit-symbolic")
        .tooltip_text("Edit Image")
        .menu_model(&menu)
        .build();
    group.append(&buttons);
    group.append(&compact);
    let save = gtk::Button::from_icon_name("document-save-symbolic");
    save.set_action_name(Some("win.save-image"));
    save.set_tooltip_text(Some("Save Image"));
    group.append(&save);
    let files = gio::Menu::new();
    files.append(Some("Save As…"), Some("win.save-image-as"));
    files.append(Some("Convert Image…"), Some("win.convert-image"));
    files.append(Some("Export Image…"), Some("win.export-image"));
    files.append(Some("Discard Changes"), Some("win.discard-image-edits"));
    let file_menu = gtk::MenuButton::builder()
        .icon_name("document-save-as-symbolic")
        .tooltip_text("Save As, Convert or Export Image")
        .name("image-file-actions")
        .menu_model(&files)
        .build();
    group.append(&file_menu);
    let narrow = {
        let buttons = buttons.downgrade();
        let compact = compact.downgrade();
        move |width| {
            if let (Some(buttons), Some(compact)) = (buttons.upgrade(), compact.upgrade()) {
                let narrow = width < 890;
                buttons.set_visible(!narrow);
                compact.set_visible(narrow);
            }
        }
    };
    narrow(window.default_width());
    window.connect_realize(move |window| {
        if let Some(surface) = window.surface() {
            let update = narrow.clone();
            surface.connect_layout(move |_, width, _| update(width));
        }
    });
    let update = {
        let group = group.downgrade();
        let window = window.downgrade();
        move || {
            let (Some(group), Some(window)) = (group.upgrade(), window.upgrade()) else {
                return;
            };
            let ready = super::session::state(&window, "image-edit-ready");
            let supported = super::session::state(&window, "image-edit-supported");
            group.set_visible(supported && !super::super::slideshow::active(&window));
            group.set_sensitive(
                ready
                    && !super::session::state(&window, "file-operation-busy")
                    && !super::session::state(&window, super::session::BUSY)
                    && !super::crop::active(&window)
                    && !window
                        .lookup_action("close-comparison")
                        .is_some_and(|action| action.is_enabled()),
            );
        }
    };
    for (name, property) in [
        ("image-edit-ready", "state"),
        ("image-edit-supported", "state"),
        (super::session::BUSY, "state"),
        ("file-operation-busy", "state"),
        ("slideshow", "state"),
        ("cancel-image-crop", "enabled"),
        ("close-comparison", "enabled"),
    ] {
        if let Some(action) = window.lookup_action(name) {
            let update = update.clone();
            action.connect_notify_local(Some(property), move |_, _| update());
        }
    }
    update();
    group
}

pub(super) fn install_state(window: &adw::ApplicationWindow) {
    for name in ["image-edit-ready", "image-edit-supported"] {
        let action = gio::SimpleAction::new_stateful(name, None, &false.to_variant());
        action.set_enabled(false);
        window.add_action(&action);
    }
}
