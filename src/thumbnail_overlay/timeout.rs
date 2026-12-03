//! Compact controls for the existing thumbnail visibility policy.
use super::Visibility;
use gtk::prelude::*;
use pivra::settings::{THUMBNAIL_TIMEOUT_MAX, THUMBNAIL_TIMEOUT_MIN};
use std::rc::Rc;

pub(super) fn install(pin: &gtk::ToggleButton, state: &Rc<Visibility>) {
    let popup = gtk::Popover::builder()
        .position(gtk::PositionType::Top)
        .build();
    popup.set_widget_name("thumbnail-hold-popup");
    popup.set_parent(pin);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let controls = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    controls.add_css_class("linked");
    let minus = gtk::Button::from_icon_name("list-remove-symbolic");
    minus.set_tooltip_text(Some("Decrease Timeout"));
    minus.set_widget_name("thumbnail-timeout-minus");
    let plus = gtk::Button::from_icon_name("list-add-symbolic");
    plus.set_tooltip_text(Some("Increase Timeout"));
    plus.set_widget_name("thumbnail-timeout-plus");
    let seconds = gtk::Label::builder()
        .name("thumbnail-timeout-seconds")
        .width_chars(4)
        .build();
    seconds.add_css_class("numeric");
    let always = gtk::CheckButton::with_label("Always");
    always.set_widget_name("thumbnail-timeout-always");
    controls.append(&minus);
    controls.append(&seconds);
    controls.append(&plus);
    for widget in [controls.upcast_ref::<gtk::Widget>(), always.upcast_ref()] {
        content.append(widget);
    }
    popup.set_child(Some(&content));
    state.watch_popup(&popup);

    let refresh = {
        let minus = minus.downgrade();
        let plus = plus.downgrade();
        let seconds = seconds.downgrade();
        let controls = controls.downgrade();
        move |state: &Visibility| {
            let (Some(minus), Some(plus), Some(seconds), Some(controls)) = (
                minus.upgrade(),
                plus.upgrade(),
                seconds.upgrade(),
                controls.upgrade(),
            ) else {
                return;
            };
            let duration = state.idle_seconds.get();
            seconds.set_label(&format!("{duration} s"));
            controls.set_sensitive(!state.pinned.get());
            minus.set_sensitive(duration > THUMBNAIL_TIMEOUT_MIN);
            plus.set_sensitive(duration < THUMBNAIL_TIMEOUT_MAX);
        }
    };
    refresh(state);
    always.set_active(state.pinned.get());
    for (button, step) in [(minus.clone(), -1), (plus.clone(), 1)] {
        let weak = Rc::downgrade(state);
        let refresh = refresh.clone();
        button.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade().filter(|state| !state.pinned.get()) {
                state.set_idle_seconds(state.idle_seconds.get().saturating_add_signed(step));
                refresh(&state);
            }
        });
    }
    let weak = Rc::downgrade(state);
    always.connect_toggled(move |check| {
        if let Some(state) = weak.upgrade() {
            state.set_always(check.is_active());
            refresh(&state);
        }
    });
    let owner = Rc::downgrade(state);
    let weak_popup = popup.downgrade();
    pin.connect_clicked(move |pin| {
        let (Some(state), Some(popup)) = (owner.upgrade(), weak_popup.upgrade()) else {
            return;
        };
        // GtkToggleButton updates active before clicked. Keep the icon bound
        // to Always; the click itself only opens or closes the popover.
        pin.set_active(state.pinned.get());
        if popup.is_mapped() {
            popup.popdown();
        } else {
            popup.popup();
        }
    });
    pin.connect_destroy(move |_| {
        if popup.parent().is_some() {
            popup.unparent();
        }
    });
}
