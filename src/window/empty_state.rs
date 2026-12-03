//! Empty-window entry point; file choosing stays in win.choose-media.
use adw::prelude::*;
use gtk::gio;

pub(super) fn install(
    window: &adw::ApplicationWindow,
    viewport: &gtk::Box,
    viewer: &gtk::Box,
    controls: &gtk::Box,
    favorites: (gtk::CheckButton, gtk::Box),
) {
    let button = gtk::Button::with_label("Open File");
    button.set_widget_name("open-file-button");
    button.set_action_name(Some("win.choose-media"));
    button.set_halign(gtk::Align::Center);
    button.add_css_class("suggested-action");
    button.add_css_class("pill");
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.append(&button);
    let places = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    places.set_widget_name("empty-media-places");
    for (preference, panel) in [super::recent_media::install(window), favorites] {
        let column = gtk::Box::new(gtk::Orientation::Vertical, 6);
        column.set_valign(gtk::Align::Start);
        column.append(&preference);
        column.append(&panel);
        let clamp = adw::Clamp::builder()
            .maximum_size(480)
            .tightening_threshold(380)
            .child(&column)
            .hexpand(true)
            .build();
        places.append(&clamp);
    }
    let resize = {
        let weak = places.downgrade();
        move |width| {
            if let Some(places) = weak.upgrade() {
                let narrow = width < 720;
                places.set_orientation(if narrow {
                    gtk::Orientation::Vertical
                } else {
                    gtk::Orientation::Horizontal
                });
                places.set_homogeneous(!narrow);
            }
        }
    };
    resize(window.default_width());
    window.connect_realize(move |window| {
        if let Some(surface) = window.surface() {
            let update = resize.clone();
            surface.connect_layout(move |_, width, _| update(width));
        }
    });
    let places_clamp = adw::Clamp::builder()
        .maximum_size(976)
        .tightening_threshold(860)
        .child(&places)
        .build();
    content.append(&places_clamp);
    let page = adw::StatusPage::builder()
        .icon_name("folder-open-symbolic")
        .title("Open a photo or video to get started")
        .child(&content)
        .hexpand(true)
        .vexpand(true)
        .build();
    let folder = gio::SimpleAction::new_stateful("empty-folder", None, &"".to_variant());
    folder.set_enabled(false);
    let status = page.downgrade();
    folder.connect_notify_local(Some("state"), move |action, _| {
        if let Some(page) = status.upgrade() {
            let state = action.state();
            let path = state
                .as_ref()
                .and_then(|state| state.str())
                .unwrap_or_default();
            page.set_title(if path.is_empty() {
                "Open a photo or video to get started"
            } else {
                "No supported media"
            });
            page.set_description((!path.is_empty()).then_some(path));
        }
    });
    window.add_action(&folder);
    let version = gtk::Label::builder()
        .label(env!("CARGO_PKG_VERSION"))
        .css_classes(["caption", "dim-label"])
        .halign(gtk::Align::Center)
        .valign(gtk::Align::End)
        .margin_bottom(12)
        .can_target(false)
        .build();
    let empty = gtk::Overlay::builder()
        .child(&page)
        .hexpand(true)
        .vexpand(true)
        .build();
    empty.set_widget_name("empty-media-state");
    empty.add_overlay(&version);
    empty.set_measure_overlay(&version, false);
    viewer.set_visible(false);
    viewport.append(&empty);

    // Read-only presentation state, set from the existing catalog/title update.
    // The empty page never owns another viewer, catalog or chooser callback.
    let present = gio::SimpleAction::new_stateful("media-present", None, &false.to_variant());
    present.set_enabled(false);
    let viewer = viewer.downgrade();
    let controls = controls.downgrade();
    let empty = empty.downgrade();
    present.connect_notify_local(Some("state"), move |action, _| {
        let has_media = action
            .state()
            .and_then(|v| v.get::<bool>())
            .unwrap_or(false);
        if let Some(viewer) = viewer.upgrade() {
            viewer.set_visible(has_media);
        }
        if let Some(empty) = empty.upgrade() {
            empty.set_visible(!has_media);
        }
        if let Some(controls) = controls.upgrade() {
            controls.set_visible(has_media);
        }
    });
    window.add_action(&present);
}

pub(super) fn show_folder(window: &adw::ApplicationWindow, path: &str) {
    if let Some(action) = window
        .lookup_action("empty-folder")
        .and_downcast::<gio::SimpleAction>()
    {
        action.set_state(&path.to_variant());
    }
}

pub(super) fn update(window: &adw::ApplicationWindow, has_media: bool) {
    if has_media {
        show_folder(window, "");
    }

    if let Some(action) = window
        .lookup_action("media-present")
        .and_downcast::<gio::SimpleAction>()
    {
        action.set_state(&has_media.to_variant());
    }
}
