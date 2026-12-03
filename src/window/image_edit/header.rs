//! Compact access to the existing still-image editing actions.
use adw::prelude::*;
use gtk::gio;

const OPERATIONS: [(&str, &str, &str, &str); 7] = [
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
    (
        "image-x-generic-symbolic",
        "Convert Image…",
        super::CONVERT,
        "",
    ),
];

pub(in super::super) fn install(window: &adw::ApplicationWindow) -> (gtk::Box, gtk::Box) {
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
        if action == super::CONVERT {
            button.set_widget_name("convert-image-button");
        }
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
    let saving = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    saving.set_widget_name("image-save-controls");
    let undo = gtk::Button::from_icon_name("edit-undo-symbolic");
    undo.set_widget_name("undo-image-edit-button");
    undo.set_action_name(Some("win.undo-image-edit"));
    undo.set_tooltip_text(Some("Undo Image Edit"));
    saving.append(&undo);
    let save = gtk::Button::from_icon_name("document-save-symbolic");
    save.set_widget_name("save-image-button");
    save.set_action_name(Some("win.save-image"));
    save.set_tooltip_text(Some("Save Image"));
    saving.append(&save);
    let save_as_button = gtk::Button::from_icon_name("document-save-as-symbolic");
    save_as_button.set_widget_name("save-image-as-button");
    save_as_button.set_action_name(Some("win.save-image-as"));
    save_as_button.set_tooltip_text(Some("Save As…"));
    saving.append(&save_as_button);
    for property in ["visible", "sensitive"] {
        group
            .bind_property(property, &saving, property)
            .sync_create()
            .build();
    }
    let files = gio::Menu::new();
    let save_as = gio::Menu::new();
    menu.append_section(None, &save_as);
    files.append_section(None, &save_as);
    let dirty = window
        .lookup_action(super::session::DIRTY)
        .expect("image edit state");
    let button = save_as_button.downgrade();
    let update_save_as = move |dirty: &gio::Action| {
        let edited = dirty.state().and_then(|state| state.get::<bool>()) == Some(true);
        if let Some(button) = button.upgrade() {
            button.set_visible(edited);
        }
        if edited && save_as.n_items() == 0 {
            save_as.append(Some("Save As…"), Some("win.save-image-as"));
        } else if !edited && save_as.n_items() != 0 {
            save_as.remove_all();
        }
    };
    update_save_as(&dirty);
    dirty.connect_notify_local(Some("state"), move |dirty, _| update_save_as(dirty));
    files.append(Some("Discard Changes"), Some("win.discard-image-edits"));
    let file_menu = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .tooltip_text("Image File Actions")
        .name("image-file-actions")
        .menu_model(&files)
        .build();
    group.append(&file_menu);
    let narrow = {
        let buttons = buttons.downgrade();
        let compact = compact.downgrade();
        let breakpoint = std::cell::Cell::new(890);
        move |width| {
            if let (Some(buttons), Some(compact)) = (buttons.upgrade(), compact.upgrade()) {
                // A window manager can clamp a shrink to the wide header's
                // minimum before reporting the new width. Collapse at that
                // measured limit as well as at the usual compact breakpoint.
                if buttons.is_visible()
                    && let Some(header) = buttons.ancestor(adw::HeaderBar::static_type())
                {
                    let minimum = header.measure(gtk::Orientation::Horizontal, -1).0;
                    breakpoint.set(890.max(minimum.saturating_add(1)));
                }
                let narrow = width < breakpoint.get();
                buttons.set_visible(!narrow);
                compact.set_visible(narrow);
            }
        }
    };
    narrow(window.default_width());
    window.connect_realize(move |window| {
        if let Some(surface) = window.surface() {
            let update = narrow.clone();
            let owner = window.downgrade();
            surface.connect_layout(move |_, _, _| {
                let update = update.clone();
                let owner = owner.clone();
                gtk::glib::idle_add_local_once(move || {
                    if let Some(window) = owner.upgrade() {
                        update(window.width());
                    }
                });
            });
        }
    });
    let update = {
        let group = group.downgrade();
        let window = window.downgrade();
        move || {
            let (Some(group), Some(window)) = (group.upgrade(), window.upgrade()) else {
                return;
            };
            let supported = super::session::state(&window, "image-edit-supported");
            group.set_visible(supported && !super::super::slideshow::active(&window));
            group.set_sensitive(
                !super::session::state(&window, "file-operation-busy")
                    && !super::session::state(&window, super::session::BUSY)
                    && !super::crop::active(&window)
                    && !window
                        .lookup_action("close-comparison")
                        .is_some_and(|action| action.is_enabled()),
            );
        }
    };
    for (name, property) in [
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
    (group, saving)
}

pub(super) fn install_state(window: &adw::ApplicationWindow) {
    for name in [
        "image-edit-ready",
        "image-edit-supported",
        "image-edit-can-undo",
    ] {
        let action = gio::SimpleAction::new_stateful(name, None, &false.to_variant());
        action.set_enabled(false);
        window.add_action(&action);
    }
}
