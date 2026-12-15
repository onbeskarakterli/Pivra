//! Per-window presentation and cancellation. Glycin normalizes EXIF orientation.

#[path = "actual_paintable.rs"]
pub(super) mod actual_paintable;
#[path = "animation.rs"]
mod animation;
#[path = "gpu_video.rs"]
pub(crate) mod gpu_video;
#[path = "information_panel.rs"]
mod information_panel;
#[path = "image_view/interaction.rs"]
mod interaction;
#[path = "minimap.rs"]
mod minimap;
#[path = "photo_transition.rs"]
mod photo_transition;
#[path = "image_view/pinch.rs"]
pub(crate) mod pinch;
#[path = "image_view/presentation.rs"]
mod presentation;
#[path = "image_view/presentation_trace.rs"]
mod presentation_trace;
#[path = "thumbnail_overlay.rs"]
pub(crate) mod thumbnail_overlay;
#[path = "video_controls.rs"]
mod video_controls;
#[path = "video_inhibit.rs"]
mod video_inhibit;
#[path = "video_loop.rs"]
pub(crate) mod video_loop;
#[path = "video_positions.rs"]
mod video_positions;
#[path = "video_speed.rs"]
pub(crate) mod video_speed;
#[path = "image_view/zoom_feedback.rs"]
mod zoom_feedback;
use adw::prelude::*;
use gtk::{gio, glib};
pub(super) use interaction::install_interaction;
use interaction::install_video_interaction;
use pivra::viewing::{Resampling, Transform, ViewMode};
use presentation::manual;
pub(super) use presentation::{present_animation_frame, present_filtered};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
};

#[path = "image_requests.rs"]
mod image_requests;
#[path = "preload.rs"]
mod preload;
use image_requests::LoadSlot;
use pivra::image_cache::texture_cost;
use pivra::image_pipeline::Phase;
#[derive(Clone)]
pub(super) struct ImageView {
    overlay: gtk::Overlay,
    thumbnail_strip: thumbnail_overlay::ThumbnailStrip,
    picture: gtk::Picture,
    frame_trace: Option<Rc<presentation_trace::Observer>>,
    video: gtk::Picture,
    video_stream: Rc<RefCell<Option<gtk::MediaFile>>>,
    video_surface: Rc<RefCell<Option<gtk::gdk::Surface>>>,
    video_error_handler: Rc<RefCell<Option<glib::SignalHandlerId>>>,
    video_ready_handler: Rc<RefCell<Option<glib::SignalHandlerId>>>,
    video_transform: Rc<RefCell<Transform>>,
    video_path: Rc<RefCell<Option<PathBuf>>>,
    video_positions: Rc<RefCell<video_positions::ResumePositions>>,

    video_controls: video_controls::Controls,
    status: gtk::Label,
    loading_spinner: gtk::Spinner,
    slot: Rc<LoadSlot>,
    window: glib::WeakRef<adw::ApplicationWindow>,
    mode_action: gio::SimpleAction,
    texture: Rc<RefCell<Option<gtk::gdk::Texture>>>,
    transform: Rc<RefCell<Transform>>,
    filter: Rc<Cell<Resampling>>,
    zoom_wheel: Rc<Cell<bool>>,
    requested: Rc<RefCell<Option<PathBuf>>>,
    decoded_key: Rc<RefCell<Option<pivra::image_cache::FileKey>>>,
    edit_revision: Rc<Cell<u64>>,
    edit_history: Rc<RefCell<pivra::image_edit::history::History>>,
    prefetch: Rc<RefCell<preload::State>>,
    phase: Rc<Cell<Phase>>,
    animation_generation: Rc<Cell<u64>>,
    animation_controls: animation::Controls,
    transition: Rc<photo_transition::Transition>,
    slideshow_paused: Rc<Cell<bool>>,
    video_observer: Rc<RefCell<Option<VideoObserver>>>,
    information: Rc<information_panel::Panel>,
    minimap: Rc<minimap::Map>,
    video_inhibit: Rc<video_inhibit::VideoInhibit>,
}
#[allow(dead_code, reason = "Standalone image probes omit comparison")]
pub(super) fn animated_source(path: &std::path::Path) -> bool {
    animation::is_animated_file(path)
}

type VideoObserver = Box<dyn Fn(Option<&gtk::MediaFile>)>;

impl ImageView {
    pub(super) fn new(window: &adw::ApplicationWindow) -> Self {
        let picture = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::ScaleDown)
            .can_shrink(true)
            .hexpand(true)
            .vexpand(true)
            .build();
        let status = gtk::Label::new(None);
        status.set_wrap(true);
        status.set_halign(gtk::Align::Center);
        status.set_valign(gtk::Align::Center);
        let overlay = gtk::Overlay::new();
        overlay.set_hexpand(true);
        overlay.set_vexpand(true);
        overlay.set_child(Some(&picture));
        let transition = photo_transition::Transition::new(&overlay, &picture);
        // Native GTK media playback is an intentionally small first video
        // milestone. The backend depends on installed media codecs.
        let video = gtk::Picture::new();
        video.set_widget_name("video-content");
        video.set_hexpand(true);
        video.set_vexpand(true);
        video.set_content_fit(gtk::ContentFit::Fill);
        video.set_can_shrink(true);
        video.set_overflow(gtk::Overflow::Hidden);
        video.set_visible(false);
        let video_stream: Rc<RefCell<Option<gtk::MediaFile>>> = Rc::default();
        let video_path = Rc::default();
        let video_positions = Rc::new(RefCell::new(video_positions::ResumePositions::new()));
        overlay.add_overlay(&video);
        overlay.set_measure_overlay(&video, false);
        overlay.add_overlay(&status);
        let loading_spinner = gtk::Spinner::new();
        loading_spinner.set_widget_name("photo-loading-spinner");
        loading_spinner.set_halign(gtk::Align::Center);
        loading_spinner.set_valign(gtk::Align::Center);
        loading_spinner.set_can_target(false);
        loading_spinner.set_spinning(true);
        loading_spinner.set_visible(false);
        overlay.add_overlay(&loading_spinner);
        overlay.set_measure_overlay(&loading_spinner, false);
        // UI admission follows the same session provider as the strip worker.
        // Preserve GNOME's capability gate; Freedesktop does not require GNOME.
        let thumbnails_available = match pivra::thumbnail_manager::Manager::session().id() {
            pivra::thumbnail_provider::ProviderId::Gnome => {
                pivra::thumbnail::Provider::discover(None).capability()
                    != pivra::thumbnail::Capability::Unavailable
            }
            pivra::thumbnail_provider::ProviderId::Freedesktop => true,
        };
        let thumbnail_strip = thumbnail_overlay::install(window, &overlay, thumbnails_available);
        let phase = Rc::new(Cell::new(Phase::Requested));
        let closing_phase = phase.clone();
        window.connect_close_request(move |_| {
            closing_phase.set(Phase::Cancelled);
            glib::Propagation::Proceed
        });
        let destroyed_phase = phase.clone();
        window.connect_destroy(move |_| destroyed_phase.set(Phase::Cancelled));
        let prefetch = preload::State::new();
        let closing_prefetch = prefetch.clone();
        window.connect_close_request(move |_| {
            closing_prefetch.borrow_mut().close();
            glib::Propagation::Proceed
        });
        let destroyed_prefetch = prefetch.clone();
        window.connect_destroy(move |_| destroyed_prefetch.borrow_mut().close());
        let animation_controls = animation::Controls::new();
        overlay.add_overlay(&animation_controls.bar);
        overlay.set_measure_overlay(&animation_controls.bar, false);
        let video_controls = video_controls::Controls::new(window);
        let closing_controls = video_controls.clone();
        window.connect_destroy(move |_| closing_controls.shutdown());
        overlay.add_overlay(&video_controls.bar);
        overlay.set_measure_overlay(&video_controls.bar, false);
        // Only physical pointer movement may reset the controls' idle timer.
        // GTK can dispatch repeated motion events while overlay children redraw;
        // those must not keep fullscreen controls visible indefinitely.
        let motion = gtk::EventControllerMotion::new();
        let last_pointer = Rc::new(Cell::new(None::<(f64, f64)>));
        let previous = last_pointer.clone();
        let reveal = video_controls.clone();
        motion.connect_motion(move |_, x, y| {
            let moved = previous
                .get()
                .is_none_or(|(px, py)| (x - px).abs() >= 2.0 || (y - py).abs() >= 2.0);
            if moved {
                previous.set(Some((x, y)));
                reveal.reveal();
            }
        });
        let previous = last_pointer.clone();
        motion.connect_leave(move |_| previous.set(None));
        overlay.add_controller(motion);
        // The thumbnail controls are bottom-aligned overlay siblings. Their
        // bottom margin already accounts for the strip's visible height.
        // Keep the timeline directly above their allocated button height.
        let mut child = overlay.first_child();
        while let Some(widget) = child {
            if widget.widget_name() == "thumbnail-controls" {
                if let Ok(thumbnail_controls) = widget.downcast::<gtk::Box>() {
                    let bar = animation_controls.bar.downgrade();
                    let video_bar = video_controls.bar.downgrade();
                    let align = move |controls: &gtk::Box| {
                        if let Some(bar) = bar.upgrade() {
                            let button_height = controls.height().max(30);
                            let offset = if controls.is_visible() {
                                controls.margin_bottom() + button_height + 2
                            } else {
                                2
                            };
                            if bar.margin_bottom() != offset {
                                bar.set_margin_bottom(offset);
                            }
                            if let Some(video_bar) = video_bar.upgrade() {
                                video_bar.set_margin_bottom(offset);
                            }
                        }
                    };
                    align(&thumbnail_controls);
                    let align = Rc::new(align);
                    let changed = align.clone();
                    thumbnail_controls.connect_notify_local(Some("visible"), move |controls, _| {
                        changed(controls);
                    });
                    let changed = align.clone();
                    thumbnail_controls.connect_notify_local(
                        Some("margin-bottom"),
                        move |controls, _| {
                            changed(controls);
                        },
                    );
                    thumbnail_controls.connect_notify_local(Some("height"), move |controls, _| {
                        align(controls);
                    });
                }
                break;
            }
            child = widget.next_sibling();
        }
        let animation_generation = Rc::new(Cell::new(0_u64));
        for signal in [false, true] {
            let generation = animation_generation.clone();
            if signal {
                window.connect_destroy(move |_| generation.set(generation.get().wrapping_add(1)));
            } else {
                window.connect_close_request(move |_| {
                    generation.set(generation.get().wrapping_add(1));
                    glib::Propagation::Proceed
                });
            }
        }
        let slot = Rc::new(LoadSlot::default());
        let closing = slot.clone();
        window.connect_close_request(move |_| {
            closing.cancel();
            glib::Propagation::Proceed
        });
        let destroying = slot.clone();
        window.connect_destroy(move |_| destroying.cancel());
        let mode_action = gio::SimpleAction::new_stateful(
            "image-mode",
            Some(glib::VariantTy::STRING),
            &pivra::settings::load_view_mode().id().to_variant(),
        );
        mode_action.set_enabled(false);
        let texture: Rc<RefCell<Option<gtk::gdk::Texture>>> = Rc::default();
        let closing_texture = texture.clone();
        window.connect_close_request(move |_| {
            closing_texture.borrow_mut().take();
            glib::Propagation::Proceed
        });
        let destroyed_texture = texture.clone();
        window.connect_destroy(move |_| {
            destroyed_texture.borrow_mut().take();
        });
        let transform = Rc::new(RefCell::new(Transform::default()));
        let filter = Rc::new(Cell::new(pivra::settings::load_resampling()));
        let zoom_wheel = Rc::new(Cell::new(false));
        let video_transform = Rc::new(RefCell::new(Transform::default()));
        install_video_interaction(
            &video,
            video_stream.clone(),
            video_transform.clone(),
            &mode_action,
            zoom_wheel.clone(),
        );
        install_interaction(
            &picture,
            texture.clone(),
            transform.clone(),
            &mode_action,
            filter.clone(),
            zoom_wheel.clone(),
        );
        zoom_feedback::install(
            window,
            &mode_action,
            (&picture, &transform),
            (&video, &video_transform),
        );
        let mode_transform = transform.clone();
        let weak_picture = picture.downgrade();
        let current_texture = texture.clone();
        let mode_filter = filter.clone();
        let mode_video = video.downgrade();
        let mode_video_transform = video_transform.clone();
        mode_action.connect_activate(move |action, parameter| {
            let Some(mode) = parameter.and_then(|v| v.str()).and_then(ViewMode::from_id) else {
                return;
            };
            mode_transform.borrow_mut().reset();
            mode_video_transform.borrow_mut().reset();
            if let Some(video) = mode_video.upgrade() {
                if let Some(paintable) = video
                    .paintable()
                    .and_then(|p| p.downcast::<actual_paintable::ActualPaintable>().ok())
                {
                    paintable.set_mode(mode);
                    paintable.invalidate_contents();
                }
            }
            action.set_state(&mode.id().to_variant());
            pivra::settings::save_view_mode(mode);
            if let Some(picture) = weak_picture.upgrade() {
                present_filtered(
                    &picture,
                    current_texture.borrow().as_ref(),
                    mode.id(),
                    mode_transform.clone(),
                    mode_filter.clone(),
                );
            }
        });
        window.add_action(&mode_action);
        let quality_action = gio::SimpleAction::new_stateful(
            "image-resampling",
            Some(glib::VariantTy::STRING),
            &filter.get().id().to_variant(),
        );
        let weak_picture = picture.downgrade();
        let current_texture = texture.clone();
        let state = transform.clone();
        let chosen = filter.clone();
        let mode = mode_action.clone();
        quality_action.connect_activate(move |action, parameter| {
            let Some(value) = parameter
                .and_then(|v| v.str())
                .and_then(Resampling::from_id)
            else {
                return;
            };
            chosen.set(value);
            pivra::settings::save_resampling(value);
            action.set_state(&value.id().to_variant());
            if let Some(picture) = weak_picture.upgrade() {
                let mode = mode.state();
                let id = mode.as_ref().and_then(|v| v.str()).unwrap_or("fit");
                present_filtered(
                    &picture,
                    current_texture.borrow().as_ref(),
                    id,
                    state.clone(),
                    chosen.clone(),
                );
            }
        });
        window.add_action(&quality_action);
        let minimap = minimap::Map::new(
            &picture,
            texture.clone(),
            transform.clone(),
            &mode_action,
            filter.clone(),
            phase.clone(),
        );
        overlay.add_overlay(minimap.widget());
        overlay.set_measure_overlay(minimap.widget(), false);
        let view = Self {
            frame_trace: presentation_trace::Observer::new(&picture, window),
            video_inhibit: video_inhibit::VideoInhibit::new(window),
            minimap,
            information: information_panel::Panel::new(),
            transition,
            slideshow_paused: Rc::new(Cell::new(false)),
            video_observer: Rc::default(),
            animation_controls,
            video_controls,
            animation_generation,
            thumbnail_strip,
            video,
            video_stream,
            video_surface: Rc::default(),
            video_error_handler: Rc::default(),
            video_ready_handler: Rc::default(),
            video_transform,
            video_path,
            video_positions,
            mode_action,
            prefetch,
            phase,
            requested: Rc::default(),
            decoded_key: Rc::default(),
            edit_revision: Rc::default(),
            edit_history: Rc::default(),
            filter,
            zoom_wheel,
            transform,
            texture,
            overlay,
            picture,
            status,
            loading_spinner,
            slot,
            window: window.downgrade(),
        };
        // Disconnect callbacks before dropping streams; error recovery holds a
        // view only until this explicit detach, not past close/unrealize.
        let transition = view.transition.clone();
        window.connect_destroy(move |_| transition.shutdown());
        let information = view.information.clone();
        window.connect_destroy(move |_| information.close());
        let inhibitor = view.video_inhibit.clone();
        window.connect_destroy(move |_| inhibitor.close());
        let inhibitor = view.video_inhibit.clone();
        window.connect_close_request(move |_| {
            inhibitor.close();
            glib::Propagation::Proceed
        });
        let minimap = view.minimap.clone();
        window.connect_destroy(move |_| minimap.close());
        let minimap = view.minimap.clone();
        window.connect_close_request(move |_| {
            minimap.close();
            glib::Propagation::Proceed
        });
        let information = view.information.clone();
        window.connect_close_request(move |_| {
            information.close();
            glib::Propagation::Proceed
        });
        let closing = view.clone();
        window.connect_close_request(move |_| {
            closing.transition.shutdown();
            closing.stop_video();
            glib::Propagation::Proceed
        });
        let closing = view.clone();
        window.connect_unrealize(move |_| closing.stop_video());
        let closing = view.clone();
        window.connect_destroy(move |_| closing.stop_video());
        view
    }

    #[allow(dead_code)] // Standalone view probes do not export video frames.
    /// Snapshot the current backend's video content at its oriented source size.
    pub(super) fn capture_frame(
        &self,
        path: &std::path::Path,
    ) -> Result<gtk::gdk::Texture, String> {
        if self.video_path.borrow().as_deref() != Some(path) || !self.video.is_mapped() {
            return Err("Video frame is not ready".into());
        }
        let stream = self.video_stream.borrow();
        let media = stream.as_ref().ok_or("Video is not ready")?;
        if !media.is_prepared() || media.error().is_some() {
            return Err("Video frame is not ready".into());
        }
        // Snapshot the live MediaFile. Its static image may be empty or lack
        // the rotation and crop applied by the backend's video paintable.
        let width = media.intrinsic_width();
        let height = media.intrinsic_height();
        if width <= 0 || height <= 0 {
            return Err("Video frame dimensions are unavailable".into());
        }
        let snapshot = gtk::Snapshot::new();
        gtk::gdk::prelude::PaintableExt::snapshot(
            media,
            &snapshot,
            f64::from(width),
            f64::from(height),
        );
        let node = snapshot.to_node().ok_or("No video frame available")?;
        let window = self.window.upgrade().ok_or("Window is closed")?;
        let renderer = window.renderer().ok_or("Video renderer is unavailable")?;
        let viewport = gtk::graphene::Rect::new(0., 0., width as f32, height as f32);
        Ok(renderer.render_texture(&node, Some(&viewport)))
    }

    #[allow(
        dead_code,
        reason = "Used by the production window, not standalone example probes"
    )]
    pub(super) fn video_widget(&self) -> &gtk::Picture {
        &self.video
    }
    #[allow(
        dead_code,
        reason = "Standalone probes do not install the export action"
    )]
    pub(super) fn on_video_visibility(&self, observe: impl Fn(Option<gtk::MediaFile>) + 'static) {
        let stream = self.video_stream.clone();
        self.video.connect_visible_notify(move |picture| {
            let media = if picture.is_visible() {
                stream.borrow().clone()
            } else {
                None
            };
            observe(media);
        });
    }

    #[allow(dead_code)] // Native production-window probes inspect the actual selected stream.
    pub(super) fn current_video(&self) -> Option<gtk::MediaFile> {
        self.video_stream.borrow().clone()
    }

    /// Bounded queue diagnostics for native/controlled probes; no product UI.
    #[allow(dead_code)]
    pub(super) fn set_zoom_wheel_enabled(&self, enabled: bool) {
        self.zoom_wheel.set(enabled);
    }
    /// Share the existing input preference with the toolbar, not a second zoom flag.
    #[allow(
        dead_code,
        reason = "Standalone rendering probes omit the production toolbar"
    )]
    pub(super) fn zoom_wheel_state(&self) -> Rc<Cell<bool>> {
        self.zoom_wheel.clone()
    }

    // Lifecycle probes consume this diagnostic; production has no stats UI.
    #[allow(dead_code, reason = "Used by selected standalone lifecycle probes")]
    pub(super) fn load_stats(&self) -> image_requests::LoadStats {
        self.slot.stats()
    }

    #[allow(dead_code)] // Used by the production window, only a subset of standalone probes.
    pub(super) fn set_thumbnail_catalog(
        &self,
        photos: &[(usize, PathBuf)],
        selected: Option<usize>,
    ) {
        self.thumbnail_strip.set_catalog(photos, selected);
    }
    #[allow(dead_code, reason = "Standalone probes omit the open-file action")]
    pub(super) fn begin_thumbnail_catalog(&self) {
        self.thumbnail_strip.begin_catalog();
    }
    #[allow(dead_code)]
    pub(super) fn finish_initial_thumbnail_catalog(&self, selected: Option<usize>) {
        self.thumbnail_strip.finish_initial_catalog(selected);
    }
    #[allow(dead_code)]
    pub(super) fn thumbnail_stats(&self) -> thumbnail_overlay::ThumbnailStats {
        self.thumbnail_strip.stats()
    }
    #[allow(dead_code)]
    pub(super) fn invalidate_thumbnails(&self) {
        self.thumbnail_strip.invalidate();
    }
    #[allow(dead_code)]
    pub(super) fn on_thumbnail_select(&self, callback: impl Fn(usize) + 'static) {
        self.thumbnail_strip.on_select(callback);
    }
    #[allow(
        dead_code,
        reason = "Standalone probes omit the window selection action"
    )]
    pub(super) fn install_thumbnail_selection(&self, window: &adw::ApplicationWindow) {
        self.thumbnail_strip.install_selection_action(window);
    }

    #[allow(
        dead_code,
        reason = "Standalone probes omit the thumbnail context menu"
    )]
    pub(super) fn thumbnail_widget(&self) -> &gtk::ScrolledWindow {
        self.thumbnail_strip.widget()
    }

    #[allow(
        dead_code,
        reason = "Standalone probes omit the strip menu integration"
    )]
    pub(super) fn watch_thumbnail_popup(&self, popup: &gtk::Popover) {
        self.thumbnail_strip.watch_popup(popup);
    }

    #[allow(
        dead_code,
        reason = "Standalone probes omit the strip menu integration"
    )]
    pub(super) fn dismiss_thumbnail_popups(&self) {
        self.thumbnail_strip.close_popups();
    }

    #[allow(dead_code, reason = "Standalone probes omit the comparison controller")]
    pub(super) fn bind_thumbnail_compare(&self, action: &gtk::gio::SimpleAction) {
        self.thumbnail_strip.bind_compare(action);
    }

    #[allow(dead_code, reason = "Standalone probes omit batch conversion")]
    pub(super) fn thumbnail_selection_button(&self) -> glib::WeakRef<gtk::MenuButton> {
        self.thumbnail_strip.selection_button()
    }

    #[allow(dead_code, reason = "Standalone probes omit batch commands")]
    pub(super) fn marked_thumbnails(&self) -> Vec<PathBuf> {
        self.thumbnail_strip.marked_paths()
    }

    #[allow(dead_code, reason = "Standalone probes omit thumbnail context menus")]
    pub(super) fn thumbnail_menu_target(
        &self,
        x: f64,
        y: f64,
        keyboard: bool,
    ) -> Option<(PathBuf, bool)> {
        self.thumbnail_strip.menu_target(x, y, keyboard)
    }

    #[allow(dead_code)]
    pub(super) fn clear_thumbnail_select(&self) {
        self.thumbnail_strip.clear_on_select();
    }
    pub(super) fn picture(&self) -> &gtk::Picture {
        &self.picture
    }

    pub(super) fn widget(&self) -> &gtk::Overlay {
        &self.overlay
    }
    #[allow(
        dead_code,
        reason = "Standalone rendering probes do not install a sidebar"
    )]
    pub(super) fn information_widget(&self) -> &gtk::Revealer {
        self.information.widget()
    }
    #[allow(
        dead_code,
        reason = "Standalone rendering probes do not install a sidebar"
    )]
    pub(super) fn show_information(&self, show: bool) {
        self.information.show(show);
    }

    #[allow(dead_code, reason = "Standalone image probes omit comparison")]
    pub(super) fn ready_texture(&self, path: &std::path::Path) -> Option<gtk::gdk::Texture> {
        (self.requested.borrow().as_deref() == Some(path))
            .then(|| self.texture.borrow().clone())
            .flatten()
    }

    #[allow(dead_code, reason = "Standalone view probes omit clipboard")]
    pub(super) fn clipboard_texture(&self, path: &std::path::Path) -> Option<gtk::gdk::Texture> {
        if self.animation_controls.bar.is_visible()
            || path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| {
                    ["gif", "apng"]
                        .iter()
                        .any(|known| extension.eq_ignore_ascii_case(known))
                })
        {
            return None;
        }
        self.ready_texture(path)
    }

    #[allow(dead_code, reason = "Standalone view probes omit image-edit actions")]
    pub(super) fn can_edit_image(&self) -> bool {
        self.phase.get() == Phase::FullReady
            && self.picture.is_mapped()
            && !self
                .window
                .upgrade()
                .and_then(|window| window.lookup_action("file-operation-busy"))
                .and_then(|action| action.state())
                .and_then(|state| state.get::<bool>())
                .unwrap_or_default()
            && self.video_stream.borrow().is_none()
            && self.texture.borrow().is_some()
            && self.requested.borrow().as_ref().is_some_and(|path| {
                !animated_source(path)
                    && path
                        .extension()
                        .is_none_or(|extension| !extension.eq_ignore_ascii_case("dng"))
            })
    }

    #[allow(dead_code, reason = "Standalone view probes omit image-edit actions")]
    pub(super) fn edit_source(&self) -> Option<(gtk::gdk::Texture, pivra::image_edit::Edit)> {
        if !self.can_edit_image() {
            return None;
        }
        let tex = self.texture.borrow().clone()?;
        let edit = actual_paintable::displayed_edit(&self.picture, &tex);
        Some((tex, edit))
    }

    #[allow(dead_code, reason = "Standalone view probes omit image-edit actions")]
    pub(super) fn edit_image(&self, op: pivra::image_edit::Operation) {
        if let Some((texture, previous)) = self.edit_source() {
            let edit = previous.apply(op, (texture.width(), texture.height()));
            self.apply_edit(&texture, previous, edit, |center| op.map_center(center));
        }
    }

    #[allow(dead_code, reason = "Standalone view probes omit image-edit actions")]
    pub(super) fn crop_image(&self, bounds: pivra::image_edit::Crop) {
        if let Some((texture, previous)) = self.edit_source() {
            let edit = previous.cropped(bounds, (texture.width(), texture.height()));
            self.apply_edit(&texture, previous, edit, |_| (0.5, 0.5));
        }
    }

    #[allow(dead_code, reason = "Standalone view probes omit image-edit actions")]
    pub(super) fn resize_image(&self, size: pivra::image_edit::export::Size) {
        if let Some((texture, previous)) = self.edit_source() {
            let edit = previous.resized(size, (texture.width(), texture.height()));
            self.apply_edit(&texture, previous, edit, |center| center);
        }
    }

    #[allow(dead_code, reason = "Standalone view probes omit image-edit actions")]
    pub(super) fn undo_edit(&self) {
        if let Some((texture, _)) = self.edit_source() {
            let previous = self.edit_history.borrow_mut().undo();
            if let Some(edit) = previous {
                self.present_edit(&texture, edit, |_| (0.5, 0.5));
            }
        }
    }

    fn apply_edit(
        &self,
        texture: &gtk::gdk::Texture,
        previous: pivra::image_edit::Edit,
        edit: pivra::image_edit::Edit,
        map_center: impl FnOnce((f64, f64)) -> (f64, f64),
    ) {
        if edit != previous {
            self.edit_history.borrow_mut().record(previous, edit);
            self.present_edit(texture, edit, map_center);
        }
    }

    #[allow(dead_code, reason = "Standalone view probes omit crop overlay")]
    pub(super) fn crop_geometry(&self) -> Option<pivra::viewing::Geometry> {
        let source = self.texture.borrow();
        let texture = source.as_ref()?;
        let image = actual_paintable::displayed_size(self.picture(), texture);
        let mode = self
            .mode_action
            .state()
            .and_then(|id| id.str().and_then(ViewMode::from_id))
            .unwrap_or(ViewMode::Actual);
        self.transform.borrow_mut().geometry(
            image,
            (self.picture.width() as f64, self.picture.height() as f64),
            mode,
        )
    }

    #[allow(dead_code, reason = "Standalone view probes omit crop overlay")]
    pub(super) fn set_crop_active(&self, active: bool) {
        self.minimap.set_crop(active);
    }

    #[allow(dead_code, reason = "Standalone view probes omit image saving")]
    pub(super) fn edit_key(&self) -> Option<pivra::image_cache::FileKey> {
        self.decoded_key.borrow().clone()
    }

    #[allow(dead_code, reason = "Standalone view probes omit image saving")]
    pub(super) fn edit_revision(&self) -> u64 {
        self.edit_revision.get()
    }

    #[allow(dead_code, reason = "Standalone view probes omit image saving")]
    pub(super) fn mark_edit_saved(&self, revision: u64, edit: pivra::image_edit::Edit) -> bool {
        if self.edit_revision.get() != revision {
            return false;
        }
        self.edit_history.borrow_mut().establish(edit);
        self.sync_edit_state(edit);
        true
    }

    #[allow(
        dead_code,
        reason = "Standalone view probes omit window editing actions"
    )]
    pub(super) fn discard_edits(&self) {
        let baseline = self.edit_history.borrow().baseline();
        self.edit_history.borrow_mut().establish(baseline);
        if let Some((texture, edit)) = self.edit_source()
            && edit != baseline
        {
            self.present_edit(&texture, baseline, |_| (0.5, 0.5));
        } else {
            self.sync_edit_state(baseline);
        }
    }

    fn sync_edit_state(&self, edit: pivra::image_edit::Edit) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let (dirty, undo) = {
            let history = self.edit_history.borrow();
            (edit != history.baseline(), history.can_undo())
        };
        for (name, value) in [("image-edit-dirty", dirty), ("image-edit-can-undo", undo)] {
            if let Some(action) = window
                .lookup_action(name)
                .and_downcast::<gio::SimpleAction>()
                && action.state().and_then(|state| state.get::<bool>()) != Some(value)
            {
                action.set_state(&value.to_variant());
            }
        }
    }

    fn reset_edit_tracking(&self) {
        self.edit_revision
            .set(self.edit_revision.get().wrapping_add(1));
        self.edit_history.borrow_mut().establish(Default::default());
        self.sync_edit_state(Default::default());
    }

    fn present_edit(
        &self,
        texture: &gtk::gdk::Texture,
        edit: pivra::image_edit::Edit,
        map_center: impl FnOnce((f64, f64)) -> (f64, f64),
    ) {
        let state = self.mode_action.state();
        let id = state
            .as_ref()
            .and_then(|value| value.str())
            .unwrap_or("fit");
        let mode = ViewMode::from_id(id).unwrap_or(ViewMode::Actual);
        let (w, h) = edit.size((texture.width(), texture.height()));
        self.transform.borrow_mut().reframe(
            actual_paintable::displayed_size(self.picture(), texture),
            (f64::from(w), f64::from(h)),
            (
                f64::from(self.picture.width()),
                f64::from(self.picture.height()),
            ),
            map_center,
        );
        let paintable = actual_paintable::ActualPaintable::transformed(
            texture,
            self.transform.clone(),
            mode,
            self.filter.clone(),
        );
        paintable.set_edit(edit);
        self.edit_revision
            .set(self.edit_revision.get().wrapping_add(1));
        self.picture.set_overflow(gtk::Overflow::Hidden);
        self.picture.set_content_fit(gtk::ContentFit::Fill);
        self.picture.set_paintable(Some(&paintable));
        self.sync_edit_state(edit);
    }

    #[allow(dead_code)] // Some standalone view probes never display a non-image selection.
    pub(super) fn show_message(&self, message: &str) {
        self.prepare(message, true);
    }
    #[allow(dead_code)] // Standalone image probes do not handle video keyboard input.
    pub(super) fn video_key(&self, key: gtk::gdk::Key, ctrl: bool) -> bool {
        self.video_controls.handle_key(key, ctrl)
    }
    #[allow(dead_code)] // Standalone image probes do not open videos.
    pub(super) fn load_video(&self, path: &std::path::Path) {
        self.prepare("", true);
        self.information.select(Some(path.to_owned()));
        self.loading_spinner.set_visible(true);
        let expected = self.animation_generation.get();
        let this = self.clone();
        let path = path.to_owned();
        glib::MainContext::default().spawn_local(async move {
            let current = || this.animation_generation.get() == expected;
            let selected = gpu_video::choose(path.clone(), current).await;
            if !current() {
                return;
            }
            this.loading_spinner.set_visible(false);
            if let Some(selected) = selected {
                this.start_video(&path, selected);
            }
        });
    }
    fn start_video(&self, path: &std::path::Path, backend: gpu_video::Backend) {
        self.start_video_with_state(path, backend, None);
    }
    fn start_video_with_state(
        &self,
        path: &std::path::Path,
        backend: gpu_video::Backend,
        resume: Option<(bool, bool, f64, bool, i64)>,
    ) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if !window.is_realized() {
            // Signal barrier, not an idle/sleep race against window.present().
            if let Some(handler) = self.video_ready_handler.borrow_mut().take() {
                window.disconnect(handler);
            }
            let this = self.clone();
            let path = path.to_owned();
            let expected = self.animation_generation.get();
            let handler = window.connect_realize(move |window| {
                if let Some(handler) = this.video_ready_handler.borrow_mut().take() {
                    window.disconnect(handler);
                }
                if this.animation_generation.get() == expected {
                    this.start_video_with_state(&path, backend, resume);
                }
            });
            self.video_ready_handler.replace(Some(handler));
            return;
        }
        let Some(surface) = window.surface().filter(|s| !s.is_destroyed()) else {
            self.status
                .set_text("Video: native window surface unavailable");
            self.status.set_visible(true);
            return;
        };
        let media = match gpu_video::open_selected_on_surface(
            path,
            backend,
            &surface,
            window.renderer().as_ref(),
        ) {
            Ok(media) => media,
            Err(error) if backend == gpu_video::Backend::Gpu => {
                eprintln!(
                    "PIVRA_VIDEO_FALLBACK stage=initialization backend=stock reason={error}; BT.1886 correction unavailable"
                );
                self.start_video_with_state(path, gpu_video::Backend::Stock, resume);
                return;
            }
            Err(error) => {
                self.status.set_text(&format!("Video: {error}"));
                self.status.set_visible(true);
                return;
            }
        };
        let expected = self.animation_generation.get();
        let generation = self.animation_generation.clone();
        let status = self.status.downgrade();
        let picture = self.video.downgrade();
        let this = self.clone();
        let failed_path = path.to_owned();
        let recovery_queued = Cell::new(false);
        // GtkMediaStream::gerror pauses before notifying error. Preserve the
        // last user intent, ignoring the pause caused by that error itself.
        let playing = Rc::new(Cell::new(resume.is_none_or(|s| s.0)));
        let intent = playing.clone();
        media.connect_notify_local(Some("playing"), move |media, _| {
            if media.error().is_none() {
                intent.set(media.is_playing());
            }
        });
        let handler = media.connect_notify_local(Some("error"), move |media, _| {
            if generation.get() != expected {
                return;
            }
            if let Some(error) = media.error() {
                if gpu_video::is_owned(media) {
                    if recovery_queued.replace(true) {
                        return;
                    }
                    let this = this.clone();
                    let path = failed_path.clone();
                    let failed = media.downgrade();
                    let resume = (
                        playing.get(), media.is_muted(), media.volume(), media.is_loop(), media.timestamp(),
                    );
                    eprintln!("PIVRA_VIDEO_FALLBACK stage=pipeline backend=stock reason={error}; BT.1886 correction unavailable");
                    // Leave the error/bus callback before dismantling its stream.
                    glib::idle_add_local_once(move || {
                        if this.animation_generation.get() != expected ||
                            !this.video_stream.borrow().as_ref().is_some_and(|s| Some(s.clone()) == failed.upgrade()) {
                            return;
                        }
                        // F2 may have renamed this same playing stream since
                        // its error handler was installed. Keep fallback valid.
                        let path = this.video_path.borrow().clone().unwrap_or(path);
                        this.stop_video();
                        this.status.set_visible(false);
                        this.start_video_with_state(&path, gpu_video::Backend::Stock, Some(resume));
                    });
                    return;
                }
                eprintln!("Pivra stock video: {error}");
                if let Some(status) = status.upgrade() {
                    status.set_text(&format!("Video: {error}"));
                    status.set_visible(true);
                }
                if let Some(picture) = picture.upgrade() {
                    picture.set_visible(false);
                    picture.set_paintable(None::<&gtk::gdk::Paintable>);
                }
            }
        });
        self.video_error_handler.replace(Some(handler));
        media.set_loop(resume.is_some_and(|s| s.3));
        let resume_at = resume
            .map(|s| s.4)
            .unwrap_or_else(|| self.video_positions.borrow().get(path).unwrap_or(0));
        if resume_at > 0 {
            // MediaFile prepares asynchronously; a seek before preparation
            // may be ignored. Apply the stored timestamp once prepared.
            media.connect_notify_local(Some("prepared"), move |media, _| {
                if media.is_prepared() && media.is_seekable() {
                    let duration = media.duration();
                    if duration > 0 && resume_at < duration {
                        media.seek(resume_at);
                    }
                }
            });
        }
        if resume_at > 0 && media.is_prepared() && media.is_seekable() {
            let duration = media.duration();
            if duration > 0 && resume_at < duration {
                media.seek(resume_at);
            }
        }
        self.video_path.replace(Some(path.to_owned()));
        if resume.is_none() {
            self.video_transform.borrow_mut().reset();
        }
        let mode = self
            .mode_action
            .state()
            .and_then(|state| state.str().and_then(ViewMode::from_id))
            .unwrap_or(ViewMode::Fit);
        self.video
            .set_paintable(Some(&actual_paintable::ActualPaintable::video(
                &media,
                self.video_transform.clone(),
                mode,
            )));
        self.video_stream.replace(Some(media.clone()));
        self.video_surface.replace(Some(surface));
        self.mode_action.set_enabled(true);
        self.video.set_visible(true);
        presentation::remember_video(&window, &media, path);
        self.video_controls
            .attach(Some(media.clone().upcast::<gtk::MediaStream>()));
        self.information.bind_video(&media);
        self.video_inhibit.bind(&media);
        // Bind slideshow EOS observations before play, not on a later timer.
        // Outside slideshow the optional observer does not modify the stream.
        if let Some(observer) = self.video_observer.borrow().as_ref() {
            observer(Some(&media));
        }
        if let Some((playing, muted, volume, _, _)) = resume {
            media.set_loop(resume.is_some_and(|s| s.3));
            media.set_muted(muted);
            media.set_volume(volume);
            if playing && !self.slideshow_paused.get() {
                media.play();
            }
        } else if !self.slideshow_paused.get() {
            media.play();
        }
    }
    fn stop_video(&self) {
        self.video_inhibit.unbind();
        self.information.unbind_video();
        gpu_video::trace_binding(c"video-retire-begin");
        // Disconnect slideshow notifications while we still own the emitter,
        // including asynchronous GPU -> stock fallback (not just navigation).
        if let Some(observer) = self.video_observer.borrow().as_ref() {
            observer(None);
        }
        if let Some(handler) = self.video_ready_handler.borrow_mut().take() {
            if let Some(window) = self.window.upgrade() {
                window.disconnect(handler);
            }
        }
        self.video_controls.attach(None);
        let path = self.video_path.borrow_mut().take();
        // Detach the render surface before stopping the native decoder.
        // Clearing a MediaFile while GtkPicture still paints it can race
        // GStreamer/GTK frame delivery during rapid video navigation.
        self.video.set_visible(false);
        self.video.set_paintable(None::<&gtk::gdk::Paintable>);
        let stream = self.video_stream.borrow_mut().take();
        let surface = self.video_surface.borrow_mut().take();
        if let Some(stream) = stream {
            if let Some(handler) = self.video_error_handler.borrow_mut().take() {
                stream.disconnect(handler);
            }
            stream.pause();
            if let Some(path) = path {
                let timestamp = stream.timestamp();
                if stream.is_prepared() && timestamp > 0 && timestamp < stream.duration() {
                    self.video_positions.borrow_mut().remember(path, timestamp);
                }
            }
            // The owned prototype must stop even if a UI signal retains its
            // stream. Preserve the stock backend's asynchronous drop policy.
            if gpu_video::is_owned(&stream) {
                stream.clear();
            }
            if let Some(surface) = surface {
                stream.unrealize(&surface);
            }
            // Stock MediaFile owns its pipeline and is released when references
            // are dropped; don't synchronously clear the native backend here.
        }
        gpu_video::trace_binding(c"video-retire-end");
    }
    fn set_editor_context(window: &adw::ApplicationWindow, available: bool, ready: bool) {
        for (name, value) in [
            ("image-edit-ready", ready),
            ("image-edit-supported", available),
        ] {
            if let Some(action) = window
                .lookup_action(name)
                .and_downcast::<gio::SimpleAction>()
            {
                if action.state().and_then(|state| state.get::<bool>()) != Some(value) {
                    action.set_state(&value.to_variant());
                }
            }
        }
    }

    fn prepare(&self, message: &str, cancel: bool) {
        self.minimap.hide();
        self.information.select(None);
        self.transition.clear();
        self.stop_video();
        self.animation_generation
            .set(self.animation_generation.get().wrapping_add(1));
        self.animation_controls.reset();
        if cancel {
            self.slot.cancel();
            self.phase.set(Phase::Cancelled);
        }
        {
            let mut state = self.prefetch.borrow_mut();
            state.current_path = None;
            state.cache.lock().unwrap().pin(None);
            state.queue = state.neighbors.clone().into();
        }
        self.requested.borrow_mut().take();
        self.decoded_key.borrow_mut().take();
        self.reset_edit_tracking();
        if let Some(window) = self.window.upgrade() {
            Self::set_editor_context(&window, false, false);
        }
        self.transform.borrow_mut().reset();
        self.mode_action.set_enabled(false);
        self.texture.borrow_mut().take();
        self.mode_action.set_state(&"fit".to_variant());
        self.picture.set_paintable(None::<&gtk::gdk::Paintable>);
        self.loading_spinner.set_visible(false);
        self.picture.set_content_fit(gtk::ContentFit::ScaleDown);
        self.status.set_text(message);
        self.status.set_visible(!message.is_empty());
    }

    #[allow(dead_code)] // Standalone view probes do not own a catalog.
    pub(super) fn set_neighbors(&self, paths: Vec<PathBuf>) {
        let paths: Vec<_> = paths
            .into_iter()
            .filter(|p| pivra::discovery::supported_photo(p))
            .take(2)
            .collect();
        {
            let mut state = self.prefetch.borrow_mut();
            if state.neighbors != paths {
                if let Some(bg) = state
                    .background
                    .as_ref()
                    .filter(|b| b.consumer.borrow().is_none())
                {
                    bg.token.cancel();
                }
                state.neighbors = paths.clone();
            }
            state.queue = paths.into();
        }
        preload::maybe_start(&self.prefetch, &self.slot, self.texture.borrow().is_some());
    }
    #[allow(dead_code)]
    pub(super) fn invalidate_cache_paths(&self, paths: &[PathBuf]) {
        self.prefetch.borrow_mut().invalidate_paths(paths);
    }
    #[allow(dead_code)]
    pub(super) fn preload_stats(&self) -> preload::PreloadStats {
        self.prefetch.borrow().stats()
    }
    #[allow(dead_code)]
    pub(super) fn memory_pressure(&self) {
        self.prefetch.borrow_mut().pressure();
    }
    #[allow(dead_code)]
    pub(super) fn disable_preload(&self) {
        let mut state = self.prefetch.borrow_mut();
        state.enabled = false;
        state.queue.clear();
        if let Some(bg) = state
            .background
            .as_ref()
            .filter(|b| b.consumer.borrow().is_none())
        {
            bg.token.cancel();
        }
    }

    #[allow(dead_code)]
    pub(super) fn configure_cache(&self, budget: usize, entry: usize) {
        let mut state = self.prefetch.borrow_mut();
        state.invalidate();
        *state.cache.lock().unwrap() = pivra::image_cache::Cache::new(budget, entry);
    }
    #[allow(dead_code)]
    pub(super) fn cached_texture(&self, path: &std::path::Path) -> Option<gtk::gdk::Texture> {
        self.prefetch.borrow().cache.lock().unwrap().peek(path)
    }

    /// Retarget only an unfinished supported-image request after a paired folder rename.
    #[allow(dead_code)] // Standalone view probes omit the folder-monitor integration.
    pub(super) fn retarget_pending(&self, old: &std::path::Path, new: &std::path::Path) {
        let supported = pivra::discovery::supported_photo(new);
        if !supported
            || self.requested.borrow().as_deref() != Some(old)
            || !self.slot.current_in_flight()
        {
            return;
        }
        let mode = self.mode_action.state();
        self.load(new.to_owned());
        if let Some(mode) = mode {
            self.mode_action.activate(Some(&mode));
        }
    }
    #[allow(dead_code, reason = "Standalone view probes omit rename actions")]
    pub(super) fn media_renamed(&self, old: &std::path::Path, new: &std::path::Path) {
        self.information.renamed(old, new);
        self.retarget_pending(old, new);
        if self.video_path.borrow().as_deref() == Some(old) {
            self.video_path.replace(Some(new.to_owned()));
        }
        if self.requested.borrow().as_deref() == Some(old) {
            self.requested.replace(Some(new.to_owned()));
        }
        let mut state = self.prefetch.borrow_mut();
        if state.current_path.as_deref() == Some(old) {
            state.current_path = Some(new.to_owned());
        }
    }

    #[allow(dead_code)] // Probe diagnostics, not a user-visible debug indicator.
    pub(super) fn phase(&self) -> Phase {
        self.phase.get()
    }

    // Per-window slideshow policy; native GPU renderer is unchanged.
    #[allow(dead_code, reason = "Standalone image probes omit slideshow settings")]
    pub(super) fn set_slideshow_effect(&self, effect: pivra::slideshow::Effect) {
        self.transition.set_effect(effect);
    }
    #[allow(
        dead_code,
        reason = "Standalone view probes omit slideshow preferences"
    )]
    pub(super) fn set_slideshow_duration(&self, milliseconds: u32) {
        self.transition.set_duration(milliseconds);
    }
    #[allow(
        dead_code,
        reason = "Standalone image probes omit window slideshow controls"
    )]
    pub(super) fn on_video_stream(&self, observer: impl Fn(Option<&gtk::MediaFile>) + 'static) {
        self.video_observer.replace(Some(Box::new(observer)));
    }
    #[allow(
        dead_code,
        reason = "Standalone image probes omit window slideshow controls"
    )]
    pub(super) fn set_slideshow(&self, active: bool) {
        self.minimap.set_slideshow(active);
        self.transition.enable(active);
        if !active {
            self.slideshow_paused.set(false);
        }
        self.video_controls.set_slideshow(active);
    }
    #[allow(dead_code, reason = "Standalone image probes omit slideshow controls")]
    pub(super) fn set_slideshow_paused(&self, paused: bool) {
        self.slideshow_paused.set(paused);
        if let Some(media) = self.current_video() {
            if paused {
                media.pause();
            } else if !media.is_ended() {
                media.play();
            }
        }
    }
    #[allow(
        dead_code,
        reason = "Standalone image probes omit slideshow video errors"
    )]
    pub(super) fn slideshow_video_failed(&self) -> bool {
        self.video_stream
            .borrow()
            .as_ref()
            .is_some_and(|s| s.error().is_some() && !gpu_video::is_owned(s))
            || (self.status.is_visible() && self.status.text().starts_with("Video:"))
    }

    pub(super) fn load(&self, path: PathBuf) {
        if self.requested.borrow().as_ref() == Some(&path) && self.slot.current_in_flight() {
            return;
        }
        self.load_request(path, true, || {}, |_| {});
    }

    pub(super) fn load_with_completion(
        &self,
        path: PathBuf,
        on_completion: impl FnOnce() + 'static,
    ) {
        self.load_observed(path, on_completion, |_| {});
    }

    pub(super) fn load_observed(
        &self,
        path: PathBuf,
        on_completion: impl FnOnce() + 'static,
        on_result: impl FnOnce(bool) + 'static,
    ) {
        self.load_request(path, false, on_completion, on_result);
    }
    fn load_request(
        &self,
        path: PathBuf,
        allow_cache: bool,
        on_completion: impl FnOnce() + 'static,
        on_result: impl FnOnce(bool) + 'static,
    ) {
        pivra::performance::media_event("image_requested", "foreground", &path);
        let _dispatch = pivra::performance::Span::new("image_request_ui");
        self.information.select(Some(path.clone()));
        self.minimap.hide();
        self.transition.capture(
            &self.picture,
            self.phase.get() == Phase::FullReady && self.video_stream.borrow().is_none(),
        );
        let transition = self.transition.clone();
        let information = Rc::downgrade(&self.information);
        let mut measurement = pivra::performance::Span::new("image_request_to_ready_callback");
        measurement.status("abandoned");
        let on_result = move |success| {
            measurement.status(if success { "ready" } else { "error" });
            drop(measurement);
            on_result(success);
        };
        self.stop_video();
        self.animation_controls.reset();
        let animation_controls = self.animation_controls.clone();
        let generation = self.animation_generation.clone();
        let expected = generation.get().wrapping_add(1);
        generation.set(expected);
        let frame_trace = self.frame_trace.clone();
        let ready_path = path.clone();
        let animation_path = path.clone();
        let animation_picture = self.picture.downgrade();
        let animation_texture = self.texture.clone();
        let animation_mode = self.mode_action.clone();
        let animation_transform = self.transform.clone();
        let animation_filter = self.filter.clone();
        if !allow_cache {
            self.prefetch.borrow_mut().invalidate();
        }
        let promoted = if allow_cache {
            self.prefetch
                .borrow()
                .background
                .as_ref()
                .filter(|b| {
                    b.path == path && !b.token.is_cancelled() && b.consumer.borrow().is_none()
                })
                .map(|b| (b.token.clone(), b.consumer.clone()))
        } else {
            None
        };
        let cancellable = if let Some((background, _)) = &promoted {
            self.slot.begin_promoting(background)
        } else {
            self.slot.begin()
        };
        // A request is not a presentation. Keep the last ready paintable,
        // transform and cache pin until a replacement texture is fully ready.
        // No loading text, blank placeholder or early geometry reset.
        self.status.set_text("");
        self.status.set_visible(false);
        // Retain the last ready frame under a non-interactive loading indicator.
        // Do not show a spinner on a blank first-load viewport.
        self.loading_spinner
            .set_visible(self.texture.borrow().is_some());
        self.phase.set(Phase::FullLoading);
        if let Some(window) = self.window.upgrade() {
            let still_candidate = path.extension().is_some_and(|ext| {
                !["gif", "apng", "dng"]
                    .iter()
                    .any(|known| ext.eq_ignore_ascii_case(known))
            });
            Self::set_editor_context(&window, still_candidate, false);
        }
        {
            let mut state = self.prefetch.borrow_mut();
            state.current_path = Some(path.clone());
            state.queue = state.neighbors.clone().into();
        }

        self.requested.replace(Some(path.clone()));
        self.decoded_key.borrow_mut().take();
        self.reset_edit_tracking();
        let decoded_key = self.decoded_key.clone();
        self.mode_action.set_enabled(true);
        let window = self.window.clone();
        let picture = self.picture.downgrade();
        let status = self.status.downgrade();
        let loading_spinner = self.loading_spinner.downgrade();
        let slot = self.slot.clone();
        let mode_action = self.mode_action.clone();
        let texture = self.texture.clone();
        let filter = self.filter.clone();
        let transform = self.transform.clone();
        let prefetch = self.prefetch.clone();
        let epoch = prefetch.borrow().epoch.clone();
        let phase = self.phase.clone();
        let target_name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        type Completion = preload::Completion;
        let completion: Rc<RefCell<Option<Completion>>> = Rc::new(RefCell::new(Some(Box::new({
            let slot = slot.clone();
            let cancellable = cancellable.clone();
            move |result, started| {
                if started {
                    on_completion();
                }
                // A completed old request may already be queued on the GTK context.
                // Cancellation and identity both gate every mutation/diagnostic.
                if !slot.accepts(&cancellable) {
                    slot.suppress();
                    return;
                }
                let (Some(window), Some(picture), Some(status), Some(loading_spinner)) = (
                    window.upgrade(),
                    picture.upgrade(),
                    status.upgrade(),
                    loading_spinner.upgrade(),
                ) else {
                    return;
                };
                if !window.is_visible() {
                    return;
                }
                let result = match result {
                    Ok(preload::Output::Cached(_, _))
                        if !Rc::ptr_eq(&epoch, &prefetch.borrow().epoch) =>
                    {
                        Err("Image changed during cache lookup; refresh to reload.".into())
                    }
                    other => other,
                };
                let success = result.is_ok();
                loading_spinner.set_visible(false);
                phase.set(phase.get().full(success, false));
                match result {
                    Ok(output) => {
                        let (decoded, key) = match output {
                            preload::Output::Decoded(frame, key) => (frame.texture(), key),
                            preload::Output::Cached(texture, key) => (texture, Some(key)),
                            preload::Output::Raw(texture, key) => (texture, key),
                        };
                        decoded_key.replace(key.clone());
                        let cost = texture_cost(decoded.width() as u32, decoded.height() as u32);
                        if let Some(information) = information.upgrade() {
                            information.image_ready(decoded.width(), decoded.height());
                        }
                        {
                            let mut state = prefetch.borrow_mut();
                            state.active_large =
                                cost.is_none_or(|c| c > state.cache.lock().unwrap().entry_limit());
                            let mut cache = state.cache.lock().unwrap();
                            if Rc::ptr_eq(&epoch, &state.epoch) {
                                cache.pin(key.clone());
                                if let (Some(key), Some(cost)) = (key, cost) {
                                    cache.insert(key, decoded.clone(), cost, &[]);
                                }
                            }
                        }

                        let mode = mode_action
                            .state()
                            .and_then(|v| v.str().and_then(ViewMode::from_id))
                            .unwrap_or_default();
                        // One main-context handoff, without yielding a GTK frame:
                        // old pixels stay in Picture until the new paintable is set.
                        transform.borrow_mut().reset();
                        texture.replace(Some(decoded.clone()));
                        if let Some(old) = picture
                            .paintable()
                            .and_downcast::<actual_paintable::ActualPaintable>()
                        {
                            old.set_edit(Default::default());
                        }
                        mode_action.set_state(&mode.id().to_variant());
                        present_filtered(
                            &picture,
                            Some(&decoded),
                            mode.id(),
                            transform.clone(),
                            filter.clone(),
                        );
                        pivra::performance::media_event(
                            "image_paintable_ready",
                            "ready",
                            &ready_path,
                        );
                        if let Some(trace) = &frame_trace {
                            trace.ready(&ready_path);
                        }
                        status.set_visible(false);
                        let still = !animated_source(&ready_path)
                            && ready_path
                                .extension()
                                .is_none_or(|ext| !ext.eq_ignore_ascii_case("dng"));
                        Self::set_editor_context(&window, still, still);
                        presentation::remember(&window, &ready_path);
                        animation::start(
                            animation_path,
                            generation,
                            expected,
                            animation_controls,
                            animation_picture,
                            animation_texture,
                            animation_mode,
                            animation_transform,
                            animation_filter,
                        );
                    }
                    Err(error) => {
                        eprintln!("Pivra: image load failed for {target_name}: {error}");
                        let summary = error.lines().next().unwrap_or("Secure loading failed.");
                        let retained = if texture.borrow().is_some() {
                            "\nPrevious photo is still displayed."
                        } else {
                            ""
                        };
                        status.set_text(&format!(
                            "Unable to display image.\nFile: {target_name}\n{summary}{retained}"
                        ));
                        status.set_visible(true);
                    }
                }
                preload::maybe_start(&prefetch, &slot, texture.borrow().is_some());
                // User observers can reenter/close/start a request. Never mutate GTK after them.
                transition.present(success);
                on_result(success);
            }
        }))));
        if let Some((_, consumer)) = promoted {
            self.prefetch.borrow_mut().promoted();
            let callback = completion.borrow_mut().take();
            *consumer.borrow_mut() = callback;
            return;
        }
        let deliver = completion.clone();
        let expired = completion;
        let running = slot.clone();
        let token = cancellable.clone();
        let prefetch = self.prefetch.clone();
        let requested = std::time::Instant::now();
        let cache = prefetch.borrow().cache.clone();
        slot.dispatch(
            &cancellable,
            move || {
                prefetch.borrow_mut().admission(requested);
                let loading = token.clone();
                let waiting = pivra::performance::Span::new("image_worker_queue_wait");
                let job = gio::spawn_blocking(move || {
                    drop(waiting);
                    preload::fetch(&path, &loading, &cache, allow_cache, None)
                });
                glib::MainContext::default().spawn_local(async move {
                    let (result, decoded) = job
                        .await
                        .unwrap_or_else(|_| (Err("Image worker failed".into()), true));
                    if decoded {
                        prefetch.borrow_mut().foreground_decode();
                    }
                    running.finish(&token);
                    let callback = deliver.borrow_mut().take();
                    if let Some(callback) = callback {
                        callback(result, true);
                    }
                });
            },
            move || {
                let callback = expired.borrow_mut().take();
                if let Some(callback) = callback {
                    callback(
                        Err("Image loading is busy. Please try again shortly.".into()),
                        false,
                    );
                }
            },
        );
    }
}

pub(super) fn present(picture: &gtk::Picture, texture: Option<&gtk::gdk::Texture>, mode: ViewMode) {
    picture.set_overflow(gtk::Overflow::Hidden);
    match mode {
        ViewMode::Fit | ViewMode::Fill => {
            picture.set_content_fit(if mode == ViewMode::Fit {
                gtk::ContentFit::Contain
            } else {
                gtk::ContentFit::Cover
            });
            picture.set_paintable(texture);
        }
        ViewMode::Actual => {
            picture.set_content_fit(gtk::ContentFit::Fill);
            picture.set_paintable(texture.map(actual_paintable::ActualPaintable::new).as_ref());
        }
    }
}
// Compatibility entry points used by standalone PIV-09 regression examples.
#[allow(dead_code)]
pub(super) fn build(window: &adw::ApplicationWindow, path: PathBuf) -> gtk::Overlay {
    let view = ImageView::new(window);
    view.load(path);
    view.widget().clone()
}

#[allow(dead_code)]
pub(super) fn build_with_completion(
    window: &adw::ApplicationWindow,
    path: PathBuf,
    on_completion: impl FnOnce() + 'static,
) -> gtk::Overlay {
    let view = ImageView::new(window);
    view.load_with_completion(path, on_completion);
    view.widget().clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_completed_requests_are_rejected_after_replacement_or_video() {
        let slot = LoadSlot::default();
        let completed_but_callback_queued = slot.begin();
        assert!(slot.accepts(&completed_but_callback_queued));
        let current = slot.begin();
        assert!(completed_but_callback_queued.is_cancelled());
        assert!(!slot.accepts(&completed_but_callback_queued));
        assert!(slot.accepts(&current));
        slot.cancel(); // video/unsupported/close: no active image request
        assert!(current.is_cancelled());
        assert!(!slot.accepts(&current));
    }

    #[test]
    fn rapidly_replaced_loads_and_windows_have_independent_cancellation() {
        let first = LoadSlot::default();
        let second = LoadSlot::default();
        let other = second.begin();
        let mut previous = first.begin();
        for _ in 0..1000 {
            let next = first.begin();
            assert!(previous.is_cancelled());
            assert!(!first.accepts(&previous));
            assert!(first.accepts(&next));
            assert!(second.accepts(&other));
            previous = next;
        }
        first.cancel();
        assert!(second.accepts(&other));
        second.cancel();
        assert!(!second.accepts(&other));
    }
}
