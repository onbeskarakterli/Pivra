//! Production GTK crop and orientation actions over controlled decoder data.

use super::*;
use adw::prelude::MessageDialogExt;
use gtk::gdk_pixbuf;

pub(super) fn assert_output_layout(dialog: &adw::MessageDialog) {
    let rows = [
        "output-source-folder",
        "output-choose-folder",
        "output-cancel",
    ]
    .map(|name| {
        widgets(dialog.upcast_ref())
            .into_iter()
            .find(|widget| widget.widget_name() == name)
            .unwrap()
    });
    wait("output buttons have native allocations", || {
        rows.iter().all(|row| row.is_mapped() && row.height() > 0)
    });
    let bounds = rows.map(|row| row.compute_bounds(dialog).unwrap());
    for pair in bounds.windows(2) {
        let [before, after] = pair else {
            unreachable!()
        };
        assert_eq!(before.width(), after.width());
        assert_eq!(before.height(), after.height());
        assert_eq!(before.x(), after.x());
        assert!((after.y() - (before.y() + before.height()) - 6.).abs() <= 1.);
    }
    let cancel = bounds[2];
    let right = dialog.width() as f32 - cancel.x() - cancel.width();
    let bottom = dialog.height() as f32 - cancel.y() - cancel.height();
    assert!(
        (cancel.x() - 18.).abs() <= 2. && (right - 18.).abs() <= 2. && (bottom - 18.).abs() <= 2.,
        "dialog content insets: left={}, right={right}, bottom={bottom}, cancel={cancel:?}",
        cancel.x()
    );
}

pub(super) fn run(app: &adw::Application) {
    let respond = |dialog: adw::MessageDialog, response: &str| {
        dialog.response(response);
        dialog.close();
    };
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("photo.png");
    let other = folder.path().join("other.png");
    let original = include_bytes!("../../tests/fixtures/images/wide.png");
    std::fs::write(&source, original).unwrap();
    std::fs::write(
        &other,
        include_bytes!("../../tests/fixtures/images/wide.png"),
    )
    .unwrap();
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
    let pixels = || {
        let paintable = image.paintable().unwrap();
        let (width, height) = size().unwrap();
        let snapshot = gtk::Snapshot::new();
        paintable.snapshot(&snapshot, f64::from(width), f64::from(height));
        let rendered = owner.renderer().unwrap().render_texture(
            snapshot.to_node().unwrap(),
            Some(&gtk::graphene::Rect::new(
                0.,
                0.,
                width as f32,
                height as f32,
            )),
        );
        let stride = width as usize * 4;
        let mut bytes = vec![0; stride * height as usize];
        rendered.download(&mut bytes, stride);
        bytes
    };
    let action = |name: &str| owner.lookup_action(name).unwrap();
    wait("source image shown", || {
        owner.is_active() && size() == Some((64, 32))
    });
    let header = named("image-edit-header");
    assert!(header.is_mapped());
    assert!(widgets(&header).iter().any(|widget| {
        widget.downcast_ref::<gtk::Button>().is_some_and(|button| {
            button.tooltip_text().as_deref() == Some("Rotate Clockwise")
                && button.action_name().as_deref() == Some("win.transform-image")
        })
    }));
    let buttons = named("image-edit-buttons");
    let convert_button = named("convert-image-button")
        .downcast::<gtk::Button>()
        .unwrap();
    assert_eq!(
        convert_button.action_name().as_deref(),
        Some("win.convert-image")
    );
    assert_eq!(convert_button.parent().as_ref(), Some(&buttons));
    assert_eq!(
        buttons.last_child().as_ref(),
        Some(convert_button.upcast_ref())
    );
    assert!(
        !widgets(&header)
            .iter()
            .any(|widget| widget.widget_name() == "image-file-actions")
    );
    let compact = widgets(&header)
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::MenuButton>().ok())
        .find(|menu| menu.tooltip_text().as_deref() == Some("Edit Image"))
        .unwrap();
    assert_eq!(header.first_child().as_ref(), Some(&buttons));
    assert_eq!(buttons.next_sibling().as_ref(), Some(compact.upcast_ref()));
    assert_eq!(header.last_child().as_ref(), Some(compact.upcast_ref()));
    fn labels_in_model(model: &gio::MenuModel) -> Vec<String> {
        let mut labels = Vec::new();
        for index in 0..model.n_items() {
            if let Some(label) = model
                .item_attribute_value(index, "label", None)
                .and_then(|label| label.get::<String>())
            {
                labels.push(label);
            }
            if let Some(section) = model.item_link(index, "section") {
                labels.extend(labels_in_model(&section));
            }
        }
        labels
    }
    let labels = |menu: &gtk::MenuButton| labels_in_model(&menu.menu_model().unwrap());
    assert!(!action("save-image-as").is_enabled());
    for (width, narrow) in [(1100, false), (810, true)] {
        owner.set_default_size(width, 720);
        wait("expected wide or compact image-edit layout", || {
            compact.is_mapped() == narrow && buttons.is_mapped() != narrow
        });
        let commands = labels(&compact);
        for expected in [
            "Rotate Clockwise",
            "Rotate Counterclockwise",
            "Flip Horizontally",
            "Flip Vertically",
            "Crop Image",
            "Resize Image…",
            "Convert Image…",
        ] {
            assert!(
                commands.iter().any(|command| command == expected),
                "missing compact action {expected}"
            );
        }
        assert_eq!(convert_button.is_mapped(), !narrow);
        assert!(commands.iter().all(|label| !matches!(
            label.as_str(),
            "Export Image" | "Save As…" | "Discard Changes"
        )));
    }
    owner.set_default_size(1100, 720);
    wait("wide controls settle before measuring", || {
        buttons.is_mapped() && owner.width() >= 1050
    });
    let zoom = named("zoom-controls");
    let scaling = named("display-controls");
    let keyboard = named("keyboard-shortcuts-button");
    let saving = named("image-save-controls");
    let information = named("media-information-button");
    assert_eq!(zoom.parent().unwrap().first_child().as_ref(), Some(&zoom));
    assert_eq!(zoom.next_sibling().as_ref(), Some(&scaling));
    assert_eq!(keyboard.next_sibling().as_ref(), Some(&saving));
    assert_eq!(saving.next_sibling().as_ref(), Some(&information));
    let keyboard_button = keyboard.downcast::<gtk::Button>().unwrap();
    assert_eq!(
        keyboard_button.icon_name().as_deref(),
        Some("input-keyboard-symbolic")
    );
    let theme = gtk::IconTheme::for_display(&gtk::prelude::WidgetExt::display(&keyboard_button));
    assert!(theme.has_icon("input-keyboard-symbolic"));
    let undo_button = named("undo-image-edit-button")
        .downcast::<gtk::Button>()
        .unwrap();
    assert_eq!(
        saving.first_child().as_ref(),
        Some(undo_button.upcast_ref())
    );
    assert_eq!(
        undo_button.next_sibling().unwrap(),
        named("save-image-button")
    );
    assert_eq!(
        undo_button.tooltip_text().as_deref(),
        Some("Undo Image Edit")
    );
    assert!(!undo_button.is_sensitive());
    assert_eq!(saving.last_child().unwrap(), named("save-image-as-button"));
    assert!(!named("save-image-as-button").is_visible());
    convert_button.emit_clicked();
    let convert_dialog = gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|dialog| dialog.downcast::<adw::MessageDialog>().ok())
        .find(|dialog| dialog.is_visible() && dialog.heading().as_deref() == Some("Convert Image"))
        .expect("header Convert opens options");
    respond(convert_dialog, "cancel");
    wait(
        "full-width editing controls allocated after leaving compact mode",
        || {
            buttons.is_mapped()
                && header.width() >= buttons.measure(gtk::Orientation::Horizontal, -1).0
        },
    );
    let initial = header.compute_bounds(&owner).unwrap();
    let changes = std::rc::Rc::new(std::cell::Cell::new(0));
    for widget in [&header, &buttons, compact.upcast_ref()] {
        for property in ["visible", "sensitive", "opacity"] {
            let changes = changes.clone();
            widget.connect_notify_local(Some(property), move |_, _| changes.set(changes.get() + 1));
        }
    }
    let readiness = action("image-edit-ready");
    let ready = || readiness.state().and_then(|state| state.get::<bool>()) == Some(true);
    let requests = std::rc::Rc::new(std::cell::Cell::new(0));
    let observed = requests.clone();
    let owner_weak = owner.downgrade();
    let probe = readiness.connect_notify_local(Some("state"), move |a, _| {
        if a.state().and_then(|state| state.get::<bool>()) == Some(false)
            && let Some(owner) = owner_weak.upgrade()
        {
            observed.set(observed.get() + 1);
            for name in [
                "transform-image",
                "crop-image",
                "resize-image",
                "save-image-as",
                "convert-image",
            ] {
                let target = (name == "transform-image").then(|| "clockwise".to_variant());
                owner.lookup_action(name).unwrap().activate(target.as_ref());
            }
        }
    });
    for (path, title) in [
        (&other, "other.png"),
        (&source, "photo.png"),
        (&other, "other.png"),
        (&source, "photo.png"),
    ] {
        development_features::open_uri(&owner, path);
        assert!(header.is_visible() && header.is_sensitive());
        wait("still navigation keeps the same ready header group", || {
            selected(&owner, title) && ready()
        });
        assert_eq!(header, named("image-edit-header"));
        assert_eq!(header.compute_bounds(&owner).unwrap(), initial);
        assert_eq!(size(), Some((64, 32)));
        assert!(!layer.is_visible());
        assert!(development_features::chooser(&owner).is_none());
    }
    readiness.disconnect(probe);
    assert_eq!(
        requests.get(),
        4,
        "exercise edit actions during actual loading phases"
    );
    assert_eq!(
        changes.get(),
        0,
        "still navigation must preserve header appearance"
    );
    development_features::native_key("r");
    wait("R rotates image", || size() == Some((32, 64)));
    development_features::native_key("shift+r");
    wait("Shift+R reverses rotation", || size() == Some((64, 32)));
    development_features::open_uri(&owner, &other);
    wait("leave the rotation shortcut's editing session", || {
        selected(&owner, "other.png") && ready()
    });
    development_features::open_uri(&owner, &source);
    wait("fresh baseline for sequential Undo", || {
        selected(&owner, "photo.png") && ready()
    });

    action("crop-image").activate(None);
    assert!(layer.is_visible() && !header.is_sensitive());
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
    assert!(
        owner
            .title()
            .is_some_and(|title| title.contains("photo.png *"))
    );
    let cropped_pixels = pixels();
    action("resize-image").activate(None);
    let resize = gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|dialog| dialog.downcast::<adw::MessageDialog>().ok())
        .find(|dialog| dialog.is_visible() && dialog.heading().as_deref() == Some("Resize Image"))
        .unwrap();
    widgets(resize.upcast_ref())
        .into_iter()
        .find(|widget| widget.widget_name() == "resize-percent")
        .and_downcast::<gtk::SpinButton>()
        .unwrap()
        .set_value(50.);
    respond(resize, "apply");
    assert_eq!(size(), Some((16, 16)));
    wait("viewer active after Resize", || owner.is_active());
    let click_undo = || {
        let target = undo_button.upcast_ref::<gtk::Widget>();
        wait("Undo button owns its visible click target", || {
            owner.is_active()
                && target.is_sensitive()
                && target.compute_bounds(&owner).is_some_and(|bounds| {
                    let x = f64::from((bounds.x() + bounds.width() * 0.5).round());
                    let y = f64::from((bounds.y() + bounds.height() * 0.5).round());
                    owner
                        .pick(x, y, gtk::PickFlags::DEFAULT)
                        .is_some_and(|widget| &widget == target || widget.is_ancestor(target))
                })
        });
        super::video_mouse::click(&owner, target, "1", "1");
    };
    click_undo();
    wait("header Undo restores crop dimensions", || {
        size() == Some((32, 32))
    });
    assert_eq!(size(), Some((32, 32)));
    assert_eq!(pixels(), cropped_pixels);
    action("transform-image").activate(Some(&"horizontal".to_variant()));
    assert!(undo_button.is_sensitive());
    click_undo();
    wait("header Undo restores the previous pixels", || {
        pixels() == cropped_pixels
    });
    action("transform-image").activate(Some(&"vertical".to_variant()));
    click_undo();
    wait("header Undo restores the previous pixels", || {
        pixels() == cropped_pixels
    });
    assert!(named("save-image-as-button").is_visible());
    // Reproduce the rest of the sequence through the actual window shortcut.
    wait("viewer focus after resize dialog", || owner.is_active());
    development_features::native_key("ctrl+z");
    wait("Ctrl+Z undoes crop", || size() == Some((32, 64)));
    development_features::native_key("ctrl+z");
    wait("Ctrl+Z restores clean baseline", || {
        size() == Some((64, 32))
            && !action("undo-image-edit").is_enabled()
            && !action("save-image").is_enabled()
            && !named("save-image-as-button").is_visible()
            && owner
                .title()
                .is_some_and(|title| !title.contains("photo.png *"))
    });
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
    let decision = || {
        wait("unsaved-changes dialog is visible", || {
            gtk::Window::list_toplevels().iter().any(|dialog| {
                dialog.is_visible() && dialog.widget_name() == "unsaved-image-changes"
            })
        });
        gtk::Window::list_toplevels()
            .into_iter()
            .find(|dialog| dialog.is_visible() && dialog.widget_name() == "unsaved-image-changes")
            .and_downcast::<adw::MessageDialog>()
            .unwrap()
    };
    owner.close();
    respond(decision(), "cancel");
    assert!(owner.is_visible());
    assert_eq!(size(), Some((32, 32)));
    development_features::open_uri(&owner, &other);
    respond(decision(), "cancel");
    assert_eq!(size(), Some((32, 32)));
    development_features::open_uri(&owner, &other);
    respond(decision(), "discard");
    wait("navigation resets temporary crop", || {
        selected(&owner, "other.png")
            && ready()
            && size() == Some((64, 32))
            && !action("save-image-as").is_enabled()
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
    action("transform-image").activate(Some(&"clockwise".to_variant()));
    development_features::open_uri(&owner, &source);
    respond(decision(), "save");
    let confirm = gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|dialog| dialog.downcast::<adw::MessageDialog>().ok())
        .find(|dialog| {
            dialog.is_visible()
                && dialog.heading().as_deref() == Some("Replace the Original Image?")
        })
        .unwrap();
    assert_eq!(gdk_pixbuf::Pixbuf::from_file(&other).unwrap().width(), 64);
    respond(confirm, "replace");
    wait(
        "confirmed Save updates original with encoded dimensions",
        || {
            gdk_pixbuf::Pixbuf::from_file(&other)
                .is_ok_and(|image| (image.width(), image.height()) == (32, 64))
        },
    );
    wait(
        "successful original save resumes the requested navigation",
        || selected(&owner, "photo.png") && ready() && !action("save-image-as").is_enabled(),
    );
    owner.present();
    wait(
        "viewer active before opening the photo context menu",
        || owner.is_active(),
    );
    let right_click = image
        .observe_controllers()
        .iter::<glib::Object>()
        .filter_map(Result::ok)
        .filter_map(|controller| controller.downcast::<gtk::GestureClick>().ok())
        .find(|gesture| gesture.button() == 3)
        .unwrap();
    action("transform-image").activate(Some(&"clockwise".to_variant()));
    assert!(
        labels(&compact)
            .iter()
            .any(|label| label == "Discard Changes")
    );
    assert!(labels(&compact).iter().any(|label| label == "Save As…"));
    right_click.emit_by_name::<()>("pressed", &[&1i32, &30f64, &30f64]);
    let menu = widgets(image.upcast_ref())
        .into_iter()
        .find(|widget| widget.widget_name() == "media-context-menu")
        .unwrap();
    for label in ["Convert Image…", "Save As…"] {
        assert!(widgets(&menu).iter().any(|widget| {
            widget
                .downcast_ref::<gtk::Label>()
                .is_some_and(|item| item.text() == label)
        }));
    }
    assert!(action("convert-image").is_enabled());
    assert!(owner.lookup_action("export-image").is_none());
    assert!(
        !widgets(&menu)
            .iter()
            .any(|widget| widget.widget_name() == "context-action-export-image")
    );
    let convert = widgets(&menu)
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Button>().ok())
        .find(|button| {
            widgets(button.upcast_ref()).iter().any(|child| {
                child
                    .downcast_ref::<gtk::Label>()
                    .is_some_and(|label| label.text() == "Convert Image…")
            })
        })
        .unwrap();
    convert.emit_clicked();
    let dialog = |heading: &str| {
        gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|dialog| dialog.downcast::<adw::MessageDialog>().ok())
            .find(|dialog| dialog.is_visible() && dialog.heading().as_deref() == Some(heading))
    };
    wait(
        "Convert from the photo context menu opens format options",
        || dialog("Convert Image").is_some(),
    );
    let format = dialog("Convert Image").unwrap();
    widgets(format.upcast_ref())
        .into_iter()
        .find(|item| item.widget_name() == "export-format")
        .and_downcast::<gtk::DropDown>()
        .unwrap()
        .set_selected(1);
    respond(format, "continue");
    let file_picker = || {
        gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Window>().ok())
            .find(|dialog| {
                dialog.is_visible()
                    && matches!(
                        dialog.title().as_deref(),
                        Some("Convert Image" | "Save Image As")
                    )
            })
    };
    wait("Convert opens a native Save dialog", || {
        file_picker().is_some_and(|picker| picker.is_active())
    });
    development_features::native_key("Return");
    let converted = folder.path().join("photo-converted.jpg");
    wait("Convert writes a JPEG output", || {
        gdk_pixbuf::Pixbuf::from_file(&converted)
            .is_ok_and(|picture| (picture.width(), picture.height()) == (32, 64))
    });
    wait("successful conversion releases the save action", || {
        action("save-image-as").is_enabled()
    });
    assert_eq!(std::fs::read(&source).unwrap(), original);
    let save_dialog = |filename: &str, format: &str| {
        wait("Save As filename is directly available", || {
            dialog("Save As").is_some()
        });
        let target = dialog("Save As").unwrap();
        assert_output_layout(&target);
        let child = |name| {
            widgets(target.upcast_ref())
                .into_iter()
                .find(|widget| widget.widget_name() == name)
                .unwrap()
        };
        let entry = child("output-source-filename")
            .downcast::<gtk::Entry>()
            .unwrap();
        let here = child("output-source-folder")
            .downcast::<gtk::Button>()
            .unwrap();
        let choose = child("output-choose-folder")
            .downcast::<gtk::Button>()
            .unwrap();
        let cancel = child("output-cancel").downcast::<gtk::Button>().unwrap();
        assert_eq!(here.next_sibling().as_ref(), Some(choose.upcast_ref()));
        assert_eq!(choose.next_sibling().as_ref(), Some(cancel.upcast_ref()));
        let group = here.parent().and_downcast::<gtk::Box>().unwrap();
        assert!(group.is_homogeneous() && group.has_css_class("pivra-output-actions"));
        assert_eq!(group.spacing(), 6);
        for (button, class) in [(&here, "source"), (&choose, "choose"), (&cancel, "cancel")] {
            assert!(button.has_css_class(class));
        }
        assert_eq!(entry.text(), filename);
        assert!(
            widgets(target.upcast_ref())
                .iter()
                .all(|widget| !widget.is::<gtk::DropDown>())
        );
        wait("original encoding is verified", || {
            child("save-as-format")
                .downcast::<gtk::Label>()
                .unwrap()
                .text()
                .contains(format)
        });
        (target, entry, here, choose)
    };
    development_features::open_uri(&owner, &other);
    respond(decision(), "save-as");
    let (cancelled, _, _, _) = save_dialog("photo.png", "File format: PNG");
    widgets(cancelled.upcast_ref())
        .into_iter()
        .find(|widget| widget.widget_name() == "output-cancel")
        .and_downcast::<gtk::Button>()
        .unwrap()
        .emit_clicked();
    wait("stacked Cancel restores edit actions", || {
        action("save-image-as").is_enabled()
    });
    assert!(
        owner
            .title()
            .is_some_and(|title| title.starts_with("photo.png * —"))
    );
    action("save-image-as").activate(None);
    let (_save, _, here, choose) = save_dialog("photo.png", "File format: PNG");
    assert!(here.is_sensitive() && choose.is_sensitive());
    assert_eq!(here.label().as_deref(), Some("Source Folder / Overwrite"));
    here.emit_clicked();
    let confirm = dialog("Overwrite Original File?").unwrap();
    assert_eq!(confirm.default_response().as_deref(), Some("cancel"));
    assert!(confirm.body().contains("Image Undo"));
    assert!(
        confirm
            .body()
            .contains("EXIF metadata and embedded ICC profiles will not be preserved")
    );
    assert_eq!(
        confirm
            .extra_child()
            .and_downcast::<gtk::Label>()
            .unwrap()
            .text(),
        source.to_string_lossy().as_ref()
    );
    respond(confirm, "cancel");
    assert_eq!(std::fs::read(&source).unwrap(), original);
    assert!(action("undo-image-edit").is_enabled());
    action("save-image-as").activate(None);
    let (_, entry, here, choose) = save_dialog("photo.png", "File format: PNG");
    entry.set_text("photo.jpg");
    assert!(!here.is_sensitive() && !choose.is_sensitive());
    entry.set_text("photo.png");
    let elsewhere = tempfile::tempdir().unwrap();
    choose.emit_clicked();
    let picker = || {
        gtk::Window::list_toplevels()
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Window>().ok())
            .find(|chooser| {
                chooser.is_active()
                    && chooser.title().as_deref() == Some("Choose Save As Destination")
            })
    };
    wait("Save As opens a folder-only native chooser", || {
        picker().is_some()
    });
    let picker = picker().unwrap();
    development_features::native_key("ctrl+l");
    wait("native folder chooser location entry", || {
        gtk::prelude::GtkWindowExt::focus(&picker)
            .is_some_and(|widget| widget.is::<gtk::Editable>())
    });
    gtk::prelude::GtkWindowExt::focus(&picker)
        .and_downcast::<gtk::Editable>()
        .unwrap()
        .set_text(elsewhere.path().to_str().unwrap());
    development_features::native_key("Return");
    wait("original name can be used in a different folder", || {
        gdk_pixbuf::Pixbuf::from_file(elsewhere.path().join("photo.png"))
            .is_ok_and(|picture| (picture.width(), picture.height()) == (32, 64))
            && !action("save-image-as").is_enabled()
    });

    action("transform-image").activate(Some(&"horizontal".to_variant()));
    action("save-image-as").activate(None);
    let (_save, entry, here, _) = save_dialog("photo.png", "File format: PNG");
    entry.set_text("photo-custom.png");
    assert!(here.is_sensitive());
    here.emit_clicked();
    let saved = folder.path().join("photo-custom.png");
    wait(
        "Source Folder writes directly without another filename chooser",
        || saved.exists() && !action("save-image-as").is_enabled(),
    );
    assert!(dialog("Save As").is_none() && file_picker().is_none());

    action("transform-image").activate(Some(&"vertical".to_variant()));
    action("save-image-as").activate(None);
    let (_save, entry, here, _) = save_dialog("photo.png", "File format: PNG");
    entry.set_text("photo-custom.png");
    let existing = std::fs::read(&saved).unwrap();
    here.emit_clicked();
    wait("conflicting Source Folder save finishes", || {
        action("save-image-as").is_enabled()
    });
    assert_eq!(std::fs::read(&saved).unwrap(), existing);
    assert!(
        owner
            .title()
            .is_some_and(|title| title.contains("photo.png *"))
    );
    assert_eq!(std::fs::read(&source).unwrap(), original);
    action("discard-image-edits").activate(None);

    action("transform-image").activate(Some(&"clockwise".to_variant()));
    action("save-image-as").activate(None);
    let (_, _, here, _) = save_dialog("photo.png", "File format: PNG");
    here.emit_clicked();
    let confirm = dialog("Overwrite Original File?").unwrap();
    let expected = size().unwrap();
    respond(confirm, "replace");
    wait(
        "confirmed Source Folder replacement clears the edit baseline",
        || {
            gdk_pixbuf::Pixbuf::from_file(&source)
                .is_ok_and(|image| (image.width(), image.height()) == expected)
                && std::fs::read(&source).is_ok_and(|bytes| bytes != original)
                && ready()
                && !state(&owner, "image-save-busy")
                && !state(&owner, "image-edit-dirty")
                && !action("save-image-as").is_enabled()
                && !action("undo-image-edit").is_enabled()
        },
    );

    let jpeg = elsewhere.path().join("source.jpeg");
    std::fs::copy("tests/fixtures/images/no-exif.jpg", &jpeg).unwrap();
    development_features::open_uri(&owner, &jpeg);
    wait("JPEG is ready to edit", || {
        selected(&owner, "source.jpeg") && ready()
    });
    action("transform-image").activate(Some(&"clockwise".to_variant()));
    action("save-image-as").activate(None);
    let (_save, entry, here, _) = save_dialog("source.jpeg", "File format: JPEG");
    entry.set_text("saved.jpeg");
    here.emit_clicked();
    wait(
        "JPEG saved with the original extension and a JPEG signature",
        || {
            std::fs::read(elsewhere.path().join("saved.jpeg"))
                .is_ok_and(|bytes| bytes.starts_with(b"\xff\xd8\xff"))
                && !action("save-image-as").is_enabled()
        },
    );

    let other_format = elsewhere.path().join("source.bmp");
    gdk_pixbuf::Pixbuf::from_file(&source)
        .unwrap()
        .savev(&other_format, "bmp", &[])
        .unwrap();
    development_features::open_uri(&owner, &other_format);
    wait("unsupported encoder photo is ready to edit", || {
        selected(&owner, "source.bmp") && ready()
    });
    action("transform-image").activate(Some(&"clockwise".to_variant()));
    action("save-image-as").activate(None);
    let (unsupported, _, here, choose) =
        save_dialog("source.bmp", "Saving in the original format is unsupported");
    assert!(!here.is_sensitive() && !choose.is_sensitive());
    respond(unsupported, "cancel");
    assert!(
        owner
            .title()
            .is_some_and(|title| title.contains("source.bmp *"))
    );
    action("discard-image-edits").activate(None);
    development_features::open_uri(&owner, &other);
    wait("photo available for combined Undo", || {
        selected(&owner, "other.png") && ready()
    });
    action("rename-media").activate(None);
    wait("rename dialog opens", || dialog("Rename media").is_some());
    let rename = dialog("Rename media").unwrap();
    widgets(rename.upcast_ref())
        .into_iter()
        .find(|widget| widget.widget_name() == "rename-filename")
        .and_downcast::<gtk::Entry>()
        .unwrap()
        .set_text("renamed.png");
    respond(rename, "rename");
    let renamed = folder.path().join("renamed.png");
    wait("rename updates the viewer and file Undo", || {
        selected(&owner, "renamed.png") && ready() && action("undo").is_enabled()
    });
    let baseline = size().unwrap();
    assert!(!undo_button.is_sensitive());
    undo_button.emit_clicked();
    assert!(renamed.exists() && action("undo").is_enabled());
    action("transform-image").activate(Some(&"clockwise".to_variant()));
    assert_eq!(size(), Some((baseline.1, baseline.0)));
    let toolbar = named("pivra-header").downcast::<adw::HeaderBar>().unwrap();
    let entry = gtk::Entry::new();
    toolbar.pack_start(&entry);
    entry.set_text("editable text");
    wait("entry has an allocation and window focus", || {
        entry.is_mapped() && owner.is_active()
    });
    assert!(entry.grab_focus());
    entry.select_region(0, -1);
    development_features::native_key("x");
    wait("GTK native text edit is visible", || entry.text() == "x");
    development_features::native_key("ctrl+z");
    wait("GTK entry owns text Undo", || {
        entry.text() == "editable text"
    });
    assert!(renamed.exists() && action("undo-image-edit").is_enabled());
    toolbar.remove(&entry);
    let focus = named("wheel-zoom-toggle");
    assert!(focus.grab_focus());
    wait("viewer shortcut focus after removing the entry", || {
        owner.is_active() && gtk::prelude::GtkWindowExt::focus(&owner).as_ref() == Some(&focus)
    });
    development_features::native_key("ctrl+z");
    wait(
        "image Undo takes priority while rename remains recorded",
        || size() == Some(baseline) && !action("undo-image-edit").is_enabled(),
    );
    assert!(renamed.exists() && action("undo").is_enabled());
    development_features::native_key("ctrl+z");
    wait("next Ctrl+Z dispatches existing file Undo", || {
        other.exists() && !renamed.exists() && selected(&owner, "other.png")
    });

    let video = std::env::args().find(|arg| arg.ends_with(".mp4")).unwrap();
    development_features::open_uri(&owner, std::path::Path::new(&video));
    wait("video retires the editing header", || {
        !header.is_visible() && !action("convert-image").is_enabled()
    });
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
    wait("recent section is mapped", || {
        widgets(second.upcast_ref())
            .iter()
            .any(|w| w.widget_name() == "recent-media" && w.is_mapped())
    });
    let section = widgets(second.upcast_ref())
        .into_iter()
        .find(|widget| widget.widget_name() == "recent-media")
        .unwrap();
    assert!(section.width() <= 480);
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
    let clear = buttons()
        .into_iter()
        .find(|b| b.label().as_deref() == Some("Clear History"))
        .unwrap();
    let record = third.lookup_action("record-recent-media").unwrap();
    for uri in [
        "file:///tmp/pivra-recent-first.png",
        "file:///tmp/pivra-recent-second.png",
    ] {
        record.activate(Some(&uri.to_variant()));
    }
    clear.emit_clicked();
    let widget = |name| {
        widgets(third.upcast_ref())
            .into_iter()
            .find(|widget| widget.widget_name() == name)
            .unwrap()
    };
    let toggle = widget("record-recent-media-preference")
        .downcast::<gtk::CheckButton>()
        .unwrap();
    wait(
        "recording preference is still mapped with an empty list",
        || toggle.is_mapped() && !widget("recent-history-heading").is_mapped(),
    );
    assert!(toggle.is_active());
    assert!(toggle.activate());
    wait("disabled preference is persisted", || {
        std::fs::read_to_string(&history).is_ok_and(|text| text.trim() == "disabled")
    });
    record.activate(Some(&"file:///tmp/pivra-disabled.png".to_variant()));
    assert!(!widget("recent-history-heading").is_mapped());
    assert!(toggle.activate());
    wait("recording can be re-enabled from the empty state", || {
        std::fs::read_to_string(&history).is_ok_and(|text| text.trim() == "enabled")
    });
    record.activate(Some(&"file:///tmp/pivra-reenabled.png".to_variant()));
    wait("history returns after enabling recording", || {
        widget("recent-history-heading").is_mapped()
            && std::fs::read_to_string(&history)
                .is_ok_and(|text| text.contains("pivra-reenabled.png"))
    });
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
    let nested = photos.path().join("Album");
    std::fs::create_dir_all(nested.join("Child")).unwrap();
    std::fs::write(photos.path().join("root.png"), b"outer photo").unwrap();
    std::fs::write(nested.join("Child/deeper.jpg"), b"deeper photo").unwrap();
    for name in ["1.png", "2.png", "3.gif", "4.mp4", "notes.txt"] {
        std::fs::write(nested.join(name), b"controlled media").unwrap();
    }
    let config = glib::user_config_dir().join("pivra");
    std::fs::create_dir_all(&config).unwrap();
    let store = config.join("favorite-folders.conf");
    std::fs::write(
        &store,
        format!("Empty\t{}\n", gio::File::for_path(empty.path()).uri()),
    )
    .unwrap();
    window::build(app, &Default::default(), None);
    let window = app
        .active_window()
        .and_downcast::<adw::ApplicationWindow>()
        .unwrap();
    let find = |name| {
        widgets(window.upcast_ref())
            .into_iter()
            .find(|widget| widget.widget_name() == name)
            .unwrap()
    };
    let places = find("empty-media-places").downcast::<gtk::Box>().unwrap();
    let recent = find("record-recent-media-preference");
    let show = find("show-favorite-folders")
        .downcast::<gtk::CheckButton>()
        .unwrap();
    let favorites = find("favorite-folders-panel");
    let centered = |widget: &gtk::Widget| {
        widget.compute_bounds(&window).is_some_and(|bounds| {
            bounds.width() > 0.
                && (bounds.x() + bounds.width() / 2. - window.width() as f32 / 2.).abs() <= 2.
        })
    };
    let prefs = find("empty-media-preferences");
    let history = find("recent-media");
    let record = recent.clone().downcast::<gtk::CheckButton>().unwrap();
    wait(
        "single Favorite panel and independent checkbox row are centered",
        || {
            window.is_active()
                && favorites.is_mapped()
                && !history.is_mapped()
                && centered(&favorites)
                && centered(&prefs)
        },
    );
    assert_eq!(recent.parent().as_ref(), Some(&prefs));
    assert_eq!(show.parent().as_ref(), Some(&prefs));
    assert_eq!(recent.next_sibling().as_ref(), Some(show.upcast_ref()));
    assert!(show.is_active() && show.activate());
    wait(
        "both panels hidden while the controls stay centered",
        || !places.is_mapped() && recent.is_mapped() && show.is_mapped() && centered(&prefs),
    );
    assert_eq!(
        std::fs::read_to_string(config.join("show-favorites.conf"))
            .unwrap()
            .trim(),
        "false"
    );
    assert!(
        std::fs::read_to_string(&store)
            .unwrap()
            .starts_with("Empty")
    );
    if !record.is_active() {
        assert!(record.activate());
    }
    window
        .lookup_action("record-recent-media")
        .unwrap()
        .activate(Some(
            &gio::File::for_path(nested.join("1.png")).uri().to_variant(),
        ));
    wait("single Recent panel is centered", || {
        history.is_mapped() && centered(&history)
    });
    assert!(record.activate());
    assert!(
        history.is_mapped(),
        "disabling recording preserves existing history"
    );
    assert!(show.activate());
    window.set_default_size(1120, 800);
    wait("both visible panels share equal width", || {
        places.orientation() == gtk::Orientation::Horizontal
            && history.is_mapped()
            && favorites.is_mapped()
            && favorites.width() > 0
            && favorites.width().abs_diff(history.width()) <= 1
            && favorites.width() <= 480
            && centered(places.upcast_ref())
    });
    window.set_default_size(620, 680);
    wait("narrow window stacks both panels", || {
        places.orientation() == gtk::Orientation::Vertical
    });
    assert!(centered(&prefs));
    let add_folder = || {
        find("favorite-add-folder")
            .downcast::<gtk::Button>()
            .unwrap()
            .emit_clicked();
        let picker = || {
            gtk::Window::list_toplevels()
                .into_iter()
                .filter_map(|widget| widget.downcast::<gtk::Window>().ok())
                .find(|dialog| {
                    dialog.is_active() && dialog.title().as_deref() == Some("Add Favorite Folder")
                })
        };
        wait("native favorite folder chooser", || picker().is_some());
        let dialog = picker().unwrap();
        development_features::native_key("ctrl+l");
        wait("favorite location entry", || {
            gtk::prelude::GtkWindowExt::focus(&dialog)
                .is_some_and(|widget| widget.is::<gtk::Editable>())
        });
        gtk::prelude::GtkWindowExt::focus(&dialog)
            .and_downcast::<gtk::Editable>()
            .unwrap()
            .set_text(photos.path().to_str().unwrap());
        development_features::native_key("Return");
        wait("folder chooser completed", || !dialog.is_visible());
    };
    add_folder();
    wait("favorite folder is stored", || {
        std::fs::read_to_string(&store).unwrap().lines().count() == 2
    });
    let document = std::fs::read_to_string(&store).unwrap();
    add_folder();
    assert_eq!(std::fs::read_to_string(&store).unwrap(), document);
    let row = |label: &str| {
        widgets(&favorites)
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Button>().ok())
            .find(|button| {
                button.widget_name() == "open-favorite-folder"
                    && button
                        .child()
                        .and_downcast::<gtk::Label>()
                        .is_some_and(|child| child.text() == label)
            })
            .unwrap()
    };
    let title = find("favorite-browser-title")
        .downcast::<gtk::Label>()
        .unwrap();
    let status = find("favorite-browser-status")
        .downcast::<gtk::Label>()
        .unwrap();
    let list = find("favorite-browser-entries")
        .downcast::<gtk::ListView>()
        .unwrap();
    let size = || list.model().unwrap().n_items();
    let activate = |index: u32| list.emit_by_name::<()>("activate", &[&index]);
    let first = || {
        widgets(list.upcast_ref())
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
            .find(|label| label.is_mapped())
            .is_some_and(|label| label.text() == "...")
    };
    row("Empty").emit_clicked();
    wait("empty folder feedback without opening media", || {
        list.is_mapped()
            && status.label() == "No folders or supported media"
            && size() == 1
            && first()
    });
    activate(0);
    wait("empty root returns to Favorites", || !list.is_mapped());
    let request_removal = || {
        row("Empty")
            .next_sibling()
            .unwrap()
            .next_sibling()
            .and_downcast::<gtk::Button>()
            .unwrap()
            .emit_clicked();
        let confirm = || {
            gtk::Window::list_toplevels()
                .into_iter()
                .filter_map(|dialog| dialog.downcast::<adw::MessageDialog>().ok())
                .find(|dialog| {
                    dialog.is_visible() && dialog.heading().as_deref() == Some("Remove Favorite?")
                })
        };
        wait("bookmark removal asks for confirmation", || {
            confirm().is_some()
        });
        let dialog = confirm().unwrap();
        assert!(dialog.body().contains(empty.path().to_str().unwrap()));
        assert!(dialog.body().contains("will remain on disk"));
        dialog
    };
    let cancelled = request_removal();
    cancelled.response("cancel");
    cancelled.close();
    assert_eq!(std::fs::read_to_string(&store).unwrap(), document);
    let removed = request_removal();
    removed.response("remove");
    removed.close();
    assert!(empty.path().is_dir());
    assert_eq!(std::fs::read_to_string(&store).unwrap().lines().count(), 1);
    wait("bookmark removal announces the change", || {
        widgets(window.upcast_ref())
            .iter()
            .filter_map(|widget| widget.downcast_ref::<gtk::Label>())
            .any(|label| label.text() == "Favorite removed")
    });
    let favorite = photos.path().file_name().unwrap().to_str().unwrap();
    row(favorite).emit_clicked();
    wait("favorite root lists Back, folder and media", || {
        list.is_mapped() && title.text() == favorite && size() == 3 && first()
    });
    assert!(!selected(&window, "root.png"));
    activate(1);
    wait("subfolder lists Back, child, photos, GIF and video", || {
        title.text() == "Album" && size() == 6
    });
    activate(1);
    wait("nested child lists Back and its own photo", || {
        title.text() == "Child" && size() == 2
    });
    activate(0);
    wait("Back restores the previous directory", || {
        title.text() == "Album" && size() == 6
    });
    activate(0);
    wait("Back restores the original favorite", || {
        title.text() == favorite && size() == 3
    });
    activate(0);
    wait("Back from the original favorite stays in Favorites", || {
        !list.is_mapped()
    });
    row(favorite).emit_clicked();
    wait("favorite can be opened again", || {
        list.is_mapped() && size() == 3
    });
    activate(1);
    wait("subfolder available after reentering the root", || {
        title.text() == "Album" && size() == 6
    });
    std::fs::rename(nested.join("Child"), photos.path().join("Moved")).unwrap();
    std::os::unix::fs::symlink(empty.path(), nested.join("Child")).unwrap();
    activate(1);
    wait("stale symlinked child is rejected and retains Back", || {
        title.text() == "Child"
            && status.is_visible()
            && status.label().starts_with("Could not open")
            && size() == 1
    });
    activate(0);
    wait("Back recovers after a failed folder request", || {
        title.text() == "Album" && size() == 5
    });
    activate(2);
    wait(
        "explicit second photo opens into its immediate four-item catalog",
        || {
            selected(&window, "2.png")
                && window
                    .title()
                    .is_some_and(|title| title.contains("4 candidates"))
        },
    );
    window
        .lookup_action("previous-media")
        .unwrap()
        .activate(None);
    wait(
        "same-window navigation goes to the first photo in the selected folder",
        || selected(&window, "1.png"),
    );
    window.close();
    eprintln!(
        "PASS all empty-state panel combinations, favorite persistence, nested and empty browsing, exact selected media and its immediate catalog"
    );
}

pub(super) fn run_shortcuts(app: &adw::Application) {
    use adw::prelude::MessageDialogExt;
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("photo.png");
    std::fs::write(&source, b"controlled photo").unwrap();
    let config = glib::user_config_dir().join("pivra");
    std::fs::create_dir_all(&config).unwrap();
    let saved = config.join("shortcuts.conf");
    std::fs::write(&saved, b"unknown\tF6\nrotate\tEscape\ninfo\t<Control>s\n").unwrap();
    let file = input::OpenedFile::from_file(&gio::File::for_path(&source)).unwrap();
    window::build(app, &Default::default(), Some(file));
    let owner = app
        .active_window()
        .and_downcast::<adw::ApplicationWindow>()
        .unwrap();
    let named = |widget: &gtk::Widget, name: &str| {
        widgets(widget)
            .into_iter()
            .find(|w| w.widget_name() == name)
            .unwrap()
    };
    let picture = named(owner.upcast_ref(), "image-crop-overlay")
        .parent()
        .and_downcast::<gtk::Overlay>()
        .unwrap()
        .child()
        .and_downcast::<gtk::Picture>()
        .unwrap();
    let size = || {
        picture
            .paintable()
            .map(|p| (p.intrinsic_width(), p.intrinsic_height()))
    };
    let prefs = named(owner.upcast_ref(), "keyboard-shortcuts-button")
        .downcast::<gtk::Button>()
        .unwrap();
    let dialog = |name: &str| {
        wait("shortcut preferences window mapped", || {
            gtk::Window::list_toplevels()
                .iter()
                .any(|w| w.widget_name() == name && w.is_visible())
        });
        gtk::Window::list_toplevels()
            .into_iter()
            .find(|w| w.widget_name() == name && w.is_visible())
            .and_downcast::<adw::MessageDialog>()
            .unwrap()
    };
    wait("controlled photo ready", || {
        owner.is_active() && size() == Some((64, 32))
    });
    let open_menu = || {
        owner.present();
        wait("viewer active before context menu", || owner.is_active());
        let gesture = picture
            .observe_controllers()
            .iter::<glib::Object>()
            .filter_map(Result::ok)
            .filter_map(|controller| controller.downcast::<gtk::GestureClick>().ok())
            .find(|gesture| gesture.button() == 3)
            .unwrap();
        gesture.emit_by_name::<()>("pressed", &[&1i32, &30f64, &30f64]);
        let menu = named(picture.upcast_ref(), "media-context-menu")
            .downcast::<gtk::Popover>()
            .unwrap();
        wait("context menu is mapped", || menu.is_mapped());
        menu
    };
    let hint = |menu: &gtk::Popover, row: &str| {
        let row: gtk::Widget = named(menu.upcast_ref(), row);
        let label = named(&row, "context-menu-shortcut")
            .downcast::<gtk::Label>()
            .unwrap();
        label.get_visible().then(|| label.text().to_string())
    };
    let menu = open_menu();
    assert_eq!(
        hint(&menu, "context-action-media-info").as_deref(),
        Some("(Ctrl+S)")
    );
    assert_eq!(
        hint(&menu, "context-action-rename-media").as_deref(),
        Some("(F2)")
    );
    assert!(
        !widgets(menu.upcast_ref())
            .iter()
            .any(|widget| widget.widget_name() == "context-action-save-image-as")
    );
    assert!(
        !widgets(menu.upcast_ref())
            .iter()
            .any(|widget| widget.widget_name() == "context-action-export-image")
    );
    assert_eq!(hint(&menu, "context-action-save-image"), None);
    assert_eq!(
        hint(&menu, "context-action-clockwise").as_deref(),
        Some("(R)")
    );
    menu.popdown();
    owner.present();
    wait("viewer active before opening shortcut preferences", || {
        owner.is_active()
    });
    prefs.emit_clicked();
    let settings = dialog("keyboard-shortcuts-dialog");
    wait("shortcut dialog provides room for action labels", || {
        settings.width() >= 500
    });
    let saved_shortcut = named(settings.upcast_ref(), "shortcut-edit-save")
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    assert!(widgets(&saved_shortcut).iter().any(|widget| {
        widget
            .downcast_ref::<gtk::Label>()
            .is_some_and(|label| label.text().contains("Unassigned"))
    }));
    let edit = named(settings.upcast_ref(), "shortcut-edit-rotate")
        .downcast::<gtk::Button>()
        .unwrap();
    edit.emit_clicked();
    let capture = dialog("shortcut-capture-dialog");
    wait("shortcut capture owns input", || capture.is_active());
    development_features::native_key("s");
    wait("conflict refusal names the action", || {
        capture.body().contains("Save Video Frame")
    });
    assert!(!capture.is_response_enabled("apply"));
    development_features::native_key("j");
    wait("new shortcut can be applied", || {
        capture.is_response_enabled("apply")
    });
    widgets(capture.upcast_ref())
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Button>().ok())
        .find(|button| button.label().as_deref() == Some("Apply"))
        .unwrap()
        .emit_clicked();
    assert_eq!(
        std::fs::read_to_string(saved.clone()).unwrap().trim(),
        "info\t<Control>s\nrotate\tj"
    );
    settings.close();
    wait("viewer receives input again", || owner.is_active());
    let menu = open_menu();
    assert_eq!(
        hint(&menu, "context-action-clockwise").as_deref(),
        Some("(J)")
    );
    menu.popdown();
    owner.present();
    wait("viewer active after updated menu closes", || {
        owner.is_active() && !menu.is_mapped()
    });
    picture.set_focusable(true);
    assert!(picture.grab_focus());
    development_features::native_key("r");
    development_features::native_key("j");
    wait("new shortcut replaces the old dispatch", || {
        size() == Some((32, 64))
    });
    let header = named(owner.upcast_ref(), "pivra-header")
        .downcast::<adw::HeaderBar>()
        .unwrap();
    let entry = gtk::Entry::new();
    header.pack_start(&entry);
    wait("entry mapped", || entry.is_mapped());
    assert!(entry.grab_focus());
    development_features::native_key("j");
    wait("native text editing keeps reassigned key", || {
        entry.text() == "j"
    });
    assert_eq!(size(), Some((32, 64)));
    header.remove(&entry);
    prefs.emit_clicked();
    let settings = dialog("keyboard-shortcuts-dialog");
    named(settings.upcast_ref(), "shortcut-reset-all")
        .downcast::<gtk::Button>()
        .unwrap()
        .emit_clicked();
    settings.close();
    wait("viewer receives default input", || owner.is_active());
    assert_eq!(std::fs::read_to_string(saved).unwrap(), "");
    let menu = open_menu();
    assert_eq!(
        hint(&menu, "context-action-media-info").as_deref(),
        Some("(I)")
    );
    let (key, modifiers) = gtk::accelerator_parse("<Control><Shift>s").unwrap();
    let expected = format!("({})", gtk::accelerator_get_label(key, modifiers));
    assert_eq!(
        hint(&menu, "context-action-save-image-as").as_deref(),
        Some(expected.as_str())
    );
    assert_eq!(
        hint(&menu, "context-action-save-image").as_deref(),
        Some("(Ctrl+S)")
    );
    assert_eq!(
        hint(&menu, "context-action-clockwise").as_deref(),
        Some("(R)")
    );
    menu.popdown();
    owner.present();
    wait("viewer active after reset menu closes", || {
        owner.is_active()
    });
    picture.set_focusable(true);
    assert!(picture.grab_focus());
    development_features::native_key("r");
    wait("default shortcut restored", || size() == Some((64, 32)));
    owner.close();
    eprintln!(
        "PASS editable shortcuts, named conflict, saved overrides, native text isolation and reset"
    );
}
