use gtk::prelude::*;

pub(super) fn set_always(pin: &gtk::ToggleButton, enabled: bool) {
    if pin.is_active() == enabled {
        return;
    }
    pin.emit_clicked();
    let mut child = pin.first_child();
    let popup = loop {
        let widget = child.expect("thumbnail hold popover");
        child = widget.next_sibling();
        if let Ok(popup) = widget.downcast::<gtk::Popover>() {
            break popup;
        }
    };
    popup
        .child()
        .unwrap()
        .last_child()
        .and_downcast::<gtk::CheckButton>()
        .unwrap()
        .set_active(enabled);
    popup.popdown();
    assert_eq!(pin.is_active(), enabled);
}
