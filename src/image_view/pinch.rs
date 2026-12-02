//! The native gesture produces cumulative scale. Feed incremental deltas to Transform.

use gtk::prelude::*;
use std::cell::Cell;

pub(crate) struct Step {
    pub center: (f64, f64),
    pub travel: (f64, f64),
    pub zoom_delta: f64,
}

fn scroll_delta(previous: f64, scale: f64) -> Option<f64> {
    if previous <= 0. || scale <= 0. || !previous.is_finite() || !scale.is_finite() {
        return None;
    }
    // Transform::zoom uses a 1.2× exponential step in wheel units.
    Some(-(scale.ln() - previous.ln()) / 1.2_f64.ln())
}

pub(crate) fn install(widget: &impl IsA<gtk::Widget>, perform: impl Fn(Step) -> bool + 'static) {
    let gesture = gtk::GestureZoom::new();
    gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
    let previous = std::rc::Rc::new(Cell::new((1., None)));
    let initial = previous.clone();
    gesture.connect_begin(move |gesture, _| initial.set((1., gesture.bounding_box_center())));
    gesture.connect_scale_changed(move |gesture, scale| {
        let Some(center) = gesture
            .bounding_box_center()
            .filter(|(x, y)| x.is_finite() && y.is_finite())
        else {
            return;
        };
        let (prior_scale, prior_center) = previous.replace((scale, Some(center)));
        let Some(zoom_delta) = scroll_delta(prior_scale, scale) else {
            return;
        };
        let start = prior_center.unwrap_or(center);
        let step = Step {
            center,
            travel: (center.0 - start.0, center.1 - start.1),
            zoom_delta,
        };
        if perform(step) {
            gesture.set_state(gtk::EventSequenceState::Claimed);
        }
    });
    widget.add_controller(gesture);
}

#[cfg(test)]
mod tests {
    use super::*;
    use pivra::viewing::{Transform, ViewMode};

    #[test]
    fn native_incremental_scale_preserves_point_and_limits() {
        let image = (400., 300.);
        let viewport = (160., 120.);
        let point = (110., 75.);
        let mut zoom = Transform::default();
        let prior = zoom.geometry(image, viewport, ViewMode::Actual).unwrap();
        assert!(zoom.zoom(
            image,
            viewport,
            ViewMode::Actual,
            point,
            scroll_delta(1., 2.).unwrap()
        ));
        let next = zoom.geometry(image, viewport, ViewMode::Actual).unwrap();
        assert!((next.width / prior.width - 2.).abs() < 1e-9);
        assert!(((point.0 - prior.x) / prior.width - (point.0 - next.x) / next.width).abs() < 1e-9);
        assert!(scroll_delta(2., 1.5).unwrap() > 0.);
        assert!(scroll_delta(2., f64::NAN).is_none());
        zoom.zoom(
            image,
            viewport,
            ViewMode::Actual,
            point,
            scroll_delta(2., 1e30).unwrap(),
        );
        assert!(
            zoom.geometry(image, viewport, ViewMode::Actual)
                .unwrap()
                .width
                <= 400. * Transform::MAX_SCALE
        );
    }
}
