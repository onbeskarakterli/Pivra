//! Publish the effective zoom state independently of wheel input preferences.
use gtk::{gdk, gio, glib, prelude::*};
use pivra::viewing::Transform;
use std::{cell::RefCell, rc::Rc};

const ACTION: &str = "image-zoomed";

pub(super) fn install(
    window: &adw::ApplicationWindow,
    mode: &gio::SimpleAction,
    photo: (&gtk::Picture, &Rc<RefCell<Transform>>),
    video: (&gtk::Picture, &Rc<RefCell<Transform>>),
) {
    let state = gio::SimpleAction::new_stateful(ACTION, None, &false.to_variant());
    state.set_enabled(false);
    window.add_action(&state);

    let weak = state.downgrade();
    mode.connect_notify_local(Some("state"), move |mode, _| {
        if mode
            .state()
            .is_none_or(|value| value.str() != Some("manual"))
            && let Some(state) = weak.upgrade()
        {
            set(&state, false);
        }
    });
    let photos = (photo.0.downgrade(), photo.1.clone());
    let videos = (video.0.downgrade(), video.1.clone());
    let weak = state.downgrade();
    let refresh = move || {
        let Some(action) = weak.upgrade() else { return };
        let zoomed = videos
            .0
            .upgrade()
            .filter(|picture| picture.is_mapped())
            .map_or_else(
                || {
                    photos
                        .0
                        .upgrade()
                        .is_some_and(|picture| effective(&picture, &photos.1.borrow()))
                },
                |picture| effective(&picture, &videos.1.borrow()),
            );
        set(&action, zoomed);
    };
    let handler = Rc::new(RefCell::new(
        None::<(gdk::FrameClock, glib::SignalHandlerId)>,
    ));
    let active = handler.clone();
    window.connect_realize(move |window| {
        if let Some(clock) = window.frame_clock() {
            let refresh = refresh.clone();
            // The viewport has its new allocation after GTK's layout handler.
            let id = clock.connect_local("layout", true, move |_| {
                refresh();
                None
            });
            active.replace(Some((clock, id)));
        }
    });
    window.connect_unrealize(move |_| {
        if let Some((clock, id)) = handler.take() {
            clock.disconnect(id);
        }
    });
}

fn effective(picture: &gtk::Picture, transform: &Transform) -> bool {
    picture.paintable().is_some_and(|paintable| {
        transform.is_zoomed(
            (
                f64::from(paintable.intrinsic_width()),
                f64::from(paintable.intrinsic_height()),
            ),
            (f64::from(picture.width()), f64::from(picture.height())),
        )
    })
}

pub(super) fn changed(picture: &gtk::Picture, transform: &Transform) {
    if let Some(root) = picture.root().and_downcast::<adw::ApplicationWindow>()
        && let Some(action) = root
            .lookup_action(ACTION)
            .and_downcast::<gio::SimpleAction>()
    {
        set(&action, effective(picture, transform));
    }
}

fn set(action: &gio::SimpleAction, zoomed: bool) {
    if action.state().and_then(|state| state.get::<bool>()) != Some(zoomed) {
        action.set_state(&zoomed.to_variant());
    }
}
