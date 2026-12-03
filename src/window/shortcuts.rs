//! Editable window shortcuts. Dispatch still runs through the existing handlers.

use super::places;
use adw::prelude::*;
use gtk::{gdk, glib};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const SETTINGS: &str = "shortcuts.conf";
// Window-dispatched commands whose default key has one owner.
const COMMANDS: [(&str, &str, &str); 15] = [
    ("info", "Media Info", "i"),
    ("frame", "Save Video Frame", "s"),
    ("save", "Save Image", "<Control>s"),
    ("save-as", "Save Image As", "<Control><Shift>s"),
    ("rotate", "Rotate Clockwise", "r"),
    ("rotate-back", "Rotate Counterclockwise", "<Shift>r"),
    ("segment-start", "Set Loop Start", "a"),
    ("segment-end", "Set Loop End", "b"),
    ("rename", "Rename", "F2"),
    ("trash", "Move to Trash", "Delete"),
    ("undo", "Undo", "<Control>z"),
    ("slideshow", "Start Slideshow", "F5"),
    ("fit", "Fit Image", "F6"),
    ("fill", "Fill Image", "F7"),
    ("actual", "Actual Size", "F8"),
];
const PROTECTED: &[(&str, &str)] = &[
    ("Open File", "<Control>o"),
    ("Copy Files", "<Control>c"),
    ("Compare Images", "<Control><Shift>c"),
    ("Select All", "<Control>a"),
    ("Fullscreen", "f"),
    ("Fullscreen", "<Shift>f"),
    ("Fullscreen", "F11"),
    ("Thumbnail Strip", "t"),
    ("Thumbnail Strip", "<Shift>t"),
    ("Scroll Zoom", "z"),
    ("Scroll Zoom", "<Shift>z"),
    ("Previous Media", "Left"),
    ("Next Media", "Right"),
    ("Seek Backward", "<Control>Left"),
    ("Seek Forward", "<Control>Right"),
    ("Pause or Resume", "space"),
    ("Mute Video", "m"),
    ("Mute Video", "<Shift>m"),
    ("Previous Frame", "comma"),
    ("Next Frame", "period"),
    ("Dismiss or Close", "Escape"),
    ("Keyboard Focus", "Tab"),
    ("Keyboard Focus", "<Shift>Tab"),
    ("Keyboard Focus", "ISO_Left_Tab"),
    ("Activate Control", "Return"),
    ("Activate Control", "KP_Enter"),
    ("Close Window", "<Alt>F4"),
    ("Text Editing", "<Control>x"),
    ("Text Editing", "<Control>v"),
    ("Text Editing", "<Control>y"),
    ("Text Editing", "<Control><Shift>z"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Chord(gdk::Key, gdk::ModifierType);

impl Chord {
    fn new(key: gdk::Key, state: gdk::ModifierType) -> Self {
        Self(
            key.to_lower(),
            state
                & (gdk::ModifierType::SHIFT_MASK
                    | gdk::ModifierType::CONTROL_MASK
                    | gdk::ModifierType::ALT_MASK
                    | gdk::ModifierType::SUPER_MASK
                    | gdk::ModifierType::META_MASK
                    | gdk::ModifierType::HYPER_MASK),
        )
    }
    fn parse(text: &str) -> Option<Self> {
        let (key, modifiers) = gtk::accelerator_parse(text)?;
        Some(Self::new(key, modifiers))
    }
    fn label(self) -> glib::GString {
        gtk::accelerator_get_label(self.0, self.1)
    }
}

fn legacy_alias(index: usize, default: Chord, pressed: Chord) -> bool {
    matches!(
        COMMANDS[index].0,
        "info" | "trash" | "rename" | "slideshow" | "fit" | "fill" | "actual"
    ) && pressed.0 == default.0
        && pressed.1 == gdk::ModifierType::SHIFT_MASK
}

struct Bindings {
    defaults: [Chord; COMMANDS.len()],
    current: [Option<Chord>; COMMANDS.len()],
}

impl Bindings {
    fn new(text: &str) -> Self {
        let defaults =
            COMMANDS.map(|(_, _, text)| Chord::parse(text).expect("default accelerator"));
        let mut this = Self {
            defaults,
            current: defaults.map(Some),
        };
        let added = |index: usize| matches!(COMMANDS[index].0, "save" | "save-as");
        // Apply existing custom bindings before assigning newly added defaults.
        for index in 0..COMMANDS.len() {
            if added(index) {
                this.current[index] = None;
            }
        }
        let entries = || text.lines().filter_map(|line| line.split_once('\t'));
        for fresh in [false, true] {
            for (name, key) in entries() {
                if let Some(index) = COMMANDS.iter().position(|entry| entry.0 == name)
                    && added(index) == fresh
                    && let Some(chord) = Chord::parse(key)
                    && this.validate(index, chord).is_ok()
                {
                    this.current[index] = Some(chord);
                }
            }
        }
        for index in 0..COMMANDS.len() {
            if added(index)
                && this.current[index].is_none()
                && this.validate(index, defaults[index]).is_ok()
            {
                this.current[index] = Some(defaults[index]);
            }
        }
        this
    }

    fn validate(&self, index: usize, chord: Chord) -> Result<(), &'static str> {
        if let Some((name, _)) = PROTECTED
            .iter()
            .find(|(_, text)| Chord::parse(text) == Some(chord))
        {
            return Err(name);
        }
        if let Some(other) = self.current.iter().enumerate().find_map(|(other, bound)| {
            let conflict = bound.is_some_and(|bound| {
                bound == chord || bound == self.defaults[other] && legacy_alias(other, bound, chord)
            });
            (other != index && conflict).then_some(other)
        }) {
            return Err(COMMANDS[other].1);
        }
        if chord != self.defaults[index] && !gtk::accelerator_valid(chord.0, chord.1) {
            return Err("Choose a valid key combination");
        }
        Ok(())
    }

    fn save(&self) {
        let text: String = self
            .current
            .iter()
            .zip(self.defaults)
            .zip(COMMANDS)
            .filter_map(|((key, default), (id, _, _))| {
                key.filter(|key| *key != default)
                    .map(|key| format!("{id}\t{}\n", gtk::accelerator_name(key.0, key.1)))
            })
            .collect();
        places::save(SETTINGS, &text);
    }

    fn translate(&self, pressed: Chord) -> Option<Option<Chord>> {
        if let Some(index) = self.current.iter().enumerate().find_map(|(index, key)| {
            (*key == Some(pressed) && pressed != self.defaults[index]).then_some(index)
        }) {
            return Some(Some(self.defaults[index]));
        }
        for (index, default) in self.defaults.iter().enumerate() {
            if self.current[index] != Some(*default)
                && (pressed == *default || legacy_alias(index, *default, pressed))
            {
                return None;
            }
        }
        Some(None)
    }
}

thread_local! {
    static BINDINGS: RefCell<Bindings> =
        RefCell::new(Bindings::new(&places::read(SETTINGS, 16 * 1024).unwrap_or_default()));
}

pub(super) fn translate(
    key: gdk::Key,
    state: gdk::ModifierType,
) -> Option<(gdk::Key, gdk::ModifierType)> {
    BINDINGS.with(|bindings| {
        bindings
            .borrow()
            .translate(Chord::new(key, state))
            .map(|translated| translated.map_or((key, state), |chord| (chord.0, chord.1)))
    })
}

/// Resolve the command routed by this menu item before reading its effective key.
pub(super) fn menu_hint(
    window: &adw::ApplicationWindow,
    action: &str,
    target: Option<&str>,
) -> Option<glib::GString> {
    let slideshow = super::slideshow::active(window);
    let command = match (action, target) {
        ("media-info", _) => Some("info"),
        ("save-video-frame", _) if !slideshow => Some("frame"),
        ("save-image", _) => Some("save"),
        ("save-image-as", _) => Some("save-as"),
        ("transform-image", Some("clockwise")) => Some("rotate"),
        ("transform-image", Some("counterclockwise")) => Some("rotate-back"),
        ("video-loop-start", _) if !slideshow => Some("segment-start"),
        ("video-loop-end", _) if !slideshow => Some("segment-end"),
        ("rename-media" | "batch-rename", _) if !slideshow => Some("rename"),
        ("trash-selected", _) if !slideshow => Some("trash"),
        ("undo", _) => Some("undo"),
        ("context-slideshow", _) if !slideshow => Some("slideshow"),
        ("image-mode", Some("fit")) if !slideshow => Some("fit"),
        ("image-mode", Some("fill")) if !slideshow => Some("fill"),
        ("image-mode", Some("actual")) if !slideshow => Some("actual"),
        _ => None,
    };
    if let Some(command) = command {
        let index = COMMANDS.iter().position(|(id, _, _)| *id == command)?;
        return BINDINGS.with(|bindings| bindings.borrow().current[index].map(Chord::label));
    }

    let protected = match action {
        "select-all-thumbnails" => "Select All",
        "choose-media" => {
            let app = window.application()?;
            return app
                .accels_for_action("win.choose-media")
                .first()
                .and_then(|accelerator| Chord::parse(accelerator))
                .map(Chord::label);
        }
        "copy-files" => "Copy Files",
        "compare-images" => "Compare Images",
        "context-fullscreen" => "Fullscreen",
        "context-thumbnails" => "Thumbnail Strip",
        "context-zoom" => "Scroll Zoom",
        "context-playback" if !slideshow => "Pause or Resume",
        "clear-thumbnail-selection" => "Dismiss or Close",
        "context-slideshow"
            if slideshow
                && !window
                    .lookup_action("clear-thumbnail-selection")
                    .is_some_and(|action| action.is_enabled()) =>
        {
            "Dismiss or Close"
        }
        _ => return None,
    };
    PROTECTED
        .iter()
        .find(|(name, _)| *name == protected)
        .and_then(|(_, accelerator)| Chord::parse(accelerator))
        .map(Chord::label)
}

pub(super) fn install(window: &adw::ApplicationWindow) -> gtk::Button {
    let button = gtk::Button::from_icon_name("input-keyboard-symbolic");
    button.set_tooltip_text(Some("Keyboard Shortcuts"));
    button.update_property(&[gtk::accessible::Property::Label("Keyboard Shortcuts")]);
    button.set_widget_name("keyboard-shortcuts-button");
    let action = gtk::gio::SimpleAction::new("keyboard-shortcuts", None);
    let owner = window.downgrade();
    action.connect_activate(move |_, _| {
        if let Some(window) = owner.upgrade() {
            show(&window);
        }
    });
    window.add_action(&action);
    button.set_action_name(Some("win.keyboard-shortcuts"));
    button
}

type Rows = Rc<RefCell<Vec<glib::WeakRef<adw::ActionRow>>>>;

fn refresh(rows: &Rows) {
    BINDINGS.with(|bindings| {
        let bindings = bindings.borrow();
        for (index, row) in rows.borrow().iter().enumerate() {
            if let Some(row) = row.upgrade() {
                row.set_subtitle(&format!(
                    "Current {} · Default {}",
                    bindings.current[index].map_or_else(|| "Unassigned".into(), Chord::label),
                    bindings.defaults[index].label()
                ));
            }
        }
    });
}

fn show(window: &adw::ApplicationWindow) {
    let dialog = adw::MessageDialog::new(Some(window), Some("Keyboard Shortcuts"), None);
    dialog.set_widget_name("keyboard-shortcuts-dialog");
    dialog.set_default_size(580, -1);
    dialog.set_destroy_with_parent(true);
    dialog.add_responses(&[("close", "Close")]);
    dialog.set_close_response("close");
    let rows: Rows = Rc::default();
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::None);
    list.add_css_class("boxed-list");
    for (index, (id, title, _)) in COMMANDS.iter().enumerate() {
        let row = adw::ActionRow::new();
        row.set_title(title);
        row.set_title_lines(1);
        row.set_subtitle_lines(1);
        row.set_title_selectable(false);
        let edit = gtk::Button::with_label("Reassign");
        edit.set_widget_name(&format!("shortcut-edit-{id}"));
        let reset = gtk::Button::with_label("Restore Default");
        reset.set_widget_name(&format!("shortcut-reset-{id}"));
        edit.set_valign(gtk::Align::Center);
        reset.set_valign(gtk::Align::Center);
        let controls = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        controls.set_valign(gtk::Align::Center);
        controls.append(&edit);
        controls.append(&reset);
        row.add_suffix(&controls);
        rows.borrow_mut().push(row.downgrade());
        let parent = dialog.downgrade();
        let all_rows = rows.clone();
        edit.connect_clicked(move |_| {
            if let Some(dialog) = parent.upgrade() {
                capture(&dialog, index, all_rows.clone());
            }
        });
        let all_rows = rows.clone();
        let target = row.downgrade();
        reset.connect_clicked(move |_| {
            let result = BINDINGS.with(|bindings| {
                let mut bindings = bindings.borrow_mut();
                let key = bindings.defaults[index];
                bindings.validate(index, key)?;
                bindings.current[index] = Some(key);
                bindings.save();
                Ok::<_, &str>(())
            });
            if let Err(conflict) = result {
                if let Some(row) = target.upgrade() {
                    row.set_subtitle(&format!("Default shortcut is in use by {conflict}"));
                }
            } else {
                refresh(&all_rows);
            }
        });
        list.append(&row);
    }
    refresh(&rows);
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .max_content_height(360)
        .min_content_width(390)
        .max_content_width(560)
        .propagate_natural_width(true)
        .propagate_natural_height(true)
        .child(&list)
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
    content.append(&scroll);
    let reset = gtk::Button::with_label("Reset All Defaults");
    reset.set_widget_name("shortcut-reset-all");
    reset.connect_clicked(move |_| {
        BINDINGS.with(|bindings| {
            let mut bindings = bindings.borrow_mut();
            bindings.current = bindings.defaults.map(Some);
            bindings.save();
        });
        refresh(&rows);
    });
    content.append(&reset);
    dialog.set_extra_child(Some(&content));
    dialog.present();
}

fn capture(parent: &adw::MessageDialog, index: usize, rows: Rows) {
    let dialog = adw::MessageDialog::new(
        Some(parent),
        Some(COMMANDS[index].1),
        Some("Press the new shortcut"),
    );
    dialog.set_widget_name("shortcut-capture-dialog");
    dialog.set_destroy_with_parent(true);
    dialog.add_responses(&[("cancel", "Cancel"), ("apply", "Apply")]);
    dialog.set_close_response("cancel");
    dialog.set_response_enabled("apply", false);
    dialog.set_response_appearance("apply", adw::ResponseAppearance::Suggested);
    let key = Rc::new(Cell::new(None));
    let controller = gtk::EventControllerKey::new();
    controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    let owner = dialog.downgrade();
    let selected = key.clone();
    controller.connect_key_pressed(move |_, pressed, _, modifiers| {
        if matches!(pressed, gdk::Key::Escape | gdk::Key::Tab | gdk::Key::ISO_Left_Tab | gdk::Key::Return | gdk::Key::KP_Enter) {
            return glib::Propagation::Proceed;
        }
        let Some(dialog) = owner.upgrade() else { return glib::Propagation::Stop };
        let chord = Chord::new(pressed, modifiers);
        let result = BINDINGS.with(|bindings| bindings.borrow().validate(index, chord));
        selected.set(result.is_ok().then_some(chord));
        dialog.set_response_enabled("apply", result.is_ok());
        match result {
            Ok(()) => dialog.set_body(&format!("New shortcut · {}", chord.label())),
            Err("Choose a valid key combination") => dialog.set_body("Choose a valid key combination"),
            Err(owner) => dialog.set_body(&format!("Already assigned to {owner}. Choose another shortcut or reassign that action first.")),
        }
        glib::Propagation::Stop
    });
    dialog.add_controller(controller);
    dialog.connect_response(None, move |_, response| {
        if response == "apply"
            && let Some(chord) = key.get()
        {
            BINDINGS.with(|bindings| {
                let mut bindings = bindings.borrow_mut();
                if bindings.validate(index, chord).is_ok() {
                    bindings.current[index] = Some(chord);
                    bindings.save();
                }
            });
            refresh(&rows);
        }
    });
    dialog.present();
}
