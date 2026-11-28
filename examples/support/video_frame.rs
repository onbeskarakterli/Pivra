//! The production actions save real displayed frames directly as lossless PNG.
use super::*;

fn named(window: &gtk::Widget, name: &str) -> gtk::Widget {
    widgets(window)
        .into_iter()
        .find(|widget| widget.widget_name() == name)
        .unwrap_or_else(|| panic!("missing widget {name}"))
}

fn captures(directory: &std::path::Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("source_") && name.ends_with(".png"))
        })
        .collect()
}

fn verify(path: &std::path::Path, red: bool) {
    let image = gtk::gdk_pixbuf::Pixbuf::from_file(path).unwrap();
    assert_eq!((image.width(), image.height()), (192, 96));
    let bytes = image.read_pixel_bytes();
    let color = &bytes.as_ref()[0..3];
    let (high, low) = if red { (0, 2) } else { (2, 0) };
    assert!(
        color[high] > 210 && color[low] < 45 && color[1] < 45,
        "unexpected frame color {color:?}"
    );
}

pub(super) fn run_export(app: &adw::Application) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("source.mp4");
    let fixture = std::env::args().find(|s| s.ends_with(".mp4")).unwrap();
    std::fs::copy(fixture, &path).unwrap();
    let photo = dir.path().join("photo.png");
    std::fs::copy("tests/fixtures/images/wide.png", &photo).unwrap();
    window::build(
        app,
        &Default::default(),
        Some(input::OpenedFile::from_file(&gio::File::for_path(&path)).unwrap()),
    );
    let window = app
        .active_window()
        .and_downcast::<adw::ApplicationWindow>()
        .unwrap();
    let action = window.lookup_action("save-video-frame").unwrap();
    let speed = window.lookup_action("video-speed").unwrap();
    let video = named(window.upcast_ref(), "video-content");
    let bar = named(window.upcast_ref(), "video-speed-button")
        .parent()
        .unwrap();
    let play = widgets(&bar)
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Button>().ok())
        .find(|button| {
            button.icon_name().as_deref().is_some_and(|icon| {
                matches!(
                    icon,
                    "media-playback-pause-symbolic" | "media-playback-start-symbolic"
                )
            })
        })
        .unwrap();
    let playing = || play.icon_name().as_deref() == Some("media-playback-pause-symbolic");
    let clock = widgets(&bar)
        .into_iter()
        .find_map(|w| w.downcast::<gtk::Label>().ok())
        .unwrap();
    let timeline = widgets(&bar)
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Scale>().ok())
        .find(|s| s.adjustment().step_increment() == 0.001)
        .unwrap();
    let no_dialog = || {
        !gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Window>().ok())
            .any(|w| w.is_mapped() && w.transient_for().as_ref() == Some(window.upcast_ref()))
    };
    let find_toast = |prefix: &str| {
        widgets(window.upcast_ref()).iter().find_map(|widget| {
            widget.is_mapped().then_some(())?;
            widget.find_property("toast")?;
            widget
                .property::<Option<adw::Toast>>("toast")
                .filter(|toast| toast.title().is_some_and(|title| title.starts_with(prefix)))
        })
    };
    let key = development_features::native_key;
    let stock = std::env::var("PIVRA_VIDEO_BACKEND").as_deref() == Ok("stock");
    wait("playback and export became ready", || {
        action.is_enabled() && playing() && window.is_active()
    });
    if !stock {
        wait("automatically selected rate-capable GPU backend", || {
            speed.is_enabled()
        });
        speed.activate(Some(&"1.5".to_variant()));
        wait("GStreamer applied rate before capture", || {
            speed.is_enabled() && speed.state().unwrap().str() == Some("1.5")
        });
    }
    let rate = speed.state().unwrap();
    key("s");
    wait("S directly saves the playing red frame", || {
        captures(dir.path()).len() == 1 && find_toast("Video frame saved").is_some()
    });
    let playing_notice = find_toast("Video frame saved").unwrap();
    let red = captures(dir.path()).pop().unwrap();
    assert!(
        red.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("source_00-00-0")
    );
    verify(&red, true);
    assert!(no_dialog() && playing() && speed.state() == Some(rate.clone()));
    wait("video continues playing until blue", || {
        clock.text().starts_with("0:05 /")
    });

    play.emit_clicked();
    wait("video paused on blue frame", || !playing());
    let header = named(window.upcast_ref(), "pivra-header")
        .downcast::<adw::HeaderBar>()
        .unwrap();
    let text = gtk::Entry::new();
    header.pack_start(&text);
    wait("window and editable focused", || {
        text.is_mapped() && window.is_active()
    });
    assert!(text.grab_focus());
    key("s");
    wait("S types into a focused entry", || text.text() == "s");
    assert!(no_dialog() && action.is_enabled() && captures(dir.path()).len() == 1);
    header.remove(&text);
    let position = timeline.value();
    gio::prelude::ActionGroupExt::activate_action(&window, "fullscreen", None);
    wait("fullscreen reached", || {
        window.is_fullscreen() && window.is_active()
    });
    let context_row = |surface: &gtk::Widget| {
        let gesture = surface
            .observe_controllers()
            .iter::<glib::Object>()
            .filter_map(Result::ok)
            .filter_map(|w| w.downcast::<gtk::GestureClick>().ok())
            .find(|gesture| gesture.button() == 3)
            .unwrap();
        gesture.emit_by_name::<()>("pressed", &[&1i32, &30f64, &30f64]);
        let row = named(surface, "context-action-save-video-frame")
            .downcast::<gtk::Button>()
            .unwrap();
        assert_eq!(row.action_name().as_deref(), Some("win.save-video-frame"));
        row
    };
    let row = context_row(&video);
    assert!(row.is_sensitive() && row.tooltip_text().is_none());
    row.emit_clicked();
    wait(
        "context action saves the paused blue frame directly",
        || {
            captures(dir.path()).len() == 2
                && find_toast("Video frame saved").is_some_and(|toast| toast != playing_notice)
        },
    );
    let paused_notice = find_toast("Video frame saved").unwrap();
    let blue = captures(dir.path())
        .into_iter()
        .find(|p| p != &red)
        .unwrap();
    verify(&blue, false);
    let blue_bytes = std::fs::read(&blue).unwrap();
    let stem = blue.file_stem().unwrap().to_str().unwrap();
    let suffix = |number| dir.path().join(format!("{stem}_{number}.png"));
    action.activate(None);
    action.activate(None);
    wait(
        "both accepted repeated captures are published with unique names",
        || {
            suffix(2).is_file()
                && suffix(3).is_file()
                && find_toast("Video frame saved").is_some_and(|toast| toast != paused_notice)
        },
    );
    verify(&suffix(2), false);
    verify(&suffix(3), false);
    assert_eq!(std::fs::read(&blue).unwrap(), blue_bytes);
    assert_eq!(captures(dir.path()).len(), 4);
    assert!(no_dialog() && !playing() && speed.state() == Some(rate.clone()));
    assert!((position - timeline.value()).abs() < 0.001);
    assert!(!window.lookup_action("undo").unwrap().is_enabled());

    use std::os::unix::fs::PermissionsExt;
    let original_mode = std::fs::metadata(dir.path()).unwrap().permissions();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
    let fixture = dir.path().join(".permission-probe");
    match std::fs::File::create(&fixture) {
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            action.activate(None);
            wait("unwritable video folder is reported", || {
                find_toast("Could not save video frame").is_some()
            });
            assert!(no_dialog());
            assert_eq!(captures(dir.path()).len(), 4);
        }
        Ok(file) => {
            drop(file);
            std::fs::remove_file(&fixture).unwrap();
            eprintln!("NOT RUN unwritable folder: test user can bypass mode permissions");
        }
        Err(error) => panic!("checking test directory permissions: {error}"),
    }
    std::fs::set_permissions(dir.path(), original_mode).unwrap();

    action.activate(None);
    let unavailable = dir.path().join("unavailable.mp4");
    std::fs::write(&unavailable, b"not video").unwrap();
    development_features::open_uri(&window, &unavailable);
    wait("unavailable video reported", || {
        widgets(window.upcast_ref()).into_iter().any(|w| {
            w.downcast_ref::<gtk::Label>()
                .is_some_and(|label| label.text().starts_with("Video:"))
        })
    });
    wait(
        "navigation preserves the already accepted blue capture",
        || suffix(4).is_file(),
    );
    verify(&suffix(4), false);
    assert!(!action.is_enabled() && no_dialog());
    wait("viewport focused after unavailable video", || {
        window.is_active()
    });
    let viewport = video.parent().and_downcast::<gtk::Overlay>().unwrap();
    let disabled = context_row(&viewport.child().unwrap());
    assert!(disabled.is_mapped() && !disabled.is_sensitive());
    assert!(
        disabled
            .tooltip_text()
            .is_some_and(|reason| !reason.is_empty())
    );
    key("Escape");
    development_features::open_uri(&window, &photo);
    assert!(!action.is_enabled());
    development_features::open_uri(&window, &path);
    wait("another video capture can be accepted before close", || {
        action.is_enabled()
    });
    action.activate(None);
    window.close();
    wait(
        "an accepted capture completes after the video window closes",
        || captures(dir.path()).len() == 6,
    );
    eprintln!(
        "PASS real {} export: S/menu, source-sized RGB PNG, playing and paused, collision suffixes, unavailable video, navigation/close and retained playback rate",
        if stock { "stock" } else { "OpenGL" }
    );
}
