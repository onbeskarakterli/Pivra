//! Stateless picture presentation; callers retain their existing transforms.
use super::{actual_paintable, present};
use gtk::{gio, prelude::*};
use pivra::viewing::{Resampling, Transform, ViewMode};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

pub(super) fn manual(
    picture: &gtk::Picture,
    texture: &gtk::gdk::Texture,
    transform: Rc<RefCell<Transform>>,
    mode: ViewMode,
    action: &gio::SimpleAction,
    filter: Rc<Cell<Resampling>>,
) {
    picture.set_overflow(gtk::Overflow::Hidden);
    picture.set_content_fit(gtk::ContentFit::Fill);
    if let Some(current) = picture
        .paintable()
        .and_then(|p| p.downcast::<actual_paintable::ActualPaintable>().ok())
        .filter(|p| p.has_transform(&transform) && p.has_texture(texture))
    {
        current.invalidate_contents();
    } else {
        picture.set_paintable(Some(&actual_paintable::ActualPaintable::transformed(
            texture,
            transform.clone(),
            mode,
            filter,
        )));
    }
    super::zoom_feedback::changed(picture, &transform.borrow(), action);
}

/// Keep a single transformed paintable for all frames of one animation.
pub(in super::super) fn present_animation_frame(
    picture: &gtk::Picture,
    texture: &gtk::gdk::Texture,
    id: &str,
    transform: Rc<RefCell<Transform>>,
    filter: Rc<Cell<Resampling>>,
) {
    let mode = ViewMode::from_id(id).unwrap_or(ViewMode::Actual);
    if let Some(current) = picture
        .paintable()
        .and_then(|p| p.downcast::<actual_paintable::ActualPaintable>().ok())
        .filter(|p| p.has_transform(&transform))
    {
        // Manual zoom lives in Transform, not in the incoming frame texture.
        current.set_mode(mode);
        current.update_texture(texture);
        return;
    }
    picture.set_overflow(gtk::Overflow::Hidden);
    picture.set_content_fit(gtk::ContentFit::Fill);
    picture.set_paintable(Some(&actual_paintable::ActualPaintable::transformed(
        texture, transform, mode, filter,
    )));
}

pub(in super::super) fn present_filtered(
    picture: &gtk::Picture,
    texture: Option<&gtk::gdk::Texture>,
    id: &str,
    transform: Rc<RefCell<Transform>>,
    filter: Rc<Cell<Resampling>>,
) {
    let mode = ViewMode::from_id(id).unwrap_or(ViewMode::Actual);
    let edit = texture.map(|texture| actual_paintable::displayed_edit(picture, texture));
    if edit.unwrap_or_default() == Default::default()
        && id != "manual"
        && transform.borrow().manual_baseline().is_none()
        && filter.get() == Resampling::Smooth
        && mode != ViewMode::Actual
    {
        present(picture, texture, mode);
        return;
    }
    let Some(texture) = texture else {
        return;
    };
    if let Some(current) = picture
        .paintable()
        .and_then(|p| p.downcast::<actual_paintable::ActualPaintable>().ok())
        .filter(|p| p.has_transform(&transform) && p.has_texture(texture))
    {
        current.set_mode(mode);
        current.invalidate_contents();
        return;
    }
    picture.set_overflow(gtk::Overflow::Hidden);
    picture.set_content_fit(gtk::ContentFit::Fill);
    picture.set_paintable(Some(&actual_paintable::ActualPaintable::transformed(
        texture, transform, mode, filter,
    )));
}

pub(super) fn remember(window: &adw::ApplicationWindow, path: &std::path::Path) {
    if let Some(record) = window.lookup_action("record-recent-media") {
        record.activate(Some(&gio::File::for_path(path).uri().to_variant()));
    }
}

pub(super) fn remember_video(
    window: &adw::ApplicationWindow,
    media: &gtk::MediaFile,
    path: &std::path::Path,
) {
    if window.lookup_action("record-recent-media").is_none() {
        return;
    }
    let owner = window.downgrade();
    let path = path.to_owned();
    let recorded = Rc::new(Cell::new(false));
    let record = Rc::new(move |media: &gtk::MediaFile| {
        if recorded.get()
            || !media.is_prepared()
            || !media.has_video()
            || media.error().is_some()
            || media.intrinsic_width() <= 0
            || media.intrinsic_height() <= 0
        {
            return;
        }
        let Some(window) = owner.upgrade().filter(|window| window.is_visible()) else {
            return;
        };
        let current = window
            .lookup_action("context-media")
            .and_then(|action| action.state());
        if current.as_ref().and_then(|value| value.str())
            == Some(gio::File::for_path(&path).uri().as_str())
        {
            recorded.set(true);
            remember(&window, &path);
        }
    });
    let ready = record.clone();
    media.connect_notify_local(Some("prepared"), move |media, _| ready(media));
    let ready = record.clone();
    media.connect_invalidate_size(move |media| ready(media));
    record(media);
}
