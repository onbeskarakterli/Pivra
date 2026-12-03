//! TH-04/05 stable cells and bounded, viewport-prioritized thumbnail work.
use super::{CELL_HEIGHT, CELL_WIDTH, Visibility};
use gtk::{gdk, gio, glib, prelude::*};
use pivra::{
    image_cache::{FileKey, texture_cost},
    media_filter::MediaFilter,
    thumbnail_manager::Manager,
    thumbnail_provider::Error,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::PathBuf,
    rc::{Rc, Weak},
};
#[path = "thumbnail_strip/selection.rs"]
mod selection;
#[path = "thumbnail_strip/sizing.rs"]
mod sizing;
use sizing::{display_cost, display_size};

fn scroll_distance(dx: f64, dy: f64, unit: gdk::ScrollUnit) -> f64 {
    let delta = if dx.abs() > f64::EPSILON { dx } else { dy };
    let wheel_multiplier = if unit == gdk::ScrollUnit::Wheel {
        2.
    } else {
        1.
    };
    delta * 48. * wheel_multiplier
}

#[derive(Clone, Copy)]
enum Alignment {
    Reveal(usize),
    Center(usize),
}

impl Alignment {
    fn index(self) -> usize {
        match self {
            Self::Reveal(index) | Self::Center(index) => index,
        }
    }

    fn target(self, left: f64, width: f64, offset: f64, page: f64) -> f64 {
        match self {
            Self::Center(_) => left + width / 2. - page / 2.,
            Self::Reveal(_) if left < offset => left,
            Self::Reveal(_) if left + width > offset + page => left + width - page,
            Self::Reveal(_) => offset,
        }
    }
}

const BUDGET: usize = 16 * 1024 * 1024;
const LIMIT: usize = 64;
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Pending,
    Loading,
    Ready,
    Evicted,
    Failed,
}
struct CellWidgets {
    button: gtk::Button,
    content: gtk::Overlay,
    selection: gtk::Frame,
    picture: gtk::Picture,
    spinner: gtk::Spinner,
    icon: gtk::Label,
}
struct Entry {
    index: Rc<Cell<usize>>,
    path: PathBuf,
    widgets: Option<CellWidgets>,
    phase: Phase,
    texture: Option<gdk::Texture>,
    keys: Option<(FileKey, Option<FileKey>)>,
    cost: usize,
    used: u64,
    failure_retries: u8,
}
type Selection = Box<dyn Fn(usize)>;
struct Active {
    path: PathBuf,
    token: gio::Cancellable,
    epoch: u64,
}
struct Inner {
    filter: Cell<MediaFilter>,
    items: gtk::Box,
    scroller: gtk::ScrolledWindow,
    entries: RefCell<Vec<Entry>>,
    select: RefCell<Option<Selection>>,
    selected: Cell<Option<usize>>,
    marks: RefCell<selection::Selection>,
    mark_count: gtk::Label,
    select_mode: glib::WeakRef<gtk::ToggleButton>,
    selection_button: glib::WeakRef<gtk::MenuButton>,
    compare_button: glib::WeakRef<gtk::Button>,
    visibility: RefCell<Weak<Visibility>>,
    clear_marks: glib::WeakRef<gio::SimpleAction>,
    click_modifiers: Cell<Option<(usize, gdk::ModifierType)>>,
    initial: Cell<Option<Alignment>>,
    initialized: Cell<bool>,
    restore: Cell<Option<f64>>,
    epoch: Cell<u64>,
    clock: Cell<u64>,
    started: Cell<u64>,
    decoded_max: Cell<usize>,
    last_visible: Cell<Option<(usize, usize)>>,
    active: RefCell<Option<Active>>,
    building: RefCell<Option<glib::SourceId>>,
    retry: RefCell<Option<glib::SourceId>>,
    closed: Cell<bool>,
    frames: RefCell<Option<(gdk::FrameClock, glib::SignalHandlerId)>>,
    validation: RefCell<Option<gio::Cancellable>>,
    warming: RefCell<Option<gio::Cancellable>>,
    warming_paths: RefCell<Vec<PathBuf>>,
    warm_again: Cell<bool>,
    button_clicks: Cell<u64>,
    cell_size: Cell<(i32, i32)>,
    diagnostic_blocked: Cell<Option<&'static str>>,
}
#[derive(Debug, Default)]
pub(crate) struct ThumbnailStats {
    pub total: usize,
    pub completed: usize,
    pub failed: usize,
    pub textures: usize,
    pub bytes: usize,
    pub running: bool,
    pub started: u64,
    pub decoded_max: usize,
    pub largest_texture: usize,
}
#[derive(Clone)]
pub(crate) struct ThumbnailStrip(Rc<Inner>);
impl ThumbnailStrip {
    pub(super) fn new(items: gtk::Box, scroller: gtk::ScrolledWindow) -> Self {
        let mark_count = gtk::Label::new(None);
        mark_count.set_widget_name("thumbnail-selection-count");
        mark_count.add_css_class("caption");
        mark_count.set_margin_start(6);
        mark_count.set_margin_end(6);
        mark_count.set_visible(false);
        let inner = Rc::new(Inner {
            filter: Cell::new(MediaFilter::All),
            items,
            scroller,
            entries: RefCell::new(Vec::new()),
            select: RefCell::new(None),
            selected: Cell::new(None),
            marks: RefCell::default(),
            mark_count,
            select_mode: glib::WeakRef::new(),
            selection_button: glib::WeakRef::new(),
            compare_button: glib::WeakRef::new(),
            visibility: RefCell::default(),
            clear_marks: glib::WeakRef::new(),
            click_modifiers: Cell::new(None),
            initial: Cell::new(None),
            initialized: Cell::new(false),
            restore: Cell::new(None),
            epoch: Cell::new(0),
            clock: Cell::new(0),
            started: Cell::new(0),
            decoded_max: Cell::new(0),
            last_visible: Cell::new(None),
            active: RefCell::new(None),
            building: RefCell::new(None),
            retry: RefCell::new(None),
            closed: Cell::new(false),
            frames: RefCell::new(None),
            validation: RefCell::new(None),
            warming: RefCell::new(None),
            warming_paths: RefCell::new(Vec::new()),
            warm_again: Cell::new(false),
            button_clicks: Cell::new(0),
            cell_size: Cell::new((CELL_WIDTH, CELL_HEIGHT)),
            diagnostic_blocked: Cell::new(None),
        });
        let weak = Rc::downgrade(&inner);
        inner.scroller.connect_map(move |strip| {
            if let Some(inner) = weak.upgrade() {
                // Let an already-running hidden decode publish its results.
                // Cancelling it on reveal dropped every in-flight thumbnail.
                if let Some(clock) = strip.frame_clock() {
                    let weak = Rc::downgrade(&inner);
                    let handler = clock.connect_after_paint(move |_| {
                        if let Some(i) = weak.upgrade() {
                            i.align();
                            i.drive();
                        }
                    });
                    inner.frames.replace(Some((clock, handler)));
                }
                inner.build();
                inner.revalidate(false);
                inner.scroller.queue_draw();
            }
        });
        let weak = Rc::downgrade(&inner);
        inner.scroller.connect_unmap(move |_| {
            if let Some(i) = weak.upgrade() {
                i.pause();
                i.disconnect();
            }
        });
        let weak = Rc::downgrade(&inner);
        inner
            .scroller
            .hadjustment()
            .connect_value_changed(move |_| {
                if let Some(i) = weak.upgrade() {
                    i.drive();
                }
            });
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        let weak = Rc::downgrade(&inner);
        wheel.connect_scroll(move |wheel, dx, dy| {
            if let Some(i) = weak.upgrade() {
                i.initial.set(None);
                i.restore.set(None);
                let adj = i.scroller.hadjustment();
                let delta = scroll_distance(dx, dy, wheel.unit());
                adj.set_value((adj.value() + delta).clamp(
                    adj.lower(),
                    (adj.upper() - adj.page_size()).max(adj.lower()),
                ));
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        inner.scroller.add_controller(wheel);
        // Left-button horizontal drag works over thumbnail buttons as well.
        // GTK's drag threshold preserves a short click for photo selection.
        let drag = gtk::GestureDrag::new();
        drag.set_button(1);
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&inner);
        let origin = Rc::new(Cell::new(0.0f64));
        let start = origin.clone();
        drag.connect_drag_begin(move |_, _, _| {
            trace_click("drag-begin");
            if let Some(i) = weak.upgrade() {
                start.set(i.scroller.hadjustment().value());
            }
        });
        let weak = Rc::downgrade(&inner);
        let dragged = Rc::new(Cell::new(false));
        let drag_flag = dragged.clone();
        drag.connect_drag_update(move |gesture, dx, _| {
            if let Some(i) = weak.upgrade() {
                if !dx.is_finite() {
                    return;
                }
                // GTK can emit drag-update(0, 0) during an ordinary click.
                // Do not claim the sequence until there is real horizontal movement.
                if dx.abs() < 6.0 {
                    return;
                }
                drag_flag.set(true);
                trace_click(&format!("drag-update dx={dx:.1}"));
                i.initial.set(None);
                i.restore.set(None);
                let adj = i.scroller.hadjustment();
                let limit = (adj.upper() - adj.page_size()).max(adj.lower());
                adj.set_value((origin.get() - dx).clamp(adj.lower(), limit));
                gesture.set_state(gtk::EventSequenceState::Claimed);
            }
        });
        drag.connect_drag_end(move |_, dx, dy| {
            trace_click(&format!("drag-end dx={dx:.1} dy={dy:.1}"));
        });
        drag.connect_cancel(move |_, _| trace_click("drag-cancel"));
        inner.scroller.add_controller(drag);
        // Opt-in press trace: distinguishes an input event lost before the
        // button from a click consumed by selection or a competing gesture.
        let press = gtk::GestureClick::new();
        press.set_button(1);
        press.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&inner);
        let pressed = Rc::new(RefCell::new(
            None::<(usize, u64, u64, PathBuf, gdk::ModifierType)>,
        ));
        let press_state = pressed.clone();
        let press_dragged = dragged.clone();
        press.connect_pressed(move |gesture, _, x, y| {
            press_dragged.set(false);
            let Some(i) = weak.upgrade() else {
                return;
            };
            let hit = i.entries.borrow().iter().find_map(|entry| {
                let w = entry.widgets.as_ref().filter(|w| w.button.is_mapped())?;
                let bounds = w.button.compute_bounds(&i.scroller)?;
                ((x as f32) >= bounds.x()
                    && (x as f32) <= bounds.x() + bounds.width()
                    && (y as f32) >= bounds.y()
                    && (y as f32) <= bounds.y() + bounds.height())
                .then_some((entry.index.get(), entry.path.clone()))
            });
            let modifiers = gesture.current_event_state();
            i.click_modifiers
                .set(hit.as_ref().map(|(index, _)| (*index, modifiers)));
            *press_state.borrow_mut() = hit.as_ref().map(|(index, path)| {
                (
                    *index,
                    i.button_clicks.get(),
                    i.epoch.get(),
                    path.clone(),
                    modifiers,
                )
            });
            trace_click(&format!(
                "press-at-strip x={x:.0} y={y:.0} hit-button={:?} building={} cells={}",
                hit.as_ref().map(|(index, _)| *index),
                i.building.borrow().is_some(),
                i.entries
                    .borrow()
                    .iter()
                    .filter(|e| e.widgets.is_some())
                    .count(),
            ));
        });
        let release_weak = Rc::downgrade(&inner);
        press.connect_released(move |_, _, _, _| {
            trace_click("press-released");
            let Some((index, count, epoch, path, modifiers)) = pressed.borrow_mut().take() else {
                return;
            };
            let was_dragged = dragged.get();
            let weak = release_weak.clone();
            // Let the native GtkButton click callback run first. If GTK's
            // scroll/drag gesture swallowed the click, deliver it once.
            glib::idle_add_local_once(move || {
                let Some(i) = weak.upgrade() else {
                    return;
                };
                if i.click_modifiers.get() == Some((index, modifiers)) {
                    i.click_modifiers.set(None);
                }
                if was_dragged || i.closed.get() || i.button_clicks.get() != count {
                    return;
                }
                if !fallback_target_valid(epoch, i.epoch.get(), index, &path, &i.entries.borrow()) {
                    return;
                }
                trace_click(&format!("native-click-missed fallback index={index}"));
                i.dispatch_click(index, modifiers);
            });
        });
        press.connect_cancel(move |_, _| trace_click("press-cancel"));
        inner.scroller.add_controller(press);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&inner);
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            let relevant = modifiers
                & (gdk::ModifierType::CONTROL_MASK
                    | gdk::ModifierType::SHIFT_MASK
                    | gdk::ModifierType::ALT_MASK
                    | gdk::ModifierType::SUPER_MASK
                    | gdk::ModifierType::META_MASK);
            if key.to_lower() != gdk::Key::a || relevant != gdk::ModifierType::CONTROL_MASK {
                return glib::Propagation::Proceed;
            }
            let Some(inner) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            inner.select_all();
            glib::Propagation::Stop
        });
        inner.scroller.add_controller(keys);
        Self(inner)
    }
    pub(crate) fn widget(&self) -> &gtk::ScrolledWindow {
        &self.0.scroller
    }

    pub(super) fn bind_visibility(&self, visibility: &Rc<Visibility>) {
        self.0.visibility.replace(Rc::downgrade(visibility));
    }

    pub(crate) fn watch_popup(&self, popup: &gtk::Popover) {
        if let Some(visibility) = self.0.visibility.borrow().upgrade() {
            visibility.watch_popup(popup);
        }
    }

    pub(crate) fn close_popups(&self) {
        if let Some(visibility) = self.0.visibility.borrow().upgrade() {
            visibility.close_popups();
        }
    }

    pub(super) fn bind_selection_controls(
        &self,
        select: &gtk::ToggleButton,
        menu: &gtk::MenuButton,
        compare: &gtk::Button,
    ) {
        self.0.select_mode.set(Some(select));
        self.0.selection_button.set(Some(menu));
        self.0.compare_button.set(Some(compare));
        let weak = Rc::downgrade(&self.0);
        // GtkToggleButton updates active in its clicked class handler.
        // set_active() alone (as used by Clear Selection) never clicks.
        select.connect_clicked(move |toggle| {
            if let Some(inner) = weak.upgrade() {
                if toggle.is_active() {
                    inner.marks.borrow_mut().begin_explicit();
                    inner.redraw_marks();
                } else if let Some(clear) = inner.clear_marks.upgrade() {
                    if clear.is_enabled() {
                        clear.activate(None);
                    } else {
                        // Explicit Select can be turned off before any marks.
                        inner.clear_selection();
                    }
                }
            }
        });
    }

    pub(crate) fn bind_compare(&self, action: &gio::SimpleAction) {
        if let Some(button) = self.0.compare_button.upgrade() {
            action
                .bind_property("enabled", &button, "visible")
                .sync_create()
                .build();
        }
    }

    pub(crate) fn selection_button(&self) -> glib::WeakRef<gtk::MenuButton> {
        self.0.selection_button.clone()
    }

    pub(super) fn selection_label(&self) -> &gtk::Label {
        &self.0.mark_count
    }
    #[allow(
        dead_code,
        reason = "Standalone probes omit the window selection action"
    )]
    pub(crate) fn install_selection_action(&self, window: &impl IsA<gio::ActionMap>) {
        let clear = gio::SimpleAction::new_stateful(
            "clear-thumbnail-selection",
            None,
            &(0u64, 0u64).to_variant(),
        );
        clear.set_enabled(false);
        self.0.clear_marks.set(Some(&clear));
        let weak = Rc::downgrade(&self.0);
        clear.connect_activate(move |_, _| {
            if let Some(inner) = weak.upgrade() {
                inner.clear_selection();
            }
        });
        window.add_action(&clear);
        let all = gio::SimpleAction::new("select-all-thumbnails", None);
        let weak = Rc::downgrade(&self.0);
        all.connect_activate(move |_, _| {
            if let Some(inner) = weak.upgrade() {
                inner.select_all();
            }
        });
        window.add_action(&all);
    }
    #[allow(dead_code, reason = "Standalone probes omit batch actions")]
    pub(crate) fn marked_paths(&self) -> Vec<PathBuf> {
        let marks = self.0.marks.borrow();
        self.0
            .visible_paths()
            .into_iter()
            .filter(|path| marks.contains(path))
            .collect()
    }

    #[allow(dead_code, reason = "Standalone probes omit thumbnail context menus")]
    pub(crate) fn menu_target(&self, x: f64, y: f64, keyboard: bool) -> Option<(PathBuf, bool)> {
        let strip = &self.0.scroller;
        let picked = if keyboard {
            strip.root()?.focus()
        } else {
            strip.pick(x, y, gtk::PickFlags::DEFAULT)
        }?;
        let entries = self.0.entries.borrow();
        entries.iter().find_map(|entry| {
            let button = &entry.widgets.as_ref()?.button;
            (button.is_mapped() && (picked == *button || picked.is_ancestor(button))).then(|| {
                (
                    entry.path.clone(),
                    self.0.marks.borrow().contains(&entry.path),
                )
            })
        })
    }

    pub(crate) fn refresh_hidden(&self) {
        if self.0.initialized.get() && !self.0.scroller.is_mapped() {
            self.0.warm_hidden();
        }
    }
    pub(super) fn set_filter(&self, filter: MediaFilter) {
        let i = &self.0;
        if i.filter.replace(filter) == filter {
            return;
        }
        let cancel_active = i.active.borrow().as_ref().is_some_and(|a| {
            i.entries
                .borrow()
                .iter()
                .find(|e| e.path == a.path)
                .is_some_and(|e| !i.included(e))
        });
        if cancel_active {
            i.pause();
        }
        if let Some(token) = i.warming.borrow().as_ref() {
            token.cancel();
        }
        for entry in i.entries.borrow().iter() {
            if let Some(w) = &entry.widgets {
                w.button.set_visible(i.included(entry));
            }
        }
        i.redraw_marks();
        i.last_visible.set(None);
        i.queue_alignment(i.selected.get(), true);
        i.restore.set(None);
        if i.scroller.is_mapped() {
            i.build();
            i.scroller.queue_draw();
        } else {
            i.warm_hidden();
        }
    }
    pub(crate) fn resize_cells(&self, panel_height: i32) {
        let height = (panel_height - 34).max(CELL_HEIGHT);
        let width =
            (f64::from(CELL_WIDTH) * f64::from(height) / f64::from(CELL_HEIGHT)).round() as i32;
        let size = (width, height);
        if self.0.cell_size.replace(size) == size {
            return;
        }
        for entry in self.0.entries.borrow().iter() {
            if let Some(w) = &entry.widgets {
                w.button.set_size_request(width, height);
                w.content.set_size_request(width, height);
                w.selection.set_size_request(width, height);
                w.picture.set_size_request(width, height);
            }
        }
        self.0.scroller.queue_draw();
    }
    pub(crate) fn stats(&self) -> ThumbnailStats {
        let e = self.0.entries.borrow();
        ThumbnailStats {
            total: e.len(),
            completed: e
                .iter()
                .filter(|e| !matches!(e.phase, Phase::Pending | Phase::Loading))
                .count(),
            failed: e.iter().filter(|e| e.phase == Phase::Failed).count(),
            textures: e.iter().filter(|e| e.texture.is_some()).count(),
            bytes: e.iter().map(|e| e.cost).sum(),
            // An idle gap before the retry/after-paint admission is not a drain.
            // Hidden/closed strips intentionally leave deferred entries pending.
            running: self.0.active.borrow().is_some()
                || self.0.validation.borrow().is_some()
                || (!self.0.closed.get()
                    && self.0.scroller.is_mapped()
                    && (self.0.retry.borrow().is_some()
                        || self.0.building.borrow().is_some()
                        || e.iter().any(|e| {
                            self.0.included(e) && matches!(e.phase, Phase::Pending | Phase::Loading)
                        }))),
            started: self.0.started.get(),
            decoded_max: self.0.decoded_max.get(),
            largest_texture: e.iter().map(|e| e.cost).max().unwrap_or(0),
        }
    }
    pub(crate) fn begin_catalog(&self) {
        self.0.initialized.set(false);
        self.0.initial.set(None);
        self.0.restore.set(None);
    }

    pub(crate) fn finish_initial_catalog(&self, selected: Option<usize>) {
        // The production window first supplies a singleton, then its asynchronous
        // folder scan. Only the first completed scan for an open centers.
        if !self.0.initialized.replace(true) {
            self.0.initial.set(selected.map(Alignment::Center));
            self.0.restore.set(None);
            self.0.scroller.queue_draw();
            if !self.0.scroller.is_mapped() {
                self.0.warm_hidden();
            }
        }
    }
    pub(crate) fn on_select(&self, callback: impl Fn(usize) + 'static) {
        self.0.select.replace(Some(Box::new(callback)));
    }
    pub(crate) fn clear_on_select(&self) {
        self.0.select.borrow_mut().take();
        self.0.closed.set(true);
        self.0.pause();
        if let Some(token) = self.0.warming.borrow_mut().take() {
            token.cancel();
        }
        self.0.disconnect();
        if let Some(id) = self.0.building.borrow_mut().take() {
            id.remove();
        }
    }
    /// Keep keyboard navigation's selection inside the strip viewport without
    /// revealing a hidden strip or disturbing already-visible thumbnails.
    pub(crate) fn set_catalog(&self, photos: &[(usize, PathBuf)], selected: Option<usize>) {
        let i = &self.0;
        pivra::thumbnail_diagnostics::trace(
            "catalog",
            None,
            format_args!(
                "strip={:p} entries={} selected={selected:?} mapped={}",
                Rc::as_ptr(i),
                photos.len(),
                i.scroller.is_mapped()
            ),
        );
        let previous = i.selected.replace(selected);
        let same_media = if previous.is_none() && selected.is_none() {
            true
        } else {
            let entries = i.entries.borrow();
            entries
                .iter()
                .find(|entry| Some(entry.index.get()) == previous)
                .zip(photos.iter().find(|(index, _)| Some(*index) == selected))
                .is_some_and(|(entry, (_, path))| entry.path == *path)
        };
        let changed = previous != selected || !same_media;
        if changed {
            i.last_visible.set(None);
        }
        // The same measured, after-paint alignment handles both initial reveal
        // and subsequent Left/Right navigation. While unmapped, retain the
        // target until the strip is shown again; never force it open.
        if i.initial.get().is_some() || (changed && i.initialized.get()) {
            i.queue_alignment(selected, same_media);
        }
        let same = {
            let e = i.entries.borrow();
            e.len() == photos.len() && e.iter().zip(photos).all(|(e, (_, p))| &e.path == p)
        };
        if !same {
            i.marks.borrow_mut().reconcile(photos);
            i.last_visible.set(None);
            i.epoch.set(i.epoch.get().wrapping_add(1));
            i.pause();
            if let Some(token) = i.warming.borrow_mut().take() {
                token.cancel();
            }
            let first = i.entries.borrow().is_empty();
            let offset = i.scroller.hadjustment().value();
            let mut old: HashMap<_, _> = i
                .entries
                .borrow_mut()
                .drain(..)
                .map(|e| (e.path.clone(), e))
                .collect();
            let mut next = Vec::with_capacity(photos.len());
            for (index, path) in photos {
                let mut entry = old.remove(path).unwrap_or_else(|| Entry {
                    index: Rc::new(Cell::new(*index)),
                    path: path.clone(),
                    widgets: None,
                    phase: Phase::Pending,
                    texture: None,
                    keys: None,
                    cost: 0,
                    used: 0,
                    failure_retries: 0,
                });
                entry.index.set(*index);
                if entry.phase == Phase::Loading {
                    entry.phase = Phase::Pending;
                }
                next.push(entry);
            }
            while let Some(child) = i.items.first_child() {
                i.items.remove(&child);
            }
            for entry in &next {
                if let Some(w) = &entry.widgets {
                    i.items.append(&w.button);
                }
            }
            i.entries.replace(next);
            if first || i.initial.get().is_some() {
                i.queue_alignment(selected, same_media);
                i.restore.set(None);
            } else {
                i.restore.set(Some(offset));
            }
            if i.scroller.is_mapped() {
                i.build();
            }
        } else {
            for (entry, (index, _)) in i.entries.borrow().iter().zip(photos) {
                entry.index.set(*index);
            }
        }
        for entry in i.entries.borrow().iter() {
            if let Some(w) = &entry.widgets {
                w.button.set_visible(i.included(entry));
                w.button
                    .set_widget_name(&format!("thumbnail-cell-{}", entry.index.get()));
                if Some(entry.index.get()) == selected {
                    w.selection.add_css_class("selected");
                } else {
                    w.selection.remove_css_class("selected");
                }
            }
        }
        i.redraw_marks();
        i.scroller.queue_draw();
        if i.initialized.get() && !i.scroller.is_mapped() {
            i.warm_hidden();
        } else if i.initialized.get() && i.scroller.is_mapped() {
            // File restoration creates pending cells during an asynchronous
            // folder reconciliation; kick the visible scheduler immediately.
            i.build();
            i.drive();
        }
    }
    /// Called on a real source-folder rescan, not on photo selection.
    pub(crate) fn invalidate(&self) {
        self.0.revalidate(true);
    }
}
impl Inner {
    fn visible_paths(&self) -> Vec<PathBuf> {
        self.entries
            .borrow()
            .iter()
            .filter(|entry| self.included(entry))
            .map(|entry| entry.path.clone())
            .collect()
    }

    fn clear_selection(&self) {
        self.marks.borrow_mut().clear();
        self.redraw_marks();
    }

    fn redraw_marks(&self) {
        let marks = self.marks.borrow();
        let mut count = 0;
        for entry in self.entries.borrow().iter() {
            let marked = self.included(entry) && marks.contains(&entry.path);
            count += usize::from(marked);
            if let Some(widgets) = &entry.widgets {
                if marked {
                    widgets.selection.add_css_class("marked");
                } else {
                    widgets.selection.remove_css_class("marked");
                }
                widgets
                    .button
                    .update_state(&[gtk::accessible::State::Selected(Some(
                        marked || Some(entry.index.get()) == self.selected.get(),
                    ))]);
            }
        }
        if let Some(toggle) = self.select_mode.upgrade() {
            toggle.set_active(marks.selecting());
        }
        self.mark_count.set_label(&format!("{count} selected"));
        self.mark_count.set_visible(count > 1);
        if let Some(clear) = self.clear_marks.upgrade() {
            clear.set_enabled(marks.has_marks() || marks.explicit());
            let (revision, _) = clear
                .state()
                .and_then(|v| v.get::<(u64, u64)>())
                .unwrap_or_default();
            clear.set_state(&(revision.wrapping_add(1), count as u64).to_variant());
        }
    }

    fn select_all(&self) {
        self.marks.borrow_mut().all(&self.visible_paths());
        self.redraw_marks();
    }

    fn dispatch_click(&self, index: usize, modifiers: gdk::ModifierType) {
        let shift = modifiers.contains(gdk::ModifierType::SHIFT_MASK);
        let (selecting, explicit) = {
            let marks = self.marks.borrow();
            (marks.selecting(), marks.explicit())
        };
        let control = modifiers.contains(gdk::ModifierType::CONTROL_MASK) || !shift && selecting;
        let (path, button, active) = {
            let entries = self.entries.borrow();
            let Some(entry) = entries
                .iter()
                .find(|entry| entry.index.get() == index && self.included(entry))
            else {
                return;
            };
            let active = self
                .selected
                .get()
                .and_then(|index| entries.iter().find(|entry| entry.index.get() == index))
                .map(|entry| entry.path.clone());
            (
                entry.path.clone(),
                entry.widgets.as_ref().map(|w| w.button.clone()),
                active,
            )
        };
        if control || shift {
            self.marks.borrow_mut().modify(
                &path,
                &self.visible_paths(),
                if explicit && !shift {
                    None
                } else {
                    active.as_deref()
                },
                control,
                shift,
            );
            self.redraw_marks();
            if let Some(button) = button {
                button.grab_focus();
            }
        } else {
            self.marks.borrow_mut().ordinary(&path);
            self.redraw_marks();
            if let Some(callback) = self.select.borrow().as_ref() {
                trace_click(&format!("selection-callback index={index}"));
                callback(index);
            }
        }
    }

    fn included(&self, entry: &Entry) -> bool {
        self.filter
            .get()
            .includes(pivra::discovery::candidate_kind(&entry.path))
    }
    // Prime GNOME/Freedesktop disk caches after folder discovery even when
    // the overlay is hidden. Bound to a small initial batch and one worker;
    // visible-cell decoding remains owned by the normal viewport scheduler.
    fn warm_hidden(self: &Rc<Self>) {
        if self.closed.get() || self.scroller.is_mapped() {
            return;
        }
        if self.warming.borrow().is_some() {
            self.warm_again.set(true);
            return;
        }
        let entries = self.entries.borrow();
        let included: Vec<_> = entries
            .iter()
            .filter(|entry| self.included(entry))
            .collect();
        let selected = included
            .iter()
            .position(|entry| Some(entry.index.get()) == self.selected.get());
        // Prime the viewport likely to be centered around the selected item.
        // Hidden widgets have no allocations, so estimate from cell pitch.
        // Hidden scrollers and their intermediate parents report width 0.
        // Use the allocated window viewport rather than treating zero as one
        // cell; otherwise only the selected image gets warmed on startup.
        let viewport_width = self
            .scroller
            .root()
            .and_then(|root| root.downcast::<gtk::Window>().ok())
            .map(|window| window.width())
            .filter(|&width| width > 0)
            .unwrap_or(960);
        let pitch = self.cell_size.get().0 + 8;
        let slots = (((viewport_width - 16).max(pitch) / pitch).max(1) as usize)
            .min(24)
            .min(included.len());
        let start = selected
            .map(|n| {
                n.saturating_sub(slots / 2)
                    .min(included.len().saturating_sub(slots))
            })
            .unwrap_or(0);
        let end = (start + slots).min(included.len());
        let mut paths = Vec::with_capacity(slots);
        // Prioritize the selected image, then the neighbors actually expected
        // in the initial viewport, not unrelated images at the folder start.
        if let Some(n) = selected {
            let entry = included[n];
            if entry.phase == Phase::Pending && !crate::raw_loader::is_dng(&entry.path) {
                paths.push(entry.path.clone());
            }
        }
        for e in &included[start..end] {
            // RAW requires a full, expensive decode in the experimental path.
            // Reserve hidden warming for normal media so a single DNG cannot
            // delay all visible photo thumbnails. Visible DNG uses the normal
            // priority scheduler below.
            if e.phase == Phase::Pending
                && self.included(e)
                && !crate::raw_loader::is_dng(&e.path)
                && !paths.contains(&e.path)
            {
                paths.push(e.path.clone());
            }
        }
        drop(entries);
        if paths.is_empty() {
            return;
        }
        let token = gio::Cancellable::new();
        self.warming.replace(Some(token.clone()));
        self.warming_paths.replace(paths.clone());
        for path in &paths {
            trace("hidden-owned", path);
        }
        let worker_token = token.clone();
        let scale = self.scroller.scale_factor().clamp(1, 2);
        let epoch = self.epoch.get();
        let job = gio::spawn_blocking(move || {
            let mut results = Vec::new();
            for path in paths {
                if worker_token.is_cancelled() {
                    break;
                }
                // The hidden pass uses the SAME verified decode/resize path as
                // the visible scheduler. Merely resolving disk cache entries
                // leaves the GTK cells pending and forces a second decode.
                let work = if crate::raw_loader::enabled() && crate::raw_loader::is_dng(&path) {
                    match (
                        FileKey::read(&path),
                        crate::raw_loader::load(&path, &worker_token),
                    ) {
                        (Ok(key), Ok(texture))
                            if !worker_token.is_cancelled()
                                && FileKey::read(&path).ok().as_ref() == Some(&key) =>
                        {
                            let decoded =
                                texture_cost(texture.width() as u32, texture.height() as u32)
                                    .unwrap_or(usize::MAX);
                            match display_texture(&texture, scale) {
                                Ok(small) => Work::Hit(small, key, None, decoded),
                                Err(e) => Work::Failed(e),
                            }
                        }
                        (_, _) if worker_token.is_cancelled() => Work::Cancelled,
                        (Err(e), _) => Work::Failed(format!("DNG identity: {e}")),
                        (_, Err(e)) => Work::Failed(e),
                        _ => Work::Failed("DNG source changed during hidden decode".into()),
                    }
                } else {
                    match Manager::session().resolve(&path, &worker_token) {
                        Ok(response) => {
                            if let Some(candidate) = response.candidate() {
                                let cached = cache_work(
                                    candidate,
                                    &worker_token,
                                    response.deadline(),
                                    scale,
                                );
                                if matches!(cached, Work::Hit(..)) {
                                    cached
                                } else if let Some(generated) = response.memory() {
                                    memory_work(
                                        generated,
                                        &worker_token,
                                        response.deadline(),
                                        scale,
                                    )
                                } else {
                                    cached
                                }
                            } else if let Some(generated) = response.memory() {
                                memory_work(generated, &worker_token, response.deadline(), scale)
                            } else {
                                Work::Failed("Thumbnail unavailable".into())
                            }
                        }
                        Err(Error::Busy) => Work::Busy,
                        Err(Error::Cancelled) => Work::Cancelled,
                        Err(error) => provider_failure(error),
                    }
                };
                pivra::thumbnail_diagnostics::trace(
                    "hidden-result",
                    Some(&path),
                    match &work {
                        Work::Hit(..) => "hit".to_string(),
                        Work::Busy => "busy; visible admission may retry".into(),
                        Work::Cancelled => "cancelled".into(),
                        Work::Failed(e) => format!("permanent/unknown failure: {e}"),
                        Work::TransientFailure(e) => format!("transient failure: {e}"),
                    },
                );
                results.push((path, work));
            }
            results
        });
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let results = job.await.unwrap_or_default();
            if let Some(i) = weak.upgrade() {
                let current = i.warming.borrow().as_ref().is_some_and(|t| t == &token);
                if !current {
                    return;
                }
                // A completed worker must release ONLY its own admission, even
                // when revalidation has advanced the catalog epoch.
                i.warming.borrow_mut().take();
                i.warming_paths.borrow_mut().clear();
                if token.is_cancelled() || i.closed.get() || i.epoch.get() != epoch {
                    i.warm_again.set(false);
                    if !i.closed.get() && !i.scroller.is_mapped() && i.initialized.get() {
                        i.warm_hidden();
                    } else if !i.closed.get() && i.scroller.is_mapped() {
                        i.scroller.queue_draw();
                        i.drive();
                    }
                    return;
                }
                let mut entries = i.entries.borrow_mut();
                for (path, work) in results {
                    if !matches!(work, Work::Hit(..)) {
                        if let Some(entry) = entries
                            .iter_mut()
                            .find(|e| e.path == path && e.phase == Phase::Pending)
                        {
                            match &work {
                                Work::TransientFailure(error) => {
                                    if !retry_failure_once(&mut entry.failure_retries) {
                                        entry.phase = Phase::Failed;
                                    }
                                    pivra::thumbnail_diagnostics::trace(
                                        "hidden-transient",
                                        Some(&path),
                                        error,
                                    );
                                }
                                Work::Failed(error) => {
                                    entry.phase = Phase::Failed;
                                    pivra::thumbnail_diagnostics::trace(
                                        "hidden-terminal-failure",
                                        Some(&path),
                                        error,
                                    );
                                }
                                // Admission and cancellation are not failed generation.
                                Work::Busy | Work::Cancelled => {}
                                Work::Hit(..) => unreachable!(),
                            }
                        }
                        continue;
                    }
                    if let Work::Hit(texture, source, cache, decoded_cost) = work {
                        let cost =
                            display_cost(texture.width(), texture.height()).unwrap_or(usize::MAX);
                        if cost > BUDGET {
                            continue;
                        }
                        let Some(entry) = entries.iter_mut().find(|e| e.path == path) else {
                            continue;
                        };
                        if entry.phase != Phase::Pending {
                            continue;
                        }
                        i.decoded_max.set(i.decoded_max.get().max(decoded_cost));
                        entry.cost = cost;
                        entry.texture = Some(texture.clone());
                        entry.keys = Some((source, cache));
                        entry.phase = Phase::Ready;
                        if let Some(w) = &entry.widgets {
                            w.picture.set_paintable(Some(&texture));
                            w.icon.set_visible(false);
                        }
                    }
                }
                // Enforce the same display-cache limits after hidden warming.
                while entries.iter().map(|e| e.cost).sum::<usize>() > BUDGET
                    || entries.iter().filter(|e| e.texture.is_some()).count() > LIMIT
                {
                    let victim = entries
                        .iter()
                        .enumerate()
                        .filter(|(_, e)| e.texture.is_some())
                        .filter(|(_, e)| Some(e.index.get()) != i.selected.get())
                        .min_by_key(|(_, e)| e.used)
                        .map(|(n, _)| n);
                    let Some(n) = victim else {
                        break;
                    };
                    let entry = &mut entries[n];
                    entry.texture = None;
                    entry.cost = 0;
                    entry.phase = Phase::Evicted;
                    if let Some(w) = &entry.widgets {
                        w.picture.set_paintable(None::<&gdk::Texture>);
                        w.icon.set_visible(false);
                    }
                }
                drop(entries);
                i.scroller.queue_draw();
                if i.warm_again.replace(false) && !i.scroller.is_mapped() {
                    i.warm_hidden();
                }
            }
        });
    }
    fn revalidate(self: &Rc<Self>, retry_failures: bool) {
        self.epoch.set(self.epoch.get().wrapping_add(1));
        let epoch = self.epoch.get();
        self.pause();
        let samples: Vec<_> = self
            .entries
            .borrow()
            .iter()
            .filter(|e| e.keys.is_some() || (retry_failures && e.phase == Phase::Failed))
            .map(|e| (e.path.clone(), e.keys.clone()))
            .collect();
        if samples.is_empty() {
            // A restored file is a fresh Pending entry with no cached keys.
            // Revalidation must still restart thumbnail production.
            self.scroller.queue_draw();
            self.drive();
            if !self.scroller.is_mapped() {
                self.warm_hidden();
            }
            return;
        }
        let token = gio::Cancellable::new();
        self.validation.replace(Some(token.clone()));
        let work = gio::spawn_blocking(move || {
            let mut dirty = Vec::new();
            for (path, keys) in samples {
                if token.is_cancelled() {
                    return None;
                }
                if keys.as_ref().is_none_or(|(source, cache)| {
                    FileKey::read(&path).ok().as_ref() != Some(source)
                        || cache.as_ref().is_some_and(|cache| {
                            FileKey::read(&cache.path).ok().as_ref() != Some(cache)
                        })
                }) {
                    dirty.push(path);
                }
            }
            Some(dirty)
        });
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let Ok(Some(dirty)) = work.await else {
                return;
            };
            let Some(i) = weak.upgrade() else {
                return;
            };
            if i.epoch.get() != epoch || i.closed.get() {
                return;
            }
            i.validation.borrow_mut().take();
            for e in i
                .entries
                .borrow_mut()
                .iter_mut()
                .filter(|e| dirty.contains(&e.path))
            {
                e.phase = Phase::Pending;
                e.failure_retries = 0;
                e.texture = None;
                e.keys = None;
                e.cost = 0;
                if let Some(w) = &e.widgets {
                    w.picture.set_paintable(None::<&gdk::Texture>);
                    w.icon.set_visible(false);
                }
            }
            i.scroller.queue_draw();
            if i.scroller.is_mapped() {
                i.drive();
            } else {
                // Rescans can invalidate a hidden strip. Its pending entries
                // must be warmed now, not on the next filesystem change.
                i.warm_hidden();
            }
        });
    }
    fn disconnect(&self) {
        if let Some((clock, id)) = self.frames.borrow_mut().take() {
            clock.disconnect(id);
        }
    }
    fn pause(&self) {
        if !self.scroller.is_mapped() {
            if let Some(id) = self.building.borrow_mut().take() {
                id.remove();
            }
        }
        if let Some(token) = self.validation.borrow_mut().take() {
            token.cancel();
        }
        if let Some(active) = self.active.borrow().as_ref() {
            trace("cancel-pause-or-epoch", &active.path);
            active.token.cancel();
        }
        if let Some(id) = self.retry.borrow_mut().take() {
            id.remove();
        }
        for e in self.entries.borrow().iter() {
            if let Some(w) = &e.widgets {
                w.spinner.stop();
            }
        }
    }
    fn build(self: &Rc<Self>) {
        if self.building.borrow().is_some()
            || !self
                .entries
                .borrow()
                .iter()
                .any(|e| e.widgets.is_none() && self.included(e))
        {
            return;
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
            let Some(i) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if i.closed.get() || !i.scroller.is_mapped() {
                i.building.borrow_mut().take();
                return glib::ControlFlow::Break;
            }
            let mut entries = i.entries.borrow_mut();
            for entry in entries
                .iter_mut()
                .filter(|e| e.widgets.is_none() && i.included(e))
                .take(8)
            {
                let button = gtk::Button::new();
                button.add_css_class("pivra-thumbnail-cell");
                let (cell_width, cell_height) = i.cell_size.get();
                button.set_size_request(cell_width, cell_height);
                button.set_valign(gtk::Align::Center);
                button.set_focus_on_click(false);
                button.set_widget_name(&format!("thumbnail-cell-{}", entry.index.get()));

                let content = gtk::Overlay::new();
                content.set_size_request(cell_width, cell_height);
                content.set_overflow(gtk::Overflow::Hidden);
                let selection = gtk::Frame::new(None);
                selection.add_css_class("pivra-thumbnail-selection");
                selection.set_halign(gtk::Align::Fill);
                selection.set_valign(gtk::Align::Fill);
                selection.set_can_target(false);
                selection.set_size_request(cell_width, cell_height);
                if Some(entry.index.get()) == i.selected.get() {
                    selection.add_css_class("selected");
                }
                if i.marks.borrow().contains(&entry.path) {
                    selection.add_css_class("marked");
                }
                button.update_state(&[gtk::accessible::State::Selected(Some(
                    i.marks.borrow().contains(&entry.path)
                        || Some(entry.index.get()) == i.selected.get(),
                ))]);
                let picture = gtk::Picture::new();
                picture.set_content_fit(gtk::ContentFit::Contain);
                picture.set_size_request(cell_width, cell_height);
                picture.set_margin_start(3);
                picture.set_margin_end(3);
                picture.set_margin_top(3);
                picture.set_margin_bottom(3);
                picture.set_can_shrink(true);
                picture.set_can_target(false);
                // Hidden predecode can complete before a GTK cell exists.
                // Hydrate new cells from their already-ready textures.
                if let Some(texture) = entry.texture.as_ref() {
                    picture.set_paintable(Some(texture));
                }
                let spinner = gtk::Spinner::new();
                spinner.set_halign(gtk::Align::Center);
                spinner.set_valign(gtk::Align::Center);
                let is_video = pivra::discovery::candidate_kind(&entry.path)
                    == Some(pivra::media::MediaKind::Video);
                // Until video frame previews are implemented, video cells use
                // one deterministic placeholder, regardless of cache state.
                picture.set_visible(true);
                // The photo is the base child, not an unmeasured overlay.
                // Badge, selection and loading indicators remain overlays.
                content.set_child(Some(&picture));
                let icon = gtk::Label::new(Some("NO THUMBNAIL"));
                icon.add_css_class("pivra-thumbnail-failure-label");
                icon.set_halign(gtk::Align::Center);
                icon.set_valign(gtk::Align::Center);
                icon.set_visible(entry.phase == Phase::Failed);
                icon.set_can_target(false);
                spinner.set_can_target(false);
                for child in [icon.upcast_ref::<gtk::Widget>(), spinner.upcast_ref()] {
                    content.add_overlay(child);
                    content.set_measure_overlay(child, false);
                    content.set_clip_overlay(child, true);
                }
                content.add_overlay(&selection);
                content.set_measure_overlay(&selection, false);
                content.set_clip_overlay(&selection, true);
                // Filmstrip previews stay static; identify GIFs without playing frames.
                let is_gif = entry
                    .path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"));
                if is_gif || is_video {
                    let badge = gtk::Label::new(Some(if is_video { "VIDEO" } else { "GIF" }));
                    badge.add_css_class("pivra-thumbnail-gif-badge");
                    // Identical badge geometry for both media types, anchored
                    // to the fixed thumbnail cell rather than the image bounds.
                    badge.set_size_request(64, 24);
                    badge.set_xalign(0.5);
                    badge.set_yalign(0.5);
                    badge.set_can_target(false);
                    // A full-cell anchor gives every badge the same coordinate
                    // system, regardless of its label width or image aspect ratio.
                    let badge_anchor = gtk::Box::new(gtk::Orientation::Vertical, 0);
                    badge_anchor.set_hexpand(true);
                    badge_anchor.set_vexpand(true);
                    badge_anchor.set_halign(gtk::Align::Fill);
                    badge_anchor.set_valign(gtk::Align::Fill);
                    badge_anchor.set_can_target(false);
                    let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                    bottom.set_halign(gtk::Align::Fill);
                    bottom.set_valign(gtk::Align::End);
                    bottom.set_margin_end(6);
                    bottom.set_margin_bottom(6);
                    bottom.set_can_target(false);
                    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                    spacer.set_hexpand(true);
                    bottom.append(&spacer);
                    bottom.append(&badge);
                    let vertical_spacer = gtk::Box::new(gtk::Orientation::Vertical, 0);
                    vertical_spacer.set_vexpand(true);
                    badge_anchor.append(&vertical_spacer);
                    badge_anchor.append(&bottom);
                    content.add_overlay(&badge_anchor);
                    content.set_measure_overlay(&badge_anchor, false);
                    content.set_clip_overlay(&badge_anchor, true);
                }
                button.set_child(Some(&content));
                let weak = Rc::downgrade(&i);
                let index = entry.index.clone();
                button.connect_clicked(move |_| {
                    if let Some(i) = weak.upgrade() {
                        i.button_clicks.set(i.button_clicks.get().wrapping_add(1));
                        let modifiers = i
                            .click_modifiers
                            .take()
                            .filter(|(pressed, _)| *pressed == index.get())
                            .map_or_else(gdk::ModifierType::empty, |(_, modifiers)| modifiers);
                        trace_click(&format!("button-click index={}", index.get()));
                        i.dispatch_click(index.get(), modifiers);
                    }
                });
                i.items.append(&button);
                entry.widgets = Some(CellWidgets {
                    button,
                    content,
                    selection,
                    picture,
                    spinner,
                    icon,
                });
            }
            if entries.iter().any(|e| e.widgets.is_none() && i.included(e)) {
                glib::ControlFlow::Continue
            } else {
                i.building.borrow_mut().take();
                let mut previous: Option<gtk::Button> = None;
                for entry in entries.iter() {
                    if let Some(w) = &entry.widgets {
                        i.items.reorder_child_after(&w.button, previous.as_ref());
                        previous = Some(w.button.clone());
                    }
                }
                i.scroller.queue_draw();
                glib::ControlFlow::Break
            }
        });
        self.building.replace(Some(id));
    }
    fn queue_alignment(&self, selected: Option<usize>, same_media: bool) {
        let center = same_media && matches!(self.initial.get(), Some(Alignment::Center(_)));
        self.initial.set(selected.map(if center {
            Alignment::Center
        } else {
            Alignment::Reveal
        }));
    }

    fn align(&self) {
        if self.initial.get().is_none() && self.restore.get().is_none()
            || !self.scroller.is_mapped()
            || self.building.borrow().is_some()
        {
            return;
        }
        let adj = self.scroller.hadjustment();
        let page = adj.page_size();
        if page <= 0. || page > f64::from(self.scroller.width()) + 1. {
            return;
        }
        let entries = self.entries.borrow();
        let mut visible = entries.iter().filter(|entry| self.included(entry));
        let Some(first) = visible.next() else {
            self.initial.set(None);
            self.restore.set(None);
            return;
        };
        let last = visible.next_back();
        let bounds = |entry: &Entry| entry.widgets.as_ref()?.button.compute_bounds(&self.items);
        let (Some(first_bounds), Some(last_bounds)) =
            (bounds(first), bounds(last.unwrap_or(first)))
        else {
            return;
        };
        // Reparented cells can retain the singleton catalog's allocations
        // until GTK lays out the new row. Both endpoints must describe it.
        if first_bounds.width() <= 0.
            || last_bounds.width() <= 0.
            || last.is_some() && (last_bounds.x() - first_bounds.x()).abs() < 1.
            || adj.upper() + 1.
                < f64::from(
                    (first_bounds.x() + first_bounds.width())
                        .max(last_bounds.x() + last_bounds.width()),
                )
        {
            return;
        }
        if let Some(alignment) = self.initial.get() {
            if let Some(bounds) = entries
                .iter()
                .find(|e| e.index.get() == alignment.index() && self.included(e))
                .and_then(|e| e.widgets.as_ref())
                .and_then(|w| w.button.compute_bounds(&self.items))
            {
                let target = alignment.target(
                    f64::from(bounds.x()),
                    f64::from(bounds.width()),
                    adj.value(),
                    page,
                );
                self.initial.set(None);
                drop(entries);
                adj.set_value(target.clamp(adj.lower(), (adj.upper() - page).max(adj.lower())));
            } else {
                self.initial.set(None);
            }
        } else if let Some(offset) = self.restore.take() {
            drop(entries);
            adj.set_value(offset.clamp(adj.lower(), (adj.upper() - page).max(adj.lower())));
        }
    }
    fn visible(&self, entries: &[Entry]) -> std::ops::Range<usize> {
        let adj = self.scroller.hadjustment();
        // Actual allocations include theme padding and fractional HiDPI layout;
        // a guessed fixed pitch can omit a still-visible edge cell.
        let mut shown = entries.iter().enumerate().filter_map(|(n, e)| {
            if !self.included(e) {
                return None;
            }
            let b = e.widgets.as_ref()?.button.compute_bounds(&self.items)?;
            (f64::from(b.x()) < adj.value() + adj.page_size()
                && f64::from(b.x() + b.width()) > adj.value())
            .then_some(n)
        });
        let Some(first) = shown.next() else {
            return 0..0;
        };
        let last = shown.last().unwrap_or(first);
        first..last + 1
    }

    fn drive(self: &Rc<Self>) {
        let blocked = if self.closed.get() {
            Some("closed")
        } else if !self.scroller.is_mapped() {
            Some("unmapped")
        } else if self.building.borrow().is_some() {
            Some("building-cells")
        } else if self.initial.get().is_some() {
            Some("initial-alignment")
        } else if self.retry.borrow().is_some() {
            Some("retry-yield")
        } else if self.validation.borrow().is_some() {
            Some("validation")
        } else {
            None
        };
        if self.diagnostic_blocked.replace(blocked) != blocked {
            pivra::thumbnail_diagnostics::trace(
                "scheduler-state",
                None,
                format_args!("strip={:p} blocked={blocked:?}", Rc::as_ptr(self)),
            );
        }
        if blocked.is_some() {
            return;
        }
        let mut entries = self.entries.borrow_mut();
        let visible = self.visible(&entries);
        let selected = entries
            .iter()
            .position(|e| Some(e.index.get()) == self.selected.get());
        reconsider_evicted(&mut entries, &visible, &self.last_visible, selected);
        let near = visible.start.saturating_sub(2)..(visible.end + 2).min(entries.len());
        self.clock.set(self.clock.get().wrapping_add(1));
        for (n, e) in entries.iter_mut().enumerate() {
            if visible.contains(&n) && self.included(e) {
                e.used = self.clock.get();
            }
            if let Some(w) = &e.widgets {
                if visible.contains(&n)
                    && self.included(e)
                    && matches!(e.phase, Phase::Pending | Phase::Loading)
                {
                    if pivra::discovery::candidate_kind(&e.path)
                        == Some(pivra::media::MediaKind::Video)
                    {
                        w.spinner.stop();
                        w.icon.set_visible(false);
                    } else {
                        w.spinner.start();
                        w.icon.set_visible(false);
                    }
                } else {
                    w.spinner.stop();
                }
            }
        }
        // Hidden work owns these requests until its outcomes (and retry budget)
        // are published. Do not issue a duplicate visible attempt in that gap.
        let warming = self.warming.borrow().is_some();
        let warming_paths = self.warming_paths.borrow();
        let pending = |n: usize| {
            entries[n].phase == Phase::Pending
                && self.included(&entries[n])
                && (!warming || !warming_paths.contains(&entries[n].path))
        };
        let next = selected
            .filter(|&n| pending(n))
            .or_else(|| visible.clone().find(|&n| pending(n)))
            .or_else(|| near.clone().find(|&n| pending(n)))
            .or_else(|| (0..entries.len()).find(|&n| pending(n)));
        drop(warming_paths);
        if let Some(active) = self.active.borrow().as_ref() {
            if let Some(next) = next {
                if !active.token.is_cancelled()
                    && visible.contains(&next)
                    && !entries
                        .iter()
                        .position(|e| e.path == active.path)
                        .is_some_and(|n| near.contains(&n))
                {
                    trace("cancel-visible-priority", &active.path);
                    active.token.cancel();
                }
            }
            return;
        }
        let Some(n) = next else {
            return;
        };
        let path = entries[n].path.clone();
        trace(
            if Some(n) == selected {
                "admit-selected"
            } else if visible.contains(&n) {
                "admit-visible"
            } else {
                "admit-background"
            },
            &path,
        );
        entries[n].phase = Phase::Loading;
        drop(entries);
        let token = gio::Cancellable::new();
        let epoch = self.epoch.get();
        self.started.set(self.started.get().saturating_add(1));
        self.active.replace(Some(Active {
            path: path.clone(),
            token: token.clone(),
            epoch,
        }));
        let scale = self.scroller.scale_factor().clamp(1, 2);
        let worker_path = path.clone();
        let worker_token = token.clone();
        let job = gio::spawn_blocking(move || {
            trace("worker-start", &worker_path);
            if worker_token.is_cancelled() {
                return Work::Cancelled;
            }
            if crate::raw_loader::enabled() && crate::raw_loader::is_dng(&worker_path) {
                let identity = FileKey::read(&worker_path);
                return match (
                    identity,
                    crate::raw_loader::load(&worker_path, &worker_token),
                ) {
                    (Ok(key), Ok(texture))
                        if !worker_token.is_cancelled()
                            && FileKey::read(&worker_path).ok().as_ref() == Some(&key) =>
                    {
                        let decoded = texture_cost(texture.width() as u32, texture.height() as u32)
                            .unwrap_or(usize::MAX);
                        match display_texture(&texture, scale) {
                            Ok(small) => Work::Hit(small, key, None, decoded),
                            Err(e) => Work::Failed(e),
                        }
                    }
                    (_, _) if worker_token.is_cancelled() => Work::Cancelled,
                    (Err(e), _) => Work::Failed(format!("DNG identity: {e}")),
                    (_, Err(e)) => Work::Failed(e),
                    _ => Work::Failed("DNG source changed during decode".into()),
                };
            }
            let response = match Manager::session().resolve(&worker_path, &worker_token) {
                Ok(response) => response,
                Err(Error::Busy) => return Work::Busy,
                Err(Error::Cancelled) => return Work::Cancelled,
                Err(error) => return provider_failure(error),
            };
            if let Some(candidate) = response.candidate() {
                let cached = cache_work(candidate, &worker_token, response.deadline(), scale);
                if matches!(&cached, Work::Hit(..)) {
                    return cached;
                }
                if let Some(generated) = response.memory() {
                    return memory_work(generated, &worker_token, response.deadline(), scale);
                }
                if Manager::session().id() == pivra::thumbnail_provider::ProviderId::Freedesktop {
                    return match Manager::session().recover_cache(
                        &response,
                        &worker_path,
                        &worker_token,
                    ) {
                        Ok(generated) => {
                            memory_work(&generated, &worker_token, response.deadline(), scale)
                        }
                        Err(Error::Cancelled) => Work::Cancelled,
                        Err(Error::Busy) => Work::Busy,
                        Err(error) => {
                            Work::Failed(format!("thumbnail resolve/recovery: {error:?}"))
                        }
                    };
                }
                return cached;
            }
            if let Some(generated) = response.memory() {
                return memory_work(generated, &worker_token, response.deadline(), scale);
            }
            let detail = match response.resolved() {
                pivra::thumbnail_manager::Resolved::Unavailable(outcome) => {
                    format!("provider unavailable: {outcome:?}")
                }
                _ => "provider returned no cache or pixels".into(),
            };
            Work::Failed(detail)
        });
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = job
                .await
                .unwrap_or_else(|_| Work::Failed("thumbnail worker failed".into()));
            pivra::thumbnail_diagnostics::trace(
                "worker-result",
                Some(&path),
                match &result {
                    Work::Hit(..) => "hit".to_string(),
                    Work::Busy => "busy".into(),
                    Work::Cancelled => "cancelled".into(),
                    Work::Failed(e) => format!("permanent/unknown failure: {e}"),
                    Work::TransientFailure(e) => format!("transient failure: {e}"),
                },
            );
            let Some(i) = weak.upgrade() else {
                return;
            };
            let valid = i
                .active
                .borrow()
                .as_ref()
                .is_some_and(|a| a.token == token && a.epoch == epoch);
            if !valid {
                trace("discard-worker-identity", &path);
                return;
            }
            i.active.borrow_mut().take();
            if i.closed.get() {
                return;
            }
            let mut retry_delay = 30;
            let mut entries = i.entries.borrow_mut();
            if let Some(entry) = entries.iter_mut().find(|e| e.path == path) {
                let stale = token.is_cancelled() || epoch != i.epoch.get();
                entry.phase = Phase::Failed;
                match result {
                    _ if stale => {
                        trace("discard-stale-or-cancelled", &path);
                        entry.phase = Phase::Pending;
                    }
                    Work::Hit(texture, source, cache, decoded_cost) => {
                        i.decoded_max.set(i.decoded_max.get().max(decoded_cost));
                        // Identity was verified on the worker before publication;
                        // source rescans invalidate the window epoch as well.
                        let cost =
                            display_cost(texture.width(), texture.height()).unwrap_or(usize::MAX);
                        if cost <= BUDGET {
                            entry.cost = cost;
                            entry.texture = Some(texture.clone());
                            entry.phase = Phase::Ready;
                            entry.used = i.clock.get();
                            if let Some(w) = &entry.widgets {
                                w.picture.set_paintable(Some(&texture));
                                w.icon.set_visible(false);
                            }
                        }
                        entry.keys = Some((source, cache));
                    }
                    Work::Busy => {
                        trace("busy-deferred", &path);
                        entry.phase = Phase::Pending;
                    }
                    Work::Cancelled => {
                        trace("terminal-cancelled", &path);
                        entry.phase = Phase::Failed;
                    }
                    Work::Failed(error) => {
                        pivra::thumbnail_diagnostics::trace(
                            "terminal-failure",
                            Some(&path),
                            &error,
                        );
                    }
                    Work::TransientFailure(error) => {
                        if retry_failure_once(&mut entry.failure_retries) {
                            entry.phase = Phase::Pending;
                            retry_delay = 250;
                            pivra::thumbnail_diagnostics::trace(
                                "failure-retry",
                                Some(&path),
                                format_args!("attempt=2/2 delay_ms=250 error={error}"),
                            );
                        } else {
                            pivra::thumbnail_diagnostics::trace(
                                "terminal-failure",
                                Some(&path),
                                &error,
                            );
                        }
                    }
                }
                if let Some(w) = &entry.widgets {
                    w.spinner.stop();
                    w.icon.set_visible(entry.phase == Phase::Failed);
                }
            }
            // LRU bounds apply to widget paintables as well, not just a side map.
            while entries.iter().map(|e| e.cost).sum::<usize>() > BUDGET
                || entries.iter().filter(|e| e.texture.is_some()).count() > LIMIT
            {
                let visible = i.visible(&entries);
                let victim = entries
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| e.texture.is_some())
                    .min_by_key(|(n, e)| {
                        (
                            Some(e.index.get()) == i.selected.get(),
                            visible.contains(n) && i.included(e),
                            e.used,
                        )
                    })
                    .map(|(n, _)| n);
                let Some(n) = victim else {
                    break;
                };
                let e = &mut entries[n];
                trace("evict", &e.path);
                e.texture = None;
                e.cost = 0;
                e.phase = Phase::Evicted;
                if let Some(w) = &e.widgets {
                    w.picture.set_paintable(None::<&gdk::Texture>);
                    w.icon.set_visible(false);
                }
            }
            drop(entries);
            // Yield even on Busy; no unbounded idle retry loop or queued decoders.
            let weak = Rc::downgrade(&i);
            let id = glib::timeout_add_local_once(
                std::time::Duration::from_millis(retry_delay),
                move || {
                    if let Some(i) = weak.upgrade() {
                        i.retry.borrow_mut().take();
                        i.drive();
                    }
                },
            );
            i.retry.replace(Some(id));
        });
    }
}
// A viewport wider than the RAM budget must not endlessly decode/evict the
// same visible images. Budget-evicted entries are reconsidered on viewport or
// catalog change, not on every paint/worker completion.
fn cache_work(
    candidate: &pivra::thumbnail_provider::Candidate,
    worker_token: &gio::Cancellable,
    deadline: std::time::Instant,
    scale: i32,
) -> Work {
    if !candidate.still_current(worker_token) {
        return if worker_token.is_cancelled() {
            Work::Cancelled
        } else {
            Work::Failed("thumbnail identity changed before decode".into())
        };
    }
    let context = glib::MainContext::new();
    let request = pivra::thumbnail_provider::Request {
        source: &candidate.source,
        cancel: worker_token,
        deadline,
    };
    let mut control = pivra::thumbnail_manager::CacheControl::new(&request, &context);
    let frame = context.block_on(crate::image_loader::preload(
        &candidate.thumbnail.path,
        control.cancellable(),
        BUDGET,
    ));
    if frame.is_ok() {
        control.complete();
    }
    if let Err(error) = request.check_control(std::time::Instant::now()) {
        return match error {
            Error::Cancelled => Work::Cancelled,
            Error::TimedOut => Work::TransientFailure("Thumbnail timed out".into()),
            error => provider_failure(error),
        };
    }
    match frame {
        Ok(frame) if candidate.still_current(worker_token) => {
            if worker_token.is_cancelled() {
                return Work::Cancelled;
            }
            let texture = frame.texture();
            let decoded_cost =
                texture_cost(texture.width() as u32, texture.height() as u32).unwrap_or(usize::MAX);
            match display_texture(&texture, scale) {
                Ok(texture)
                    if !worker_token.is_cancelled() && std::time::Instant::now() < deadline =>
                {
                    Work::Hit(
                        texture,
                        candidate.source.clone(),
                        Some(candidate.thumbnail.clone()),
                        decoded_cost,
                    )
                }
                Ok(_) => Work::Cancelled,
                Err(error) => Work::Failed(error),
            }
        }
        Ok(_) if worker_token.is_cancelled() => Work::Cancelled,
        Ok(_) => Work::Failed("thumbnail identity changed during decode".into()),
        Err(error) => Work::Failed(format!("Thumbnail decode failed: {error}")),
    }
}
fn memory_work(
    generated: &pivra::freedesktop_generator::GeneratedThumbnail,
    worker_token: &gio::Cancellable,
    deadline: std::time::Instant,
    scale: i32,
) -> Work {
    if worker_token.is_cancelled() || std::time::Instant::now() >= deadline {
        return Work::Cancelled;
    }
    if FileKey::read(&generated.source.path).ok().as_ref() != Some(&generated.source) {
        return Work::Failed("Source changed".into());
    }
    match thumbnail_pixels::from_rgba(
        &generated.pixels,
        generated.width as i32,
        generated.height as i32,
        generated.stride,
        display_size(generated.width as i32, generated.height as i32, scale),
    ) {
        Ok(texture)
            if !worker_token.is_cancelled()
                && std::time::Instant::now() < deadline
                && FileKey::read(&generated.source.path).ok().as_ref()
                    == Some(&generated.source) =>
        {
            Work::Hit(
                texture,
                generated.source.clone(),
                None,
                generated.pixels.len(),
            )
        }
        Ok(_) => Work::Cancelled,
        Err(e) => Work::Failed(e),
    }
}

fn reconsider_evicted(
    entries: &mut [Entry],
    visible: &std::ops::Range<usize>,
    last: &Cell<Option<(usize, usize)>>,
    selected: Option<usize>,
) {
    let range = Some((visible.start, visible.end));
    if last.replace(range) != range {
        for (n, e) in entries.iter_mut().enumerate() {
            if (visible.contains(&n) || Some(n) == selected) && e.phase == Phase::Evicted {
                trace("rehydrate-after-viewport-or-selection", &e.path);
                e.phase = Phase::Pending;
            }
        }
    }
}
// Only resample already sandbox-decoded pixels. No file parsing or new decoder.
// Normalize to RGBA8 and at most 2x cell density. Charge 8 bytes/pixel:
// owned RGBA8 pixels + a renderer upload. 64 * 192*160*8 < 16 MiB.
// The main photo's conservative 32-byte estimate remains unchanged.
#[path = "thumbnail_pixels.rs"]
mod thumbnail_pixels;
fn display_texture(texture: &gdk::Texture, scale: i32) -> Result<gdk::Texture, String> {
    thumbnail_pixels::prepare(
        texture,
        display_size(texture.width(), texture.height(), scale),
    )
}

// User-facing click diagnosis is opt-in and independent of thumbnail decode logs.
// A deferred click must still address the very same catalog item.
fn fallback_target_valid(
    pressed_epoch: u64,
    current_epoch: u64,
    index: usize,
    pressed_path: &std::path::Path,
    entries: &[Entry],
) -> bool {
    pressed_epoch == current_epoch
        && entries
            .iter()
            .any(|entry| entry.index.get() == index && entry.path == pressed_path)
}

fn trace_click(event: &str) {
    if std::env::var_os("PIVRA_TRACE_CLICKS").is_some_and(|value| value == "1") {
        eprintln!("[pivra-click] {event}");
    }
}

// Explicit opt-in diagnostics only; never an unbounded in-memory event history.
fn trace(event: &str, path: &std::path::Path) {
    pivra::thumbnail_diagnostics::trace(event, Some(path), "");
}

// Only typed, explicitly transient failures may spend the single retry.
// Busy is admission, while unknown decoder/format/permission errors stay terminal.
fn provider_failure(error: Error) -> Work {
    match error {
        Error::Busy => Work::Busy,
        Error::Cancelled => Work::Cancelled,
        Error::TimedOut | Error::ProviderTemporarilyUnavailable => {
            Work::TransientFailure(format!("{error:?}"))
        }
        _ => Work::Failed(format!("{error:?}")),
    }
}
// One bounded retry for a current failed request. Paint/scroll never resets it.
fn retry_failure_once(retries: &mut u8) -> bool {
    if *retries == 0 {
        *retries = 1;
        true
    } else {
        false
    }
}

enum Work {
    Hit(gdk::Texture, FileKey, Option<FileKey>, usize),
    Failed(String),
    TransientFailure(String),
    Cancelled,
    Busy,
}
impl Drop for Inner {
    fn drop(&mut self) {
        self.pause();
        self.disconnect();
        if let Some(id) = self.building.borrow_mut().take() {
            id.remove();
        }
    }
}

#[cfg(test)]
#[path = "thumbnail_strip/tests.rs"]
mod tests;
