//! Empty-window entry point; file choosing stays in win.choose-media.
use adw::prelude::*;
use gtk::gio;

pub(super) fn install(
    window: &adw::ApplicationWindow,
    viewport: &gtk::Box,
    viewer: &gtk::Box,
    controls: &gtk::Box,
    favorites: (gtk::CheckButton, gtk::Stack),
) {
    let button = gtk::Button::with_label("Open File");
    button.set_widget_name("open-file-button");
    button.set_action_name(Some("win.choose-media"));
    button.set_halign(gtk::Align::Center);
    button.add_css_class("suggested-action");
    button.add_css_class("pill");
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.append(&button);
    let preferences = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    preferences.set_widget_name("empty-media-preferences");
    preferences.set_halign(gtk::Align::Center);
    content.append(&preferences);
    let places = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    places.set_widget_name("empty-media-places");
    let places_clamp = adw::Clamp::builder().child(&places).build();
    let (record, recent) = super::recent_media::install(window);
    let (show, favorites) = favorites;
    let panels = [
        (record, recent.upcast::<gtk::Widget>()),
        (show, favorites.upcast()),
    ];
    for (preference, panel) in &panels {
        preferences.append(preference);
        let clamp = adw::Clamp::builder()
            .maximum_size(480)
            .tightening_threshold(380)
            .child(panel)
            .valign(gtk::Align::Start)
            .hexpand(true)
            .build();
        panel
            .bind_property("visible", &clamp, "visible")
            .sync_create()
            .build();
        places.append(&clamp);
    }
    let resize = {
        let places = places.downgrade();
        let clamp = places_clamp.downgrade();
        let window = window.downgrade();
        let panels = panels.map(|(_, panel)| panel.downgrade());
        move || {
            let (Some(places), Some(clamp), Some(window)) =
                (places.upgrade(), clamp.upgrade(), window.upgrade())
            else {
                return;
            };
            let count = panels
                .iter()
                .filter(|panel| panel.upgrade().is_some_and(|p| p.get_visible()))
                .count();
            let width = window
                .surface()
                .map_or_else(|| window.default_width(), |surface| surface.width());
            let side_by_side = count == 2 && width >= 720;
            places.set_orientation(if side_by_side {
                gtk::Orientation::Horizontal
            } else {
                gtk::Orientation::Vertical
            });
            places.set_homogeneous(side_by_side);
            clamp.set_maximum_size(if side_by_side { 976 } else { 480 });
            clamp.set_tightening_threshold(if side_by_side { 860 } else { 380 });
            clamp.set_visible(count != 0);
        }
    };
    for panel in [places.first_child(), places.last_child()]
        .into_iter()
        .flatten()
    {
        let resize = resize.clone();
        panel.connect_visible_notify(move |_| resize());
    }
    resize();
    window.connect_realize(move |window| {
        if let Some(surface) = window.surface() {
            let resize = resize.clone();
            surface.connect_layout(move |_, _, _| resize());
        }
    });
    content.append(&places_clamp);
    let page = adw::StatusPage::builder()
        .icon_name("folder-open-symbolic")
        .title("Open a photo or video to get started")
        .child(&content)
        .hexpand(true)
        .vexpand(true)
        .build();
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

pub(super) fn update(window: &adw::ApplicationWindow, has_media: bool) {
    if let Some(action) = window
        .lookup_action("media-present")
        .and_downcast::<gio::SimpleAction>()
    {
        action.set_state(&has_media.to_variant());
    }
}
