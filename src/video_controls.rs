//! Compact native video controls, separate from animated-image playback.
use super::{video_loop::Segment, video_speed::SpeedControl};
use gtk::{glib, prelude::*};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

#[derive(Clone)]
pub(super) struct Controls {
    pub bar: gtk::Box,
    play: gtk::Button,
    position: gtk::Scale,
    time: gtk::Label,
    volume: gtk::Scale,
    mute: gtk::ToggleButton,
    speed: SpeedControl,
    loop_button: gtk::ToggleButton,
    segment: Rc<Segment>,
    slideshow: Rc<Cell<bool>>,
    stream: Rc<std::cell::RefCell<Option<gtk::MediaStream>>>,
    updating: Rc<Cell<bool>>,
    scrubbing: Rc<Cell<bool>>,
    alive: Rc<Cell<bool>>,
    last_activity: Rc<Cell<Instant>>,
}

fn clock(us: i64) -> String {
    let secs = us.max(0) as u64 / 1_000_000;
    format!("{}:{:02}", secs / 60, secs % 60)
}

pub(super) fn toggle_playback(media: &impl IsA<gtk::MediaStream>) {
    if media.is_playing() {
        media.pause();
    } else {
        media.play();
    }
}

impl Controls {
    pub fn set_slideshow(&self, active: bool) {
        self.slideshow.set(active);
        self.loop_button.set_sensitive(!active);
        self.segment.suspend(active);
    }

    pub fn new(window: &adw::ApplicationWindow) -> Self {
        let stream: Rc<std::cell::RefCell<Option<gtk::MediaStream>>> = Rc::default();
        let updating = Rc::new(Cell::new(false));
        let scrubbing = Rc::new(Cell::new(false));
        let alive = Rc::new(Cell::new(true));
        let last_activity = Rc::new(Cell::new(Instant::now()));
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        bar.add_css_class("pivra-animation-controls");
        bar.set_halign(gtk::Align::Fill);
        bar.set_valign(gtk::Align::End);
        bar.set_margin_start(96);
        bar.set_margin_end(96);
        bar.set_visible(false);

        let play = gtk::Button::from_icon_name("media-playback-pause-symbolic");
        play.add_css_class("flat");
        let current = stream.clone();
        play.connect_clicked(move |_| {
            if let Some(media) = current.borrow().as_ref() {
                toggle_playback(media);
            }
        });

        // Seek buttons share the same five-second step as Ctrl+Arrow.
        let rewind = gtk::Button::from_icon_name("media-seek-backward-symbolic");
        rewind.add_css_class("flat");
        rewind.set_tooltip_text(Some("Back 5 seconds"));
        let current = stream.clone();
        rewind.connect_clicked(move |_| {
            if let Some(media) = current.borrow().as_ref() {
                if media.is_seekable() {
                    media.seek(media.timestamp().saturating_sub(5_000_000).max(0));
                }
            }
        });

        let forward = gtk::Button::from_icon_name("media-seek-forward-symbolic");
        forward.add_css_class("flat");
        forward.set_tooltip_text(Some("Forward 5 seconds"));
        let current = stream.clone();
        forward.connect_clicked(move |_| {
            if let Some(media) = current.borrow().as_ref() {
                if media.is_seekable() {
                    media.seek(
                        media
                            .timestamp()
                            .saturating_add(5_000_000)
                            .min(media.duration().max(0)),
                    );
                }
            }
        });

        let fullscreen = gtk::Button::from_icon_name("view-fullscreen-symbolic");
        fullscreen.add_css_class("flat");
        fullscreen.set_tooltip_text(Some("Toggle fullscreen"));
        fullscreen.set_action_name(Some("win.fullscreen"));

        let loop_button = gtk::ToggleButton::new();
        loop_button.set_icon_name("media-playlist-repeat-symbolic");
        loop_button.add_css_class("flat");
        loop_button.set_tooltip_text(Some("Repeat current video"));
        let current = stream.clone();
        loop_button.connect_toggled(move |button| {
            // Native looping is backend-dependent. End-of-stream handling below
            // performs the restart explicitly and preserves this toggle state.
            if button.is_active() {
                button.remove_css_class("flat");
                button.add_css_class("suggested-action");
            } else {
                button.remove_css_class("suggested-action");
                button.add_css_class("flat");
            }
            if let Some(media) = current.borrow().as_ref() {
                media.set_loop(false);
            }
        });

        let position = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.001);
        position.set_hexpand(true);
        position.set_draw_value(false);
        position.set_sensitive(false);
        // A wheel gesture can cross the timeline overlay during media navigation.
        // Intercept only this scale's implicit GtkRange scroll, leaving deliberate
        // clicks, drags, keys and the volume scale on their existing paths.
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
        scroll.connect_scroll(|_, _, _| glib::Propagation::Stop);
        position.add_controller(scroll);
        let current = stream.clone();
        let guard = updating.clone();
        position.connect_value_changed(move |scale| {
            if guard.get() {
                return;
            }
            if let Some(media) = current.borrow().as_ref() {
                let duration = media.duration();
                if duration > 0 && media.is_seekable() {
                    media.seek((duration as f64 * scale.value()) as i64);
                }
            }
        });

        // Capture the drag at the slider, then keep receiving relative motion
        // even after the pointer leaves its bounds. GTK's gesture sequence
        // remains owned until the button is released.
        let drag = gtk::GestureDrag::new();
        drag.set_button(1);
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        let start_x = Rc::new(Cell::new(0.0_f64));
        let initial = start_x.clone();
        let active = scrubbing.clone();
        let slider = position.clone();
        let media = stream.clone();
        drag.connect_drag_begin(move |gesture, x, _| {
            if !slider.is_sensitive() || media.borrow().is_none() {
                return;
            }
            active.set(true);
            initial.set(x);
            gesture.set_state(gtk::EventSequenceState::Claimed);
            slider.set_value((x / f64::from(slider.width().max(1))).clamp(0.0, 1.0));
        });
        let initial = start_x.clone();
        let slider = position.clone();
        let active = scrubbing.clone();
        drag.connect_drag_update(move |_, dx, _| {
            if active.get() {
                slider.set_value(
                    ((initial.get() + dx) / f64::from(slider.width().max(1))).clamp(0.0, 1.0),
                );
            }
        });
        let slider = position.clone();
        let initial = start_x.clone();
        let active = scrubbing.clone();
        drag.connect_drag_end(move |_, dx, _| {
            if active.replace(false) {
                slider.set_value(
                    ((initial.get() + dx) / f64::from(slider.width().max(1))).clamp(0.0, 1.0),
                );
            }
        });
        let active = scrubbing.clone();
        drag.connect_cancel(move |_, _| active.set(false));
        position.add_controller(drag);

        let time = gtk::Label::new(Some("0:00 / --:--"));
        time.add_css_class("dim-label");
        let (saved_volume, saved_muted) = pivra::settings::load_video_audio();
        let mute = gtk::ToggleButton::new();
        mute.set_icon_name(if saved_muted {
            "audio-volume-muted-symbolic"
        } else {
            "audio-volume-high-symbolic"
        });
        mute.set_active(saved_muted);
        mute.add_css_class("flat");
        let current = stream.clone();
        let remembered_volume = Rc::new(Cell::new(saved_volume));
        let volume_for_mute = remembered_volume.clone();
        mute.connect_toggled(move |button| {
            pivra::settings::save_video_audio(volume_for_mute.get(), button.is_active());
            if let Some(media) = current.borrow().as_ref() {
                media.set_muted(button.is_active());
            }
            button.set_icon_name(if button.is_active() {
                "audio-volume-muted-symbolic"
            } else {
                "audio-volume-high-symbolic"
            });
        });
        let volume = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.01);
        volume.set_size_request(96, -1);
        volume.set_draw_value(false);
        volume.set_value(saved_volume);
        let current = stream.clone();
        let remembered = remembered_volume.clone();
        let mute_for_volume = mute.clone();
        volume.connect_value_changed(move |scale| {
            remembered.set(scale.value());
            pivra::settings::save_video_audio(scale.value(), mute_for_volume.is_active());
            if let Some(media) = current.borrow().as_ref() {
                media.set_volume(scale.value());
            }
        });
        let speed = SpeedControl::new(window, stream.clone());
        let segment = Segment::install(window, &position, scrubbing.clone());
        for child in [
            rewind.upcast_ref::<gtk::Widget>(),
            play.upcast_ref(),
            forward.upcast_ref(),
            position.upcast_ref(),
            time.upcast_ref(),
            mute.upcast_ref(),
            volume.upcast_ref(),
            speed.button.upcast_ref(),
            segment.button.upcast_ref(),
            loop_button.upcast_ref(),
            fullscreen.upcast_ref(),
        ] {
            bar.append(child);
        }
        let fit_bar = {
            let bar = bar.downgrade();
            let volume = volume.downgrade();
            move |width| {
                if let (Some(bar), Some(volume)) = (bar.upgrade(), volume.upgrade()) {
                    let narrow = width < 900;
                    let margin = if narrow { 8 } else { 96 };
                    bar.set_margin_start(margin);
                    bar.set_margin_end(margin);
                    bar.set_spacing(if narrow { 4 } else { 8 });
                    volume.set_size_request(if narrow { 54 } else { 96 }, -1);
                }
            }
        };
        fit_bar(window.default_width());
        window.connect_realize(move |window| {
            if let Some(surface) = window.surface() {
                let update = fit_bar.clone();
                surface.connect_layout(move |_, width, _| update(width));
            }
        });
        let result = Self {
            slideshow: Rc::new(Cell::new(false)),
            bar,
            play,
            position,
            time,
            volume,
            mute,
            speed,
            loop_button,
            segment,
            stream,
            updating,
            scrubbing,
            alive,
            last_activity,
        };
        let refresh = result.clone();
        let window_ref = window.downgrade();
        glib::MainContext::default().spawn_local(async move {
            while refresh.alive.get() {
                glib::timeout_future(Duration::from_millis(150)).await;
                let fullscreen = window_ref
                    .upgrade()
                    .is_some_and(|window| window.is_fullscreen());
                let hide_after = Duration::from_secs(1);
                // Fullscreen video controls disappear after inactivity even if
                // the pointer is resting on the bar. Windowed hover keeps them
                // visible, and active seek drags always take priority.
                let media = refresh.stream.borrow().clone();
                if let Some(media) = media.as_ref() {
                    // A paused fullscreen video keeps its controls visible.
                    if !fullscreen
                        || !media.is_playing()
                        || refresh.speed.is_open()
                        || refresh.segment.is_open()
                    {
                        refresh.bar.set_visible(true);
                    } else if !refresh.scrubbing.get()
                        && refresh.last_activity.get().elapsed() >= hide_after
                    {
                        refresh.bar.set_visible(false);
                    }
                }
                if let Some(media) = refresh.stream.borrow().as_ref() {
                    refresh.play.set_icon_name(if media.is_playing() {
                        "media-playback-pause-symbolic"
                    } else {
                        "media-playback-start-symbolic"
                    });
                    let duration = media.duration();
                    refresh.time.set_text(&format!(
                        "{} / {}",
                        clock(media.timestamp()),
                        if duration > 0 {
                            clock(duration)
                        } else {
                            "--:--".into()
                        }
                    ));
                    refresh
                        .position
                        .set_sensitive(duration > 0 && media.is_seekable());
                    if !refresh.scrubbing.get() {
                        refresh.updating.set(true);
                        refresh.position.set_value(if duration > 0 {
                            (media.timestamp() as f64 / duration as f64).clamp(0.0, 1.0)
                        } else {
                            0.0
                        });
                        refresh.updating.set(false);
                    }
                }
            }
        });
        result
    }

    pub fn reveal(&self) {
        if self.stream.borrow().is_some() {
            self.last_activity.set(Instant::now());
            self.bar.set_visible(true);
        }
    }

    #[allow(dead_code)] // Standalone image probes do not handle video keyboard input.
    pub fn handle_key(&self, key: gtk::gdk::Key, ctrl: bool) -> bool {
        let media = self.stream.borrow().clone();
        let Some(media) = media else {
            return false;
        };
        match (key, ctrl) {
            (gtk::gdk::Key::space, false) => toggle_playback(&media),
            (gtk::gdk::Key::Left, true) | (gtk::gdk::Key::Right, true) => {
                if !media.is_seekable() {
                    return false;
                }
                let offset = if key == gtk::gdk::Key::Left {
                    -5_000_000
                } else {
                    5_000_000
                };
                media.seek((media.timestamp() + offset).clamp(0, media.duration().max(0)));
            }
            (gtk::gdk::Key::comma, false) | (gtk::gdk::Key::period, false) => {
                // GTK MediaStream does not expose source FPS or frame stepping.
                // Approximate a frame at 30 FPS without adding a decoder.
                if !media.is_seekable() || media.is_playing() || media.duration() <= 0 {
                    return false;
                }
                let step_us = 33_333_i64;
                let delta = if key == gtk::gdk::Key::comma {
                    -step_us
                } else {
                    step_us
                };
                media.seek(
                    media
                        .timestamp()
                        .saturating_add(delta)
                        .clamp(0, media.duration()),
                );
            }
            (gtk::gdk::Key::m, false) | (gtk::gdk::Key::M, false) => {
                self.mute.set_active(!self.mute.is_active());
            }
            _ => return false,
        }
        self.reveal();
        true
    }

    pub fn shutdown(&self) {
        self.alive.set(false);
        self.attach(None);
    }

    pub fn attach(&self, media: Option<gtk::MediaStream>) {
        self.segment.attach(media.as_ref());
        *self.stream.borrow_mut() = media;
        self.speed.attach();
        self.bar.set_visible(self.stream.borrow().is_some());
        self.last_activity.set(Instant::now());
        self.scrubbing.set(false);
        self.position.set_sensitive(false);
        self.updating.set(true);
        self.position.set_value(0.0);
        self.updating.set(false);
        if let Some(media) = self.stream.borrow().as_ref() {
            media.set_volume(self.volume.value());
            media.set_muted(self.mute.is_active());
            // Handle EOS explicitly to work across GTK media backends.
            media.set_loop(false);
            let slideshow = self.slideshow.clone();
            let repeat = self.loop_button.downgrade();
            let current = Rc::downgrade(&self.stream);
            let segment = Rc::downgrade(&self.segment);
            media.connect_notify_local(Some("ended"), move |ended, _| {
                let (Some(repeat), Some(current)) = (repeat.upgrade(), current.upgrade()) else {
                    return;
                };
                if slideshow.get()
                    || segment.upgrade().is_some_and(|segment| segment.active())
                    || !ended.is_ended()
                    || !repeat.is_active()
                    || !ended.is_seekable()
                {
                    return;
                }
                // Weak references prevent retired streams from retaining the
                // playback controls and keeping native decoders alive.
                let same = current
                    .borrow()
                    .as_ref()
                    .is_some_and(|active| active == ended);
                if same {
                    ended.seek(0);
                    ended.play();
                }
            });
        } else {
            self.time.set_text("0:00 / --:--");
        }
    }
}
