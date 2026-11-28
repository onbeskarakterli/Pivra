//! Production GTK crop and orientation actions over controlled decoder data.

use super::*;

pub(super) fn run(app: &adw::Application) {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("photo.png");
    let other = folder.path().join("other.png");
    let original = b"controlled image source";
    std::fs::write(&source, original).unwrap();
    std::fs::write(&other, original).unwrap();
    let file = input::OpenedFile::from_file(&gio::File::for_path(&source)).unwrap();
    window::build(app, &Default::default(), Some(file));
    let owner = app
        .active_window()
        .and_downcast::<adw::ApplicationWindow>()
        .unwrap();
    let named = |name: &str| {
        widgets(owner.upcast_ref())
            .into_iter()
            .find(|w| w.widget_name() == name)
            .unwrap()
    };
    let layer = named("image-crop-overlay");
    let image = layer
        .parent()
        .and_downcast::<gtk::Overlay>()
        .unwrap()
        .child()
        .and_downcast::<gtk::Picture>()
        .unwrap();
    let size = || {
        image
            .paintable()
            .map(|p| (p.intrinsic_width(), p.intrinsic_height()))
    };
    let action = |name: &str| owner.lookup_action(name).unwrap();
    wait("source image shown", || {
        owner.is_active() && size() == Some((64, 32))
    });
    development_features::native_key("r");
    wait("R rotates image", || size() == Some((32, 64)));
    development_features::native_key("shift+r");
    wait("Shift+R reverses rotation", || size() == Some((64, 32)));

    action("crop-image").activate(None);
    assert!(layer.is_visible());
    named("crop-aspect")
        .downcast::<gtk::DropDown>()
        .unwrap()
        .set_selected(2);
    assert_eq!(
        named("crop-dimensions")
            .downcast::<gtk::Label>()
            .unwrap()
            .text(),
        "32 × 32 px"
    );
    development_features::native_key("Escape");
    wait("Escape cancels crop", || !layer.is_visible());
    assert_eq!(size(), Some((64, 32)));

    action("transform-image").activate(Some(&"clockwise".to_variant()));
    action("crop-image").activate(None);
    named("crop-aspect")
        .downcast::<gtk::DropDown>()
        .unwrap()
        .set_selected(2);
    named("crop-apply")
        .downcast::<gtk::Button>()
        .unwrap()
        .emit_clicked();
    assert_eq!(size(), Some((32, 32)));
    assert!(!layer.is_visible());
    assert_eq!(std::fs::read(&source).unwrap(), original);
    development_features::open_uri(&owner, &other);
    wait("navigation resets temporary crop", || {
        size() == Some((64, 32))
    });
    action("resize-image").activate(None);
    let dialog = gtk::Window::list_toplevels()
        .iter()
        .filter_map(|w| w.downcast_ref::<adw::MessageDialog>())
        .find(|dialog| dialog.is_visible())
        .cloned()
        .unwrap();
    let spin = |name: &str| {
        widgets(dialog.upcast_ref())
            .into_iter()
            .find(|w| w.widget_name() == name)
            .and_downcast::<gtk::SpinButton>()
            .unwrap()
    };
    spin("resize-percent").set_value(50.);
    assert_eq!(spin("resize-width").value_as_int(), 32);
    assert_eq!(spin("resize-height").value_as_int(), 16);
    spin("resize-width").set_value(128.);
    assert_eq!(spin("resize-height").value_as_int(), 64);
    dialog.close();
    assert_eq!(size(), Some((64, 32)));
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 2);
    owner.close();
    eprintln!(
        "PASS image orientation actions, crop ratio, Escape, Apply, unchanged source, resize controls/cancel and navigation reset"
    );
}

pub(super) fn run_recents(app: &adw::Application) {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("1.png");
    let broken = folder.path().join("3.png");
    std::fs::write(&source, b"controlled photo").unwrap();
    std::fs::write(&broken, b"controlled failure").unwrap();
    let file = input::OpenedFile::from_file(&gio::File::for_path(&source)).unwrap();
    window::build(app, &Default::default(), Some(file));
    let first = app
        .active_window()
        .and_downcast::<adw::ApplicationWindow>()
        .unwrap();
    let history = glib::user_config_dir().join("pivra/recent-media.conf");
    wait("displayed file appears in private history", || {
        std::fs::read_to_string(&history).is_ok_and(|text| text.contains("1.png"))
    });
    development_features::open_uri(&first, &broken);
    wait("bad file was rejected", || {
        widgets(first.upcast_ref()).iter().any(|w| {
            w.downcast_ref::<gtk::Label>()
                .is_some_and(|l| l.text().starts_with("Unable to display image."))
        })
    });
    assert!(!std::fs::read_to_string(&history).unwrap().contains("3.png"));
    first.close();
    window::build(app, &Default::default(), None);
    let second = app
        .active_window()
        .and_downcast::<adw::ApplicationWindow>()
        .unwrap();
    let buttons = || {
        widgets(second.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Button>().ok())
            .collect::<Vec<_>>()
    };
    let recent = buttons()
        .into_iter()
        .find(|b| b.widget_name() == "open-recent-media")
        .unwrap();
    recent.emit_clicked();
    wait("recent opens in the same window", || {
        selected(&second, "1.png")
    });
    assert_eq!(app.windows().len(), 1);
    second.close();
    std::fs::remove_file(source).unwrap();
    window::build(app, &Default::default(), None);
    let third = app
        .active_window()
        .and_downcast::<adw::ApplicationWindow>()
        .unwrap();
    let buttons = || {
        widgets(third.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Button>().ok())
            .collect::<Vec<_>>()
    };
    let entry = buttons()
        .into_iter()
        .find(|b| b.widget_name() == "open-recent-media")
        .unwrap();
    entry.emit_clicked();
    wait("missing recent file is handled in place", || {
        !entry.is_sensitive()
    });
    buttons()
        .into_iter()
        .find(|b| b.label().as_deref() == Some("Clear History"))
        .unwrap()
        .emit_clicked();
    let toggle = third.lookup_action("keep-recent-media").unwrap();
    toggle.activate(None);
    assert_eq!(std::fs::read_to_string(history).unwrap().trim(), "disabled");
    assert!(widgets(third.upcast_ref()).iter().any(|w| {
        w.downcast_ref::<gtk::Label>()
            .is_some_and(|label| label.text() == env!("CARGO_PKG_VERSION"))
    }));
    third.close();
    eprintln!(
        "PASS successful recent history, failed open exclusion, same-window open, missing file, clear, disable and version label"
    );
}

pub(super) fn run_favorites(app: &adw::Application) {
    let photos = tempfile::tempdir().unwrap();
    let empty = tempfile::tempdir().unwrap();
    for name in ["1.png", "2.png"] {
        std::fs::write(photos.path().join(name), b"controlled photo").unwrap();
    }
    let config = glib::user_config_dir().join("pivra");
    std::fs::create_dir_all(&config).unwrap();
    let store = config.join("favorite-folders.conf");
    std::fs::write(
        &store,
        format!("Empty\t{}\n", gio::File::for_path(empty.path()).uri()),
    )
    .unwrap();
    let file =
        input::OpenedFile::from_file(&gio::File::for_path(photos.path().join("1.png"))).unwrap();
    window::build(app, &Default::default(), Some(file));
    let window = app
        .active_window()
        .and_downcast::<adw::ApplicationWindow>()
        .unwrap();
    let menu = widgets(window.upcast_ref())
        .into_iter()
        .find(|w| w.widget_name() == "favorite-folders-button")
        .and_downcast::<gtk::MenuButton>()
        .unwrap();
    let button = |name: &str, label: Option<&str>| {
        menu.popup();
        let popover = menu.popover().unwrap();
        wait("favorites popup mapped", || popover.is_mapped());
        widgets(popover.upcast_ref())
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Button>().ok())
            .find(|button| {
                button.widget_name() == name
                    && label.is_none_or(|label| button.label().as_deref() == Some(label))
            })
            .unwrap()
    };
    button("favorite-add-current", None).emit_clicked();
    let document = std::fs::read_to_string(&store).unwrap();
    assert_eq!(document.lines().count(), 2);
    button("favorite-add-current", None).emit_clicked();
    assert_eq!(std::fs::read_to_string(&store).unwrap(), document);
    button("open-favorite-folder", Some("Empty")).emit_clicked();
    let empty_view = || {
        widgets(window.upcast_ref())
            .iter()
            .any(|w| w.widget_name() == "empty-media-state" && w.is_visible())
    };
    wait("empty favorite displays an empty viewer", empty_view);
    assert!(
        !widgets(window.upcast_ref())
            .iter()
            .any(|w| w.widget_name() == "viewer-controls" && w.is_visible())
    );
    button(
        "open-favorite-folder",
        photos.path().file_name().and_then(|name| name.to_str()),
    )
    .emit_clicked();
    wait("favorite opens first naturally ordered file", || {
        selected(&window, "1.png") && window.lookup_action("next-media").unwrap().is_enabled()
    });
    window.lookup_action("next-media").unwrap().activate(None);
    wait("ordinary navigation in favorite folder", || {
        selected(&window, "2.png")
    });
    window.close();
    eprintln!(
        "PASS favorite persistence, duplicate protection, empty favorite, same-window open and navigation"
    );
}
