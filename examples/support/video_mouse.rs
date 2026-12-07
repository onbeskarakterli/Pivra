//! Real X11 input on a production window, using stock GTK video and a fixture photo.
use super::*;
use std::{cell::Cell, process::Command, rc::Rc};

pub(super) fn click(
    window: &adw::ApplicationWindow,
    target: &gtk::Widget,
    button: &str,
    count: &str,
) {
    let bounds = target.compute_bounds(window).expect("input target bounds");
    let x = (bounds.x() + bounds.width() / 2.).round();
    let y = (bounds.y() + bounds.height() / 2.).round();
    assert!(
        window
            .pick(x.into(), y.into(), gtk::PickFlags::DEFAULT)
            .is_some_and(|w| w == *target || w.is_ancestor(target)),
        "input target at {x},{y}: {}",
        target.widget_name()
    );
    let active = Command::new("xdotool")
        .arg("getactivewindow")
        .output()
        .unwrap();
    assert!(active.status.success());
    let xid = std::str::from_utf8(&active.stdout).unwrap().trim();
    assert!(
        Command::new("xdotool")
            .args([
                "mousemove",
                "--window",
                xid,
                &x.to_string(),
                &y.to_string(),
                "click",
                "--repeat",
                count,
                "--delay",
                if matches!(button, "4" | "5") {
                    "0"
                } else {
                    "60"
                },
                button,
            ])
            .status()
            .unwrap()
            .success()
    );
}

pub(super) fn run(app: &adw::Application) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("2.mp4");
    let photo = folder.path().join("1.png");
    let video = std::env::args().find(|a| a.ends_with(".mp4")).unwrap();
    std::fs::copy(video, &path).unwrap();
    std::fs::copy("tests/fixtures/images/wide.png", &photo).unwrap();
    std::fs::copy(&photo, folder.path().join("3-photo.png")).unwrap();
    window::build(
        app,
        &Default::default(),
        Some(input::OpenedFile::from_file(&gio::File::for_path(path)).unwrap()),
    );
    let window = app
        .active_window()
        .and_downcast::<adw::ApplicationWindow>()
        .unwrap();
    let contents = || widgets(window.upcast_ref());
    let video = contents()
        .into_iter()
        .find(|w| w.widget_name() == "video-content")
        .unwrap();
    wait("video frame and active window", || {
        video.is_mapped()
            && window.is_active()
            && video
                .downcast_ref::<gtk::Picture>()
                .unwrap()
                .paintable()
                .is_some_and(|p| p.intrinsic_width() > 0)
    });
    let play = contents()
        .into_iter()
        .filter(|w| w.is_mapped())
        .filter_map(|w| w.downcast::<gtk::Button>().ok())
        .find(|b| b.icon_name().as_deref() == Some("media-playback-pause-symbolic"))
        .expect("video play control");
    let playing = || play.icon_name().as_deref() == Some("media-playback-pause-symbolic");
    // Exercise a setting longer than the legacy hard-coded 300 ms.
    video.settings().set_gtk_double_click_time(700);
    let settled = || {
        let until = Instant::now() + Duration::from_millis(900);
        wait("multi-click interval elapsed", || Instant::now() >= until);
    };
    click(&window, &video, "1", "1");
    wait("video single click pauses", || !playing());
    click(&window, &video, "1", "1");
    wait("video single click resumes", playing);
    assert!(!window.is_fullscreen());

    let changed = Rc::new(Cell::new(0));
    let samples = changed.clone();
    let previous = std::cell::RefCell::new(play.icon_name());
    let id = play.connect_icon_name_notify(move |button| {
        let before = previous.replace(button.icon_name());
        if before != button.icon_name() {
            samples.set(samples.get() + 1);
        }
    });
    click(&window, &video, "1", "1");
    let second = Instant::now() + Duration::from_millis(390);
    wait("past old timeout before second click", || {
        Instant::now() >= second
    });
    assert!(playing());
    click(&window, &video, "1", "1");
    wait("video double click enters fullscreen", || {
        window.is_fullscreen()
    });
    settled();
    assert!(playing());
    assert_eq!(changed.get(), 0, "double click changed playback");

    click(&window, &video, "1", "1");
    wait("fullscreen single click pauses", || !playing());
    click(&window, &video, "1", "1");
    wait("fullscreen single click resumes", playing);
    assert!(window.is_fullscreen());

    changed.set(0);
    click(&window, &video, "1", "2");
    wait("video double click exits fullscreen", || {
        !window.is_fullscreen()
    });
    settled();
    assert!(playing());
    assert_eq!(changed.get(), 0, "exit double click changed playback");
    play.disconnect(id);

    // A transport button also restores an explicit keyboard focus target.
    click(&window, play.upcast_ref(), "1", "1");
    wait("playback button pauses", || !playing());
    settled();
    assert!(
        !playing(),
        "playback button click also reached the video surface"
    );
    development_features::native_key("space");
    wait("playback keyboard control resumes", playing);

    click(&window, &video, "3", "1");
    wait("video context menu mapped", || {
        widgets(&video)
            .iter()
            .any(|w| w.is::<gtk::Popover>() && w.is_mapped())
    });
    assert!(
        widgets(&video)
            .iter()
            .any(|w| w.widget_name() == "context-action-context-playback")
    );
    development_features::native_key("Escape");
    wait("menu dismissed", || {
        window.is_active()
            && widgets(&video)
                .iter()
                .all(|w| !w.is::<gtk::Popover>() || !w.is_mapped())
    });
    window
        .lookup_action("open-file")
        .unwrap()
        .activate(Some(&gio::File::for_path(photo).uri().to_variant()));
    photo_presented(&window);
    wait("three-file stock playback catalog", || {
        window
            .title()
            .is_some_and(|title| title.contains("3 candidates"))
    });
    let step = |name| window.lookup_action(name).unwrap().activate(None);
    for _ in 0..4 {
        step("next-media");
        wait("stock video playing from previous photo", || {
            video.is_mapped() && playing()
        });
        step("previous-media");
        wait("playing video retires to previous photo", || {
            selected(&window, "1.png") && !video.is_mapped()
        });
        photo_presented(&window);
        step("next-media");
        wait("stock video playing again", || {
            video.is_mapped() && playing()
        });
        step("next-media");
        wait("playing video retires to next photo", || {
            selected(&window, "3-photo.png") && !video.is_mapped()
        });
        photo_presented(&window);
        step("previous-media");
        wait("stock video playing from next photo", || {
            video.is_mapped() && playing()
        });
        step("previous-media");
        wait("stock video retires before next iteration", || {
            selected(&window, "1.png") && !video.is_mapped()
        });
        photo_presented(&window);
    }
    eprintln!("PASS 12 stock playing-video to photo transitions (8 previous, 4 next)");
    let picture = contents()
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Overlay>().ok())
        .find_map(|o| o.child().and_downcast::<gtk::Picture>())
        .unwrap();
    click(&window, picture.upcast_ref(), "1", "1");
    settled();
    assert!(
        !window.is_fullscreen(),
        "photo single click changed fullscreen"
    );
    click(&window, picture.upcast_ref(), "1", "2");
    wait("photo double click enters fullscreen", || {
        window.is_fullscreen()
    });
    settled();
    click(&window, picture.upcast_ref(), "1", "2");
    wait("photo double click exits fullscreen", || {
        !window.is_fullscreen()
    });
    window.close();
    eprintln!(
        "PASS real X11 video single/double click, no stray playback, context menu, keyboard/transport and photo clicks"
    );
}

pub(super) fn wheel_boundaries(app: &adw::Application) {
    let source = std::env::args().find(|arg| arg.ends_with(".mp4")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("1.mp4");
    let last = dir.path().join("2.mp4");
    std::fs::copy(&source, &first).unwrap();
    std::fs::copy(&source, &last).unwrap();
    let single = tempfile::tempdir().unwrap();
    let only = single.path().join("only.mp4");
    std::fs::copy(&source, &only).unwrap();
    window::build(
        app,
        &Default::default(),
        Some(input::OpenedFile::from_file(&gio::File::for_path(&first)).unwrap()),
    );
    let window = app
        .active_window()
        .and_downcast::<adw::ApplicationWindow>()
        .unwrap();
    let video: gtk::Picture = widgets(window.upcast_ref())
        .into_iter()
        .find(|w| w.widget_name() == "video-content")
        .unwrap()
        .downcast()
        .unwrap();
    let bar = widgets(window.upcast_ref())
        .into_iter()
        .find(|w| w.widget_name() == "video-speed-button")
        .unwrap()
        .parent()
        .unwrap();
    let controls = widgets(&bar);
    let timeline = controls
        .iter()
        .filter_map(|w| w.downcast_ref::<gtk::Scale>())
        .find(|s| s.adjustment().step_increment() == 0.001)
        .unwrap();
    let button = |tip: &str| {
        controls
            .iter()
            .filter_map(|w| w.downcast_ref::<gtk::Button>())
            .find(|b| b.tooltip_text().as_deref() == Some(tip))
            .unwrap()
    };
    let play = widgets(&bar)
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Button>().ok())
        .find(|b| {
            matches!(
                b.icon_name().as_deref(),
                Some("media-playback-start-symbolic" | "media-playback-pause-symbolic")
            )
        })
        .unwrap();
    let playing = || play.icon_name().as_deref() == Some("media-playback-pause-symbolic");
    let injected = Rc::new(Cell::new(0));
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
    let count = injected.clone();
    scroll.connect_scroll(move |_, _, dy| {
        if dy != 0. {
            count.set(count.get() + 1);
        }
        glib::Propagation::Proceed
    });
    window.add_controller(scroll);
    let implicit = Rc::new(Cell::new(0));
    let seeks = implicit.clone();
    timeline.connect_change_value(move |_, _, _| {
        seeks.set(seeks.get() + 1);
        glib::Propagation::Proceed
    });
    let wheel = |target: &gtk::Widget, button: &str, events: usize| {
        let before = injected.get();
        let sent = if events == 100 { 110 } else { events };
        click(&window, target, button, &sent.to_string());
        wait("X11 delivered the required number of wheel events", || {
            injected.get() >= before + events
        });
        WidgetExt::display(&window).sync();
        pump();
        eprintln!(
            "WHEEL_INPUT target={} button={button} sent={sent} delivered={}",
            target.widget_name(),
            injected.get() - before
        );
    };
    let ready = |name: &str| {
        let began = Instant::now();
        wait("expected video playing with ready timeline", || {
            let ready = selected(&window, name)
                && video.is_mapped()
                && timeline.is_mapped()
                && timeline.is_sensitive()
                && playing();
            assert!(
                ready || began.elapsed() < Duration::from_secs(8),
                "waiting for {name}: title={:?} video={} timeline={} sensitive={} playing={}",
                window.title(),
                video.is_mapped(),
                timeline.is_mapped(),
                timeline.is_sensitive(),
                playing()
            );
            ready
        });
    };
    let boundary = |name, direction, action| {
        ready(name);
        eprintln!("WHEEL_BOUNDARY {name} button={direction}");
        wait("catalog boundary action disabled", || {
            !window.lookup_action(action).unwrap().is_enabled()
        });
        let shown = video.paintable().unwrap();
        let initial = timeline.value();
        wheel(video.upcast_ref(), direction, 100);
        assert!(selected(&window, name) && playing());
        assert_eq!(
            video.paintable().as_ref(),
            Some(&shown),
            "playback session replaced"
        );
        assert!(
            timeline.value() >= initial,
            "video position moved backwards"
        );
        // The timeline overlays the bottom of the picture. Changing the slider
        // via GTK's implicit scroll handler must not turn wheel input into seeks.
        let initial = timeline.value();
        let changes = implicit.get();
        wheel(timeline.upcast_ref(), direction, 100);
        assert_eq!(
            implicit.get(),
            changes,
            "implicit GTK range changes sent to video timeline"
        );
        assert!(timeline.value() >= initial);
        assert!(selected(&window, name) && playing());
        assert_eq!(video.paintable().as_ref(), Some(&shown));
    };
    boundary("1.mp4", "4", "previous-media");
    wheel(video.upcast_ref(), "5", 1);
    boundary("2.mp4", "5", "next-media");
    window
        .lookup_action("open-file")
        .unwrap()
        .activate(Some(&gio::File::for_path(only).uri().to_variant()));
    boundary("only.mp4", "4", "previous-media");
    boundary("only.mp4", "5", "next-media");
    click(&window, play.upcast_ref(), "1", "1");
    wait("paused", || !playing());
    click(&window, button("Forward 5 seconds").upcast_ref(), "1", "1");
    wait("explicit seek changed position", || timeline.value() > 0.04);
    let position = timeline.value();
    let shown = video.paintable().unwrap();
    wheel(timeline.upcast_ref(), "4", 100);
    assert_eq!(timeline.value(), position);
    assert_eq!(video.paintable().as_ref(), Some(&shown));
    assert!(!playing());
    window.close();
    eprintln!(
        "PASS {} X11 wheel events, unchanged boundary playback and intentional seeking",
        injected.get()
    );
}

pub(super) fn seek_lifecycle(app: &adw::Application) {
    let source =
        std::path::PathBuf::from(std::env::args().find(|arg| arg.ends_with(".mp4")).unwrap());
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("1.mp4");
    let second = dir.path().join("2.webm");
    std::fs::copy(&source, &first).unwrap();
    std::fs::copy(source.with_extension("webm"), &second).unwrap();
    std::fs::copy(
        "tests/fixtures/images/wide.png",
        dir.path().join("3-photo.png"),
    )
    .unwrap();
    for cycle in 1..=4 {
        window::build(
            app,
            &Default::default(),
            Some(input::OpenedFile::from_file(&gio::File::for_path(&second)).unwrap()),
        );
        let window = app
            .active_window()
            .and_downcast::<adw::ApplicationWindow>()
            .unwrap();
        runtime_provenance(&window);
        let controls = widgets(window.upcast_ref())
            .into_iter()
            .find(|w| w.widget_name() == "video-speed-button")
            .unwrap()
            .parent()
            .unwrap();
        let timeline = widgets(&controls)
            .into_iter()
            .filter_map(|w| w.downcast::<gtk::Scale>().ok())
            .find(|scale| scale.adjustment().step_increment() == 0.001)
            .unwrap();
        let video = widgets(window.upcast_ref())
            .into_iter()
            .find(|w| w.widget_name() == "video-content")
            .unwrap()
            .downcast::<gtk::Picture>()
            .unwrap();
        let action = |name| window.lookup_action(name).unwrap().activate(None);
        let ready = |name| {
            wait("video timeline and frame after navigation", || {
                selected(&window, name)
                    && timeline.is_sensitive()
                    && video.paintable().is_some_and(|p| p.intrinsic_width() > 0)
            })
        };
        let replace = |direction, name| {
            let previous = video.paintable().unwrap().downgrade();
            action(direction);
            ready(name);
            wait("retired paintable released", || {
                previous.upgrade().is_none()
            });
        };
        ready("2.webm");
        wait("initial catalog", || {
            window.title().is_some_and(|t| t.contains("3 candidates"))
        });
        for target in [0.6, 0.2, 0.8, 0.45, 0.98] {
            timeline.set_value(target);
        }
        replace("previous-media", "1.mp4");
        timeline.set_value(0.7);
        replace("next-media", "2.webm");
        timeline.set_value(0.5);
        action("next-media");
        wait("seek followed by next photo", || {
            selected(&window, "3-photo.png") && !video.is_mapped()
        });
        photo_presented(&window);
        action("previous-media");
        ready("2.webm");
        timeline.set_value(0.55);
        let weak = video.paintable().unwrap().downgrade();
        window.close();
        wait("closed video teardown", || weak.upgrade().is_none());
        eprintln!(
            "PASS SEEK_LIFECYCLE cycle={cycle} video-video=2 video-photo=1 close-after-seek=1"
        );
    }
}
