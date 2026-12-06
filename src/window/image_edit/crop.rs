//! Interactive crop overlay. The rectangle is always stored in image pixels.

use super::ImageView;
use adw::prelude::*;
use gtk::{gio, glib};
use pivra::{image_edit::Crop, viewing::Geometry};
use std::{cell::Cell, rc::Rc};

pub(super) const OPEN: &str = "crop-image";
pub(super) const CANCEL: &str = "cancel-image-crop";

#[derive(Clone, Copy)]
struct Selection {
    image: (i32, i32),
    original_ratio: f64,
    rect: Crop,
    ratio: Option<f64>,
}

struct Editor {
    view: ImageView,
    layer: gtk::DrawingArea,
    toolbar: gtk::Box,
    dimensions: gtk::Label,
    aspect: gtk::DropDown,
    selection: Cell<Option<Selection>>,
    drag: Cell<Option<(Crop, (i8, i8))>>,
    cancel: glib::WeakRef<gio::SimpleAction>,
}

impl Editor {
    fn stop(&self) {
        if self.selection.take().is_none() {
            return;
        }
        self.drag.set(None);
        self.layer.set_visible(false);
        self.toolbar.set_visible(false);
        self.view.set_crop_active(false);
        if let Some(action) = self.cancel.upgrade() {
            action.set_enabled(false);
        }
    }

    fn update(&self, selection: Selection) {
        self.selection.set(Some(selection));
        self.dimensions.set_text(&format!(
            "{} × {} px",
            selection.rect.width, selection.rect.height
        ));
        self.layer.queue_draw();
    }

    fn draw(&self, cr: &gtk::cairo::Context, width: i32, height: i32) {
        let Some(selection) = self.selection.get() else {
            return;
        };
        let Some(g) = self.view.crop_geometry() else {
            return;
        };
        let (x, y, w, h) = on_screen(g, selection);
        cr.set_fill_rule(gtk::cairo::FillRule::EvenOdd);
        cr.rectangle(0., 0., f64::from(width), f64::from(height));
        cr.rectangle(x, y, w, h);
        cr.set_source_rgba(0., 0., 0., 0.4);
        let _ = cr.fill();
        cr.rectangle(x, y, w, h);
        cr.set_source_rgb(1., 1., 1.);
        cr.set_line_width(1.);
        let _ = cr.stroke();
        for (cx, cy) in points(x, y, w, h) {
            cr.rectangle(cx - 3., cy - 3., 6., 6.);
        }
        let _ = cr.fill();
    }
}

fn on_screen(g: Geometry, s: Selection) -> (f64, f64, f64, f64) {
    let (sx, sy) = (
        g.width / f64::from(s.image.0),
        g.height / f64::from(s.image.1),
    );
    (
        g.x + f64::from(s.rect.x) * sx,
        g.y + f64::from(s.rect.y) * sy,
        f64::from(s.rect.width) * sx,
        f64::from(s.rect.height) * sy,
    )
}

fn points(x: f64, y: f64, width: f64, height: f64) -> [(f64, f64); 8] {
    let (r, b, cx, cy) = (x + width, y + height, x + width / 2., y + height / 2.);
    [
        (x, y),
        (cx, y),
        (r, y),
        (x, cy),
        (r, cy),
        (x, b),
        (cx, b),
        (r, b),
    ]
}

pub(super) fn active(window: &adw::ApplicationWindow) -> bool {
    window.lookup_action(CANCEL).is_some_and(|a| a.is_enabled())
}

pub(super) fn close(window: &adw::ApplicationWindow) {
    if let Some(action) = window.lookup_action(CANCEL) {
        action.activate(None);
    }
}

pub(super) fn install(
    window: &adw::ApplicationWindow,
    view: &ImageView,
    undo: &Rc<super::super::undo::Undo>,
) {
    let layer = gtk::DrawingArea::builder()
        .hexpand(true)
        .vexpand(true)
        .visible(false)
        .build();
    layer.set_widget_name("image-crop-overlay");
    layer.set_cursor_from_name(Some("crosshair"));
    let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    toolbar.set_halign(gtk::Align::Center);
    toolbar.set_valign(gtk::Align::End);
    toolbar.set_margin_bottom(12);
    toolbar.add_css_class("osd");
    toolbar.add_css_class("toolbar");
    toolbar.set_visible(false);
    let dimensions = gtk::Label::new(None);
    dimensions.set_widget_name("crop-dimensions");
    let aspect = gtk::DropDown::from_strings(&["Free", "Original", "1:1", "4:3", "3:2", "16:9"]);
    aspect.set_tooltip_text(Some("Crop aspect ratio"));
    aspect.set_widget_name("crop-aspect");
    toolbar.append(&dimensions);
    toolbar.append(&aspect);
    let [reset, cancel, apply] = ["Reset", "Cancel", "Apply"].map(gtk::Button::with_label);
    apply.add_css_class("suggested-action");
    apply.set_widget_name("crop-apply");
    [&reset, &cancel, &apply]
        .into_iter()
        .for_each(|button| toolbar.append(button));
    for widget in [layer.upcast_ref::<gtk::Widget>(), toolbar.upcast_ref()] {
        view.widget().add_overlay(widget);
        view.widget().set_measure_overlay(widget, false);
    }

    let open = gio::SimpleAction::new(OPEN, None);
    let end = gio::SimpleAction::new(CANCEL, None);
    end.set_enabled(false);
    let state = Rc::new(Editor {
        view: view.clone(),
        layer,
        toolbar,
        dimensions,
        aspect,
        selection: Cell::new(None),
        drag: Cell::new(None),
        cancel: end.downgrade(),
    });
    let weak = Rc::downgrade(&state);
    state.layer.set_draw_func(move |_, cr, w, h| {
        if let Some(state) = weak.upgrade() {
            state.draw(cr, w, h);
        }
    });
    let open_state = state.clone();
    let owner = window.downgrade();
    let notify = undo.clone();
    open.connect_activate(move |_, _| {
        if open_state.selection.get().is_some()
            || owner
                .upgrade()
                .is_none_or(|window| super::super::slideshow::active(&window))
        {
            return;
        }
        let Some((texture, edit)) = super::editable_source(&open_state.view, &notify) else {
            return;
        };
        let source = (texture.width(), texture.height());
        let image = edit.size(source);
        let (w, h) = edit.oriented_size(source);
        open_state.aspect.set_selected(0);
        open_state.update(Selection {
            image,
            original_ratio: f64::from(w) / f64::from(h),
            rect: Crop::full(image),
            ratio: None,
        });
        open_state.view.set_crop_active(true);
        open_state.layer.set_visible(true);
        open_state.toolbar.set_visible(true);
        if let Some(action) = open_state.cancel.upgrade() {
            action.set_enabled(true);
        }
    });
    let stopped = Rc::downgrade(&state);
    end.connect_activate(move |_, _| {
        if let Some(state) = stopped.upgrade() {
            state.stop();
        }
    });
    cancel.set_action_name(Some("win.cancel-image-crop"));
    let weak = Rc::downgrade(&state);
    reset.connect_clicked(move |_| {
        if let Some(state) = weak.upgrade()
            && let Some(mut selection) = state.selection.get()
        {
            selection.rect = Crop::full(selection.image);
            if let Some(ratio) = selection.ratio {
                selection.rect = selection.rect.fit_ratio(ratio);
            }
            state.update(selection);
        }
    });
    let weak = Rc::downgrade(&state);
    apply.connect_clicked(move |_| {
        if let Some(state) = weak.upgrade()
            && let Some(selection) = state.selection.get()
        {
            state.stop();
            state.view.crop_image(selection.rect);
        }
    });
    let weak = Rc::downgrade(&state);
    state.aspect.connect_selected_notify(move |choice| {
        if let Some(state) = weak.upgrade()
            && let Some(mut selection) = state.selection.get()
        {
            selection.ratio = match choice.selected() {
                1 => Some(selection.original_ratio),
                2 => Some(1.),
                3 => Some(4. / 3.),
                4 => Some(3. / 2.),
                5 => Some(16. / 9.),
                _ => None,
            };
            if let Some(ratio) = selection.ratio {
                selection.rect = selection.rect.fit_ratio(ratio);
            }
            state.update(selection);
        }
    });
    install_drag(&state);
    let weak = Rc::downgrade(&state);
    view.widget().connect_unmap(move |_| {
        if let Some(state) = weak.upgrade() {
            state.stop();
        }
    });
    let weak = Rc::downgrade(&state);
    if let Some(action) = window.lookup_action("context-media") {
        action.connect_notify_local(Some("state"), move |_, _| {
            if let Some(state) = weak.upgrade() {
                state.stop();
            }
        });
    }
    let weak = Rc::downgrade(&state);
    if let Some(action) = window.lookup_action("image-mode") {
        action.connect_notify_local(Some("state"), move |_, _| {
            if let Some(state) = weak.upgrade()
                && state.selection.get().is_some()
            {
                state.layer.queue_draw();
            }
        });
    }
    window.add_action(&open);
    window.add_action(&end);
}

fn install_drag(state: &Rc<Editor>) {
    let drag = gtk::GestureDrag::new();
    drag.set_button(1);
    let weak = Rc::downgrade(state);
    drag.connect_drag_begin(move |gesture, px, py| {
        let Some(state) = weak.upgrade() else { return };
        let Some(selection) = state.selection.get() else {
            return;
        };
        let Some(g) = state.view.crop_geometry() else {
            return;
        };
        let (x, y, w, h) = on_screen(g, selection);
        let edge = |p: f64, lo: f64, len: f64| {
            let margin = 12_f64.min(len / 3.);
            if (p - lo).abs() <= margin {
                -1
            } else if (p - lo - len).abs() <= margin {
                1
            } else {
                0
            }
        };
        if px >= x - 12. && px <= x + w + 12. && py >= y - 12. && py <= y + h + 12. {
            state
                .drag
                .set(Some((selection.rect, (edge(px, x, w), edge(py, y, h)))));
            gesture.set_state(gtk::EventSequenceState::Claimed);
        }
    });
    let weak = Rc::downgrade(state);
    drag.connect_drag_update(move |_, dx, dy| {
        let Some(state) = weak.upgrade() else { return };
        let Some(mut selection) = state.selection.get() else {
            return;
        };
        let Some((original, edge)) = state.drag.get() else {
            return;
        };
        let Some(g) = state.view.crop_geometry() else {
            return;
        };
        let delta = (
            dx * f64::from(selection.image.0) / g.width,
            dy * f64::from(selection.image.1) / g.height,
        );
        selection.rect = original.drag(selection.image, edge, delta, selection.ratio);
        state.update(selection);
    });
    let weak = Rc::downgrade(state);
    drag.connect_end(move |_, _| {
        if let Some(state) = weak.upgrade() {
            state.drag.set(None);
        }
    });
    state.layer.add_controller(drag);
}
