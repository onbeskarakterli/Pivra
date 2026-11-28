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
    owner.close();
    eprintln!(
        "PASS image orientation actions, crop ratio, Escape, Apply, unchanged source and navigation reset"
    );
}
