//! Segment repeat on the existing GtkMediaStream and timeline.

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

pub const OPTIONS: [(&str, &str); 3] = [
    ("video-loop-start", "Set Loop Start"),
    ("video-loop-end", "Set Loop End"),
    ("video-loop-clear", "Clear A–B Loop"),
];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Range {
    start: Option<i64>,
    end: Option<i64>,
}

impl Range {
    fn begin(self, start: i64) -> Self {
        Self {
            start: Some(start),
            end: self.end.filter(|end| *end > start),
        }
    }
    fn finish(self, end: i64) -> Option<Self> {
        Some(Self {
            start: self.start.filter(|start| end > *start).map(Some)?,
            end: Some(end),
        })
    }
    fn endpoints(self) -> Option<(i64, i64)> {
        Some((self.start?, self.end?))
    }
}

pub(super) struct Segment {
    pub button: gtk::MenuButton,
    stream: glib::WeakRef<gtk::MediaStream>,
    handlers: RefCell<Vec<glib::SignalHandlerId>>,
    timeline: glib::WeakRef<gtk::Scale>,
    actions: [gio::SimpleAction; 3],
    range: Cell<Range>,
    suspended: Cell<bool>,
    queued: Cell<bool>,
    waiting_for_seek: Cell<bool>,
    resume_after_seek: Cell<bool>,
    was_playing: Cell<bool>,
    scrubbing: Rc<Cell<bool>>,
}

impl Segment {
    pub fn install(
        window: &adw::ApplicationWindow,
        timeline: &gtk::Scale,
        scrubbing: Rc<Cell<bool>>,
    ) -> Rc<Self> {
        let actions = OPTIONS.map(|(name, _)| gio::SimpleAction::new(name, None));
        let menu = gio::Menu::new();
        for ((action, _), label) in OPTIONS
            .into_iter()
            .zip(["Set A", "Set B", "Clear A–B Loop"])
        {
            menu.append(Some(label), Some(&format!("win.{action}")));
        }
        let button = gtk::MenuButton::builder()
            .name("video-segment-button")
            .label("A–B")
            .tooltip_text("A–B Loop")
            .menu_model(&menu)
            .visible(false)
            .build();
        button.add_css_class("flat");
        button.set_size_request(44, -1);
        let state = Rc::new(Self {
            button,
            stream: glib::WeakRef::new(),
            timeline: timeline.downgrade(),
            actions,
            handlers: RefCell::new(Vec::new()),
            range: Cell::default(),
            suspended: Cell::new(false),
            queued: Cell::new(false),
            waiting_for_seek: Cell::new(false),
            resume_after_seek: Cell::new(false),
            was_playing: Cell::new(false),
            scrubbing,
        });
        for (index, action) in state.actions.iter().enumerate() {
            action.set_enabled(false);
            let weak = Rc::downgrade(&state);
            action.connect_activate(move |_, _| {
                if let Some(state) = weak.upgrade() {
                    state.command(index);
                }
            });
            window.add_action(action);
        }
        state
    }

    pub fn attach(self: &Rc<Self>, stream: Option<&gtk::MediaStream>) {
        if let Some(old) = self.stream.upgrade() {
            for handler in self.handlers.take() {
                old.disconnect(handler);
            }
        }
        self.stream.set(stream);
        self.range.set(Range::default());
        self.waiting_for_seek.set(false);
        self.resume_after_seek.set(false);
        self.queued.set(false);
        self.was_playing
            .set(stream.is_some_and(|media| media.is_playing()));
        if let Some(stream) = stream {
            for signal in ["prepared", "seekable", "duration", "error"] {
                let weak = Rc::downgrade(self);
                self.handlers.borrow_mut().push(stream.connect_notify_local(
                    Some(signal),
                    move |_, _| {
                        if let Some(state) = weak.upgrade() {
                            state.refresh();
                        }
                    },
                ));
            }
            for signal in ["timestamp", "playing", "seeking", "ended"] {
                let weak = Rc::downgrade(self);
                self.handlers.borrow_mut().push(stream.connect_notify_local(
                    Some(signal),
                    move |stream, _| {
                        if let Some(state) = weak.upgrade() {
                            state.observe(stream);
                        }
                    },
                ));
            }
        }
        self.refresh();
    }

    pub fn suspend(&self, suspend: bool) {
        self.suspended.set(suspend);
        self.resume_after_seek.set(false);
        self.waiting_for_seek.set(false);
        self.refresh();
    }

    pub fn is_open(&self) -> bool {
        self.button
            .popover()
            .is_some_and(|popover| popover.is_visible())
    }

    pub fn active(&self) -> bool {
        !self.suspended.get()
            && self.range.get().endpoints().is_some()
            && self
                .stream
                .upgrade()
                .is_some_and(|stream| available(&stream))
    }

    fn refresh(&self) {
        let available = !self.suspended.get()
            && self
                .stream
                .upgrade()
                .is_some_and(|stream| available(&stream));
        let range = self.range.get();
        if !available {
            self.button.popdown();
        }
        self.button.set_visible(available);
        let active = available && range.endpoints().is_some();
        let start = available && range.start.is_some();
        self.button
            .set_label(if start && !active { "A •" } else { "A–B" });
        self.button.set_tooltip_text(Some(if active {
            "A–B Loop active"
        } else if start {
            "A marker set. Set B to repeat the segment."
        } else {
            "A–B Loop"
        }));
        self.button.set_css_classes(if active {
            &["suggested-action"]
        } else {
            &["flat"]
        });
        self.actions[0].set_enabled(available);
        self.actions[1].set_enabled(available && range.start.is_some());
        self.actions[2].set_enabled(available && range.start.is_some());
        if let Some(scale) = self.timeline.upgrade() {
            scale.clear_marks();
            scale.set_tooltip_text(None);
            if available && let Some(stream) = self.stream.upgrade() {
                let duration = stream.duration() as f64;
                if let Some(start) = range.start {
                    scale.add_mark(start as f64 / duration, gtk::PositionType::Top, Some("A"));
                }
                if let Some(end) = range.end {
                    scale.add_mark(end as f64 / duration, gtk::PositionType::Top, Some("B"));
                    scale.set_tooltip_text(Some("A–B Loop active"));
                }
            }
        }
    }

    fn command(&self, index: usize) {
        let Some(stream) = self.stream.upgrade().filter(available) else {
            return;
        };
        let timestamp = stream.timestamp().clamp(0, stream.duration());
        let range = self.range.get();
        let next = match index {
            0 => range.begin(timestamp),
            1 => {
                let Some(next) = range.finish(timestamp) else {
                    if let Some(scale) = self.timeline.upgrade() {
                        scale.set_tooltip_text(Some("Loop end must be after loop start"));
                    }
                    return;
                };
                next
            }
            _ => Range::default(),
        };
        self.range.set(next);
        self.waiting_for_seek.set(false);
        self.resume_after_seek.set(false);
        self.refresh();
    }

    fn observe(self: &Rc<Self>, stream: &gtk::MediaStream) {
        if !stream.is_ended() {
            self.was_playing.set(stream.is_playing());
        }
        let Some((_, end)) = self.range.get().endpoints() else {
            return;
        };
        if !self.active() || self.scrubbing.get() || stream.is_seeking() {
            return;
        }
        if self.resume_after_seek.get() && !stream.is_ended() {
            self.resume_after_seek.set(false);
            stream.play();
            return;
        }
        if !stream.is_ended() && stream.timestamp() < end {
            self.waiting_for_seek.set(false);
        } else if !self.waiting_for_seek.get()
            && self.due(stream, end)
            && !self.queued.replace(true)
        {
            let owner = Rc::downgrade(self);
            let media = stream.downgrade();
            glib::idle_add_local_once(move || {
                if let (Some(state), Some(media)) = (owner.upgrade(), media.upgrade())
                    && state.stream.upgrade().as_ref() == Some(&media)
                {
                    state.queued.set(false);
                    if let Some((start, end)) = state.range.get().endpoints()
                        && state.due(&media, end)
                    {
                        state.waiting_for_seek.set(true);
                        state.resume_after_seek.set(media.is_ended());
                        media.seek(start);
                    }
                }
            });
        }
    }

    fn due(&self, media: &gtk::MediaStream, end: i64) -> bool {
        self.active()
            && !self.scrubbing.get()
            && !media.is_seeking()
            && (media.is_playing() && media.timestamp() >= end
                || media.is_ended() && self.was_playing.get())
    }
}

fn available(stream: &gtk::MediaStream) -> bool {
    stream.is_prepared()
        && stream.is_seekable()
        && stream.duration() > 0
        && stream.error().is_none()
}

#[allow(
    dead_code,
    reason = "Standalone ImageView probes do not install window-level accelerators"
)]
pub fn handle_key(
    window: &adw::ApplicationWindow,
    key: gdk::Key,
    modifiers: gdk::ModifierType,
) -> bool {
    let relevant = modifiers
        & (gdk::ModifierType::SHIFT_MASK
            | gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::SUPER_MASK
            | gdk::ModifierType::META_MASK
            | gdk::ModifierType::HYPER_MASK);
    if !relevant.is_empty() {
        return false;
    }
    let name = match key.to_lower() {
        gdk::Key::a => OPTIONS[0].0,
        gdk::Key::b => OPTIONS[1].0,
        _ => return false,
    };
    if let Some(action) = window
        .lookup_action(name)
        .filter(|action| action.is_enabled())
    {
        action.activate(None);
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_increasing_complete_ranges_loop() {
        let empty = Range::default();
        assert!(empty.finish(10).is_none());
        let incomplete = empty.begin(5);
        assert!(incomplete.finish(5).is_none());
        assert!(incomplete.finish(3).is_none());
        let active = incomplete.finish(10).unwrap();
        assert_eq!(active.endpoints(), Some((5, 10)));
        assert_eq!(active.begin(8).endpoints(), Some((8, 10)));
        assert!(active.begin(12).endpoints().is_none());
    }
}
