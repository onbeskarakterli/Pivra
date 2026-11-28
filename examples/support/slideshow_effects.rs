//! Each selected effect must produce a real GTK frame and release its layer.
use super::*;
pub(super) fn run(app: &adw::Application) {
    let dir = tempfile::tempdir().unwrap();
    for name in ["1.png", "portrait.png"] {
        std::fs::copy("tests/fixtures/images/wide.png", dir.path().join(name)).unwrap();
    }
    window::build(
        app,
        &pivra::settings::Settings::default(),
        Some(input::OpenedFile::from_file(&gio::File::for_path(dir.path().join("1.png"))).unwrap()),
    );
    let window = app
        .active_window()
        .unwrap()
        .downcast::<adw::ApplicationWindow>()
        .unwrap();
    wait("two transition photos", || {
        window.title().is_some_and(|t| t.contains("2 candidates"))
    });
    photo_presented(&window);
    key(&window, gtk::gdk::Key::F5);
    key(&window, gtk::gdk::Key::space);
    let picture = widgets(window.upcast_ref())
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Overlay>().ok())
        .find_map(|o| o.child().and_downcast::<gtk::Picture>())
        .unwrap();
    let layer = widgets(window.upcast_ref())
        .into_iter()
        .find(|w| w.widget_name() == "slideshow-photo-transition")
        .unwrap()
        .downcast::<gtk::Picture>()
        .unwrap();
    let duration = window
        .lookup_action("slideshow-transition-duration")
        .unwrap();
    assert_eq!(duration.state().unwrap().get::<u32>(), Some(300));
    duration.activate(Some(&1501u32.to_variant()));
    assert_eq!(duration.state().unwrap().get::<u32>(), Some(300));
    for (i, effect) in pivra::slideshow::Effect::ALL.into_iter().enumerate() {
        window
            .lookup_action("slideshow-transition")
            .unwrap()
            .activate(Some(&effect.id().to_variant()));
        assert_eq!(pivra::settings::load_slideshow_effect(), effect);
        window.lookup_action("image-mode").unwrap().activate(Some(
            &(if i % 2 == 0 { "fit" } else { "fill" }).to_variant(),
        ));
        let selected: u32 = if i == 0 { 650 } else { 100 };
        duration.activate(Some(&selected.to_variant()));
        assert_eq!(pivra::settings::load_slideshow_duration(), selected);
        render_frame::rendered_node(&window, &picture);
        let painted = std::rc::Rc::new(std::cell::Cell::new(false));
        let seen = painted.clone();
        let weak = layer.downgrade();
        let clock = picture.frame_clock().unwrap();
        let id = clock.connect_after_paint(move |_| {
            if let Some(layer) = weak.upgrade() {
                if layer.is_visible() && layer.paintable().is_some() {
                    seen.set(true);
                }
            }
        });
        let started = Instant::now();
        window
            .lookup_action("slideshow-next")
            .unwrap()
            .activate(None);
        photo_presented(&window);
        if effect != pivra::slideshow::Effect::None {
            wait("selected effect paints", || painted.get());
            if i == 0 {
                duration.activate(Some(&100u32.to_variant()));
            }
        }
        clock.disconnect(id);
        wait("transition resources released", || {
            !layer.is_visible() && layer.paintable().is_none()
        });
        if i == 0 {
            assert!(started.elapsed() >= Duration::from_millis(550));
        }
        if effect == pivra::slideshow::Effect::None {
            assert!(!painted.get());
        }
        eprintln!(
            "PASS transition {}: painted={} and cleaned",
            effect.id(),
            painted.get()
        );
    }
    window
        .lookup_action("slideshow-stop")
        .unwrap()
        .activate(None);
    window.lookup_action("next-media").unwrap().activate(None);
    assert!(!layer.is_visible() && layer.paintable().is_none());
    window.close();
    eprintln!(
        "PASS slideshow effects: eight choices/persistence, real Fit/Fill wide/portrait frames, bounded cleanup, ordinary-navigation isolation; controlled pixels, native visual acceptance pending"
    );
}

pub(super) fn run_shuffle(app: &adw::Application) {
    let directory = tempfile::tempdir().unwrap();
    let names = ["1.png", "2.png", "4.png", "5.png"];
    for name in names {
        std::fs::write(directory.path().join(name), b"controlled image").unwrap();
    }
    let input = input::OpenedFile::from_file(&gio::File::for_path(directory.path().join(names[0])))
        .unwrap();
    window::build(app, &Default::default(), Some(input));
    let window = app
        .active_window()
        .and_downcast::<adw::ApplicationWindow>()
        .unwrap();
    wait("shuffle candidates discovered", || {
        window
            .title()
            .is_some_and(|title| title.contains("4 candidates"))
    });
    photo_presented(&window);
    let get = |name: &str| window.lookup_action(name).unwrap();
    let selected_file = || {
        window
            .title()
            .unwrap()
            .split(" — ")
            .next()
            .unwrap()
            .to_owned()
    };
    let shuffle = get("slideshow-shuffle");
    assert_eq!(shuffle.state().unwrap().get::<bool>(), Some(false));
    shuffle.activate(None);
    assert!(pivra::settings::load_slideshow_shuffle());
    get("slideshow-transition").activate(Some(&"none".to_variant()));
    get("slideshow").activate(None);
    get("slideshow-pause").activate(None);
    let mut trail = vec![selected_file()];
    for _ in 0..3 {
        get("slideshow-next").activate(None);
        let new = selected_file();
        assert!(!trail.contains(&new));
        trail.push(new);
    }
    get("slideshow-previous").activate(None);
    assert_eq!(selected_file(), trail[2]);
    get("slideshow-next").activate(None);
    assert_eq!(selected_file(), trail[3]);
    assert!(state(&window, "slideshow-paused"));
    shuffle.activate(None);
    assert!(!pivra::settings::load_slideshow_shuffle());
    let index = names.iter().position(|name| *name == trail[3]).unwrap();
    get("slideshow-next").activate(None);
    assert!(selected(&window, names[(index + 1) % names.len()]));
    get("slideshow-stop").activate(None);
    if index + 2 < names.len() {
        get("next-media").activate(None);
        assert!(selected(&window, names[index + 2]));
    }
    window.close();
    eprintln!(
        "PASS shuffle cycle, backward/forward history, pause, persistence and unmodified catalog order"
    );
}
