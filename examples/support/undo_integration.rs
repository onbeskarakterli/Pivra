//! One window and one chronological Undo history across four operation types.
use super::*;
use adw::prelude::MessageDialogExt;

fn transient(window: &adw::ApplicationWindow) -> Option<gtk::Window> {
    gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Window>().ok())
        .find(|w| w.is_mapped() && w.transient_for().as_ref() == Some(window.upcast_ref()))
}

fn button(window: &gtk::Window, label: &str) {
    widgets(window.upcast_ref())
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Button>().ok())
        .find(|button| {
            button.is_mapped()
                && button
                    .label()
                    .is_some_and(|s| s.trim_start_matches('_') == label)
        })
        .unwrap_or_else(|| panic!("missing dialog button {label}"))
        .emit_clicked();
}

pub(super) fn run(app: &adw::Application) {
    let data = std::env::var_os("XDG_DATA_HOME").expect("isolated fixture data");
    std::fs::create_dir_all(&data).unwrap();
    let from = tempfile::tempdir_in(&data).unwrap();
    let to = tempfile::tempdir_in(&data).unwrap();
    let copies = tempfile::tempdir_in(&data).unwrap();
    let base = from.path();
    let names = ["1.png", "2.mp4", "3-photo.png", "4.png"];
    let video = std::env::args().find(|s| s.ends_with(".mp4")).unwrap();
    for name in names {
        std::fs::copy(
            if name.ends_with(".mp4") {
                &video
            } else {
                "tests/fixtures/images/wide.png"
            },
            base.join(name),
        )
        .unwrap();
    }
    window::build(
        app,
        &Default::default(),
        Some(input::OpenedFile::from_file(&gio::File::for_path(base.join(names[2]))).unwrap()),
    );
    let window = app
        .active_window()
        .and_downcast::<adw::ApplicationWindow>()
        .unwrap();
    window.set_default_size(1150, 720);
    photo_presented(&window);
    pivra::settings::thumbnail_preference().set_enabled(true);
    let lookup = |name: &str| {
        widgets(window.upcast_ref())
            .into_iter()
            .find(|w| w.widget_name() == name)
    };
    let pin = lookup("thumbnail-controls")
        .unwrap()
        .last_child()
        .and_downcast::<gtk::ToggleButton>()
        .unwrap();
    if !pin.is_active() {
        pin.emit_clicked();
    }
    let key = development_features::native_key;
    let activate = |name| window.lookup_action(name).unwrap().activate(None);
    let focused = || {
        wait("viewer focused", || {
            window.is_active() && transient(&window).is_none()
        })
    };
    let dialog = || {
        wait("native dialog mapped", || transient(&window).is_some());
        transient(&window).unwrap()
    };
    let member = |index, ctrl: bool| {
        let name = format!("thumbnail-cell-{index}");
        wait("thumbnail target ready", || {
            lookup(&name).is_some_and(|w| w.is_mapped() && w.width() > 0)
        });
        if ctrl {
            assert!(
                std::process::Command::new("xdotool")
                    .args(["keydown", "Control_L"])
                    .status()
                    .unwrap()
                    .success()
            );
        }
        video_mouse::click(&window, &lookup(&name).unwrap(), "1", "1");
        if ctrl {
            assert!(
                std::process::Command::new("xdotool")
                    .args(["keyup", "Control_L"])
                    .status()
                    .unwrap()
                    .success()
            );
        }
    };
    let mark_pair = |first, next| {
        member(first, false);
        pump();
        member(next, true);
        wait("the effective group has two files", || {
            lookup("thumbnail-selection-count")
                .and_downcast::<gtk::Label>()
                .is_some_and(|label| label.text() == "2 selected")
        });
    };
    let completed = || window.lookup_action("undo").unwrap().is_enabled();
    let choose_destination = |action, destination: &std::path::Path| {
        eprintln!("TRANSFER_PROBE {action} {}", destination.display());
        focused();
        activate(action);
        let picker = dialog();
        wait("folder chooser active", || picker.is_active());
        key("ctrl+l");
        wait("folder chooser editable location", || {
            gtk::prelude::GtkWindowExt::focus(&picker).is_some_and(|w| w.is::<gtk::Editable>())
        });
        let location = gtk::prelude::GtkWindowExt::focus(&picker)
            .and_downcast::<gtk::Editable>()
            .unwrap();
        location.set_text(destination.to_str().unwrap());
        key("Return");
        picker
    };
    let conflict_dialog = |picker: &gtk::Window| {
        wait("folder chooser accepted the destination", || {
            !picker.is_mapped()
        });
        wait("actual filename collision prompts for a policy", || {
            transient(&window).is_some_and(|w| &w != picker)
        });
        let prompt = dialog();
        let message = prompt.downcast_ref::<adw::MessageDialog>().unwrap();
        assert_eq!(
            message.response_appearance("overwrite"),
            adw::ResponseAppearance::Destructive
        );
        assert!(widgets(prompt.upcast_ref()).iter().any(|widget| {
            widget
                .downcast_ref::<gtk::Label>()
                .is_some_and(|label| label.text() == "1 filename already exists")
        }));
        prompt
    };
    let toast_visible = |title: &str| {
        widgets(window.upcast_ref()).iter().any(|widget| {
            widget.is_mapped()
                && widget.find_property("toast").is_some()
                && widget
                    .property::<Option<adw::Toast>>("toast")
                    .is_some_and(|toast| toast.title().as_deref() == Some(title))
        })
    };
    let copy = copies.path().join(names[2]);
    choose_destination("copy-to", copies.path());
    wait(
        "Copy To with a free filename requires no collision response",
        || copy.is_file() && toast_visible("1 files copied"),
    );
    assert!(!completed());
    std::fs::write(&copy, b"existing").unwrap();
    let picker = choose_destination("copy-to", copies.path());
    button(&conflict_dialog(&picker), "Cancel");
    focused();
    pump();
    assert_eq!(std::fs::read(&copy).unwrap(), b"existing");
    assert_eq!(std::fs::read_dir(copies.path()).unwrap().count(), 1);
    let picker = choose_destination("copy-to", copies.path());
    button(&conflict_dialog(&picker), "Keep Both");
    wait(
        "Keep Both preserves the original filename and publishes a suffixed copy",
        || copies.path().join("3-photo (2).png").is_file(),
    );
    assert_eq!(std::fs::read(&copy).unwrap(), b"existing");
    assert_eq!(
        std::fs::read(copies.path().join("3-photo (2).png")).unwrap(),
        std::fs::read(base.join(names[2])).unwrap()
    );
    assert!(!completed());

    let picker = choose_destination("copy-to", copies.path());
    button(&conflict_dialog(&picker), "Overwrite");
    wait(
        "Copy To replaces the authorized file without adding Undo",
        || toast_visible("1 files copied · 1 destination files replaced"),
    );
    assert_eq!(
        std::fs::read(&copy).unwrap(),
        std::fs::read(base.join(names[2])).unwrap()
    );
    assert!(!completed());

    let unname = "3-single.png";
    focused();
    key("F2");
    let rename = dialog();
    let entry = widgets(rename.upcast_ref())
        .into_iter()
        .find(|w| w.widget_name() == "rename-filename")
        .and_downcast::<gtk::Entry>()
        .unwrap();
    entry.set_text(unname);
    button(&rename, "Rename");
    wait("single Rename recorded", || {
        base.join(unname).is_file() && completed()
    });
    focused();

    mark_pair(0, 1);
    key("Delete");
    button(&dialog(), "Move to Trash");
    wait("grouped Trash recorded", || {
        !base.join(names[0]).exists() && !base.join(names[1]).exists() && completed()
    });
    focused();

    mark_pair(0, 1);
    key("F2");
    button(&dialog(), "Rename");
    let numbered = ["IMG_001.png", "IMG_002.png"];
    wait("grouped Rename recorded", || {
        numbered.into_iter().all(|name| base.join(name).is_file()) && completed()
    });
    focused();

    mark_pair(0, 1);
    let collision = copies.path().join(numbered[0]);
    std::fs::write(&collision, b"existing numbered file").unwrap();
    let picker = choose_destination("copy-to", copies.path());
    button(&conflict_dialog(&picker), "Skip Existing");
    wait(
        "Skip Existing copies the free file and reports the skipped filename",
        || {
            copies.path().join(numbered[1]).is_file()
                && toast_visible("1 of 2 files copied · 1 skipped due to filename conflicts")
        },
    );
    assert_eq!(
        std::fs::read(&collision).unwrap(),
        b"existing numbered file"
    );
    assert!(numbered.into_iter().all(|name| base.join(name).is_file()));
    choose_destination("move-to", to.path());
    wait(
        "grouped Move requires no conflict response and records Undo",
        || {
            numbered
                .into_iter()
                .all(|name| to.path().join(name).is_file())
                && numbered.into_iter().all(|name| !base.join(name).exists())
                && completed()
        },
    );

    for (label, expected) in [
        ("Move reverses both transfers", &numbered[..]),
        ("Rename restores names", &[unname, names[3]][..]),
        ("Trash restores both media", &[names[0], names[1]][..]),
        ("Original single name restored", &[names[2]][..]),
    ] {
        focused();
        key("ctrl+z");
        wait(label, || {
            expected.iter().all(|name| base.join(name).is_file())
        });
    }
    wait("exactly four inverse steps consumed", || !completed());
    assert!(
        !base.join(unname).exists() && numbered.into_iter().all(|name| !base.join(name).exists())
    );
    assert_eq!(std::fs::read_dir(to.path()).unwrap().count(), 0);
    assert_eq!(
        std::fs::read(base.join("2.mp4")).unwrap(),
        std::fs::read(video).unwrap()
    );

    let original = std::fs::read(base.join(names[0])).unwrap();
    let replaced = to.path().join(names[0]);
    std::fs::write(&replaced, b"previous destination").unwrap();
    mark_pair(0, 1);
    let picker = choose_destination("move-to", to.path());
    let prompt = conflict_dialog(&picker);
    assert!(
        prompt
            .downcast_ref::<adw::MessageDialog>()
            .unwrap()
            .body()
            .contains("Moves that replace a destination cannot be undone.")
    );
    button(&prompt, "Overwrite");
    wait(
        "mixed overwrite Move completes and reports the Undo scope",
        || {
            completed()
                && toast_visible(
                    "2 files moved · 1 destination files replaced · Undo covers moves without replacement",
                )
        },
    );
    assert!(!base.join(names[0]).exists() && !base.join(names[1]).exists());
    assert_eq!(std::fs::read(&replaced).unwrap(), original);
    focused();
    key("ctrl+z");
    wait("only the non-overwriting move is undone", || {
        base.join(names[1]).is_file() && !completed()
    });
    assert!(!base.join(names[0]).exists() && !to.path().join(names[1]).exists());
    assert_eq!(std::fs::read(replaced).unwrap(), original);
    window.close();
    eprintln!(
        "PASS GTK transfers: free Copy/Move, Cancel/Keep Both/Skip/Overwrite, partial Copy, and Undo for moves without replacement"
    );
}
