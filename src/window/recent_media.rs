//! Private, bounded recent media. Only successful presentation records entries.

use super::places;
use adw::prelude::*;
use gtk::{gio, glib};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const SETTINGS: &str = "recent-media.conf";
const MAX_ENTRIES: usize = 20;
const VISIBLE: usize = 6;
const RECORD: &str = "record-recent-media";
const ENABLED: &str = "keep-recent-media";

struct Document {
    enabled: bool,
    entries: Vec<String>,
}

impl Document {
    fn parse(text: &str) -> Self {
        let mut lines = text.lines();
        let enabled = lines.next() != Some("disabled");
        let mut entries = Vec::new();
        for uri in lines.filter(|uri| places::local_uri(uri)) {
            if !entries.iter().any(|record| record == uri) {
                entries.push(uri.to_owned());
                if entries.len() == MAX_ENTRIES {
                    break;
                }
            }
        }
        Self { enabled, entries }
    }

    fn remember(&mut self, uri: &str) -> bool {
        if !self.enabled
            || !places::local_uri(uri)
            || self.entries.first().is_some_and(|head| head == uri)
        {
            return false;
        }
        self.entries.retain(|record| record != uri);
        self.entries.insert(0, uri.to_owned());
        self.entries.truncate(MAX_ENTRIES);
        true
    }

    fn serialize(&self) -> String {
        format!(
            "{}\n{}\n",
            if self.enabled { "enabled" } else { "disabled" },
            self.entries.join("\n")
        )
    }
}

struct History {
    document: RefCell<Document>,
    model: gtk::StringList,
    enabled: gio::SimpleAction,
    saving: Cell<bool>,
    pending_save: RefCell<Option<String>>,
}

impl History {
    fn new() -> Rc<Self> {
        let document = Document::parse(&places::read(SETTINGS, 96 * 1024).unwrap_or_default());
        let enabled =
            gio::SimpleAction::new_stateful(ENABLED, None, &document.enabled.to_variant());
        let history = Rc::new(Self {
            document: RefCell::new(document),
            model: gtk::StringList::new(&[]),
            enabled,
            saving: Cell::new(false),
            pending_save: RefCell::new(None),
        });
        let weak = Rc::downgrade(&history);
        history.enabled.connect_change_state(move |action, state| {
            if let (Some(history), Some(enabled)) =
                (weak.upgrade(), state.and_then(|value| value.get::<bool>()))
            {
                history.document.borrow_mut().enabled = enabled;
                action.set_state(&enabled.to_variant());
                history.persist();
            }
        });
        history.refresh();
        history
    }

    fn refresh(&self) {
        let doc = self.document.borrow();
        let display: Vec<_> = doc
            .entries
            .iter()
            .take(VISIBLE)
            .map(String::as_str)
            .collect();
        self.model.splice(0, self.model.n_items(), &display);
    }

    fn persist(self: &Rc<Self>) {
        self.pending_save
            .replace(Some(self.document.borrow().serialize()));
        if self.saving.replace(true) {
            return;
        }
        let history = self.clone();
        let hold = gio::Application::default().map(|app| app.hold());
        glib::MainContext::default().spawn_local(async move {
            // A clear or disable can supersede queued navigation writes.
            while let Some(snapshot) = history.pending_save.take() {
                let job = gio::spawn_blocking(move || places::save(SETTINGS, &snapshot));
                if job.await.is_err() {
                    eprintln!("Pivra: recent-media save worker failed");
                }
            }
            history.saving.set(false);
            drop(hold);
        });
    }

    fn changed(self: &Rc<Self>) {
        self.refresh();
        self.persist();
    }
}

thread_local! {
    static RECENT: Rc<History> = History::new();
}

pub(super) fn install(window: &adw::ApplicationWindow) -> adw::Clamp {
    let history = RECENT.with(Rc::clone);
    let record = gio::SimpleAction::new(RECORD, Some(glib::VariantTy::STRING));
    let service = history.clone();
    record.connect_activate(move |_, value| {
        let changed = value
            .and_then(|value| value.str())
            .is_some_and(|uri| service.document.borrow_mut().remember(uri));
        if changed {
            service.changed();
        }
    });
    window.add_action(&record);
    window.add_action(&history.enabled);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let section = adw::Clamp::builder()
        .maximum_size(480)
        .tightening_threshold(360)
        .child(&content)
        .build();
    section.set_widget_name("recent-media");
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let title = gtk::Label::new(Some("Recent Media"));
    title.add_css_class("heading");
    title.set_hexpand(true);
    title.set_xalign(0.);
    let clear = gtk::Button::with_label("Clear History");
    clear.add_css_class("flat");
    header.set_widget_name("recent-history-heading");
    header.append(&title);
    header.append(&clear);
    content.append(&header);
    let rows = gtk::ListBox::new();
    rows.set_selection_mode(gtk::SelectionMode::None);
    rows.add_css_class("boxed-list");
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .max_content_height(192)
        .propagate_natural_height(true)
        .child(&rows)
        .build();
    content.append(&scroll);
    let recording = gtk::CheckButton::with_label("Record Recent Media");
    recording.set_widget_name("record-recent-media-preference");
    recording.set_halign(gtk::Align::Center);
    recording.set_action_name(Some("win.keep-recent-media"));
    content.append(&recording);

    let refresh_visible = {
        let header = header.downgrade();
        let scroll = scroll.downgrade();
        move |model: &gtk::StringList| {
            let present = model.n_items() > 0;
            if let Some(header) = header.upgrade() {
                header.set_visible(present);
            }
            if let Some(scroll) = scroll.upgrade() {
                scroll.set_visible(present);
            }
        }
    };
    refresh_visible(&history.model);
    let visibility = history
        .model
        .connect_items_changed(move |model, _, _, _| refresh_visible(model));
    let model = history.model.downgrade();
    let visibility = RefCell::new(Some(visibility));
    section.connect_destroy(move |_| {
        if let (Some(model), Some(handler)) = (model.upgrade(), visibility.take()) {
            model.disconnect(handler);
        }
    });
    let weak = Rc::downgrade(&history);
    clear.connect_clicked(move |_| {
        if let Some(history) = weak.upgrade() {
            history.document.borrow_mut().entries.clear();
            history.changed();
        }
    });
    let owner = window.downgrade();
    let weak = Rc::downgrade(&history);
    let revision = Rc::new(std::cell::Cell::new(0u64));
    rows.bind_model(Some(&history.model), move |item| {
        let uri = item
            .downcast_ref::<gtk::StringObject>()
            .expect("recent URL")
            .string()
            .to_string();
        let path = gio::File::for_uri(&uri).path().expect("local recent URL");
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let open = gtk::Button::new();
        open.add_css_class("flat");
        open.set_hexpand(true);
        let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let filename = gtk::Label::new(Some(
            &path.file_name().unwrap_or_default().to_string_lossy(),
        ));
        let parent = gtk::Label::new(path.parent().map(|path| path.to_string_lossy()).as_deref());
        parent.add_css_class("dim-label");
        parent.add_css_class("caption");
        for label in [&filename, &parent] {
            label.set_xalign(0.);
            label.set_max_width_chars(40);
            label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            text.append(label);
        }
        let open_body = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let icon =
            if pivra::discovery::candidate_kind(&path) == Some(pivra::media::MediaKind::Video) {
                "video-x-generic-symbolic"
            } else {
                "image-x-generic-symbolic"
            };
        open_body.append(&gtk::Image::from_icon_name(icon));
        open_body.append(&text);
        open.set_widget_name("open-recent-media");
        open.set_child(Some(&open_body));
        let owner = owner.clone();
        let target = uri.clone();
        let revision = revision.clone();
        open.connect_clicked(move |button| {
            let (owner, uri, path, button) = (
                owner.clone(),
                target.clone(),
                path.clone(),
                button.downgrade(),
            );
            let expected = revision.get().wrapping_add(1);
            revision.set(expected);
            let revision = revision.clone();
            let job = gio::spawn_blocking(move || path.is_file());
            glib::MainContext::default().spawn_local(async move {
                let result = job.await;
                let Some(window) = owner.upgrade().filter(|window| window.is_visible()) else {
                    return;
                };
                if revision.get() != expected
                    || window
                        .lookup_action("media-present")
                        .and_then(|action| action.state())
                        .and_then(|state| state.get::<bool>())
                        == Some(true)
                {
                    return;
                }
                match result {
                    Ok(true) => gio::prelude::ActionGroupExt::activate_action(
                        &window,
                        "open-file",
                        Some(&uri.to_variant()),
                    ),
                    _ => {
                        if let Some(button) = button.upgrade() {
                            button.set_tooltip_text(Some("This file is no longer available"));
                            button.set_sensitive(false);
                            if let Some(body) = button.child().and_downcast::<gtk::Box>() {
                                let label = gtk::Label::new(Some("Unavailable"));
                                label.add_css_class("caption");
                                body.append(&label);
                            }
                        }
                    }
                }
            });
        });
        let remove = gtk::Button::from_icon_name("list-remove-symbolic");
        remove.add_css_class("flat");
        remove.set_tooltip_text(Some("Remove from Recent"));
        let weak = weak.clone();
        remove.connect_clicked(move |_| {
            if let Some(history) = weak.upgrade() {
                history
                    .document
                    .borrow_mut()
                    .entries
                    .retain(|entry| entry != &uri);
                history.changed();
            }
        });
        row.append(&open);
        row.append(&remove);
        row.upcast()
    });
    section
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_is_bounded_deduplicated_ordered_and_optional() {
        let mut document = Document::parse(
            "enabled\nhttps://example.invalid/test.png\nfile:///tmp/a.png\nfile:///tmp/a.png",
        );
        assert_eq!(document.entries, ["file:///tmp/a.png"]);
        for index in 0..30 {
            assert!(document.remember(&format!("file:///tmp/{index}.png")));
        }
        assert_eq!(document.entries.len(), MAX_ENTRIES);
        assert!(document.remember("file:///tmp/20.png"));
        assert_eq!(document.entries[0], "file:///tmp/20.png");
        assert_eq!(
            Document::parse(&document.serialize()).entries,
            document.entries
        );
        document.enabled = false;
        assert!(!document.remember("file:///tmp/private.png"));
        document.entries.clear();
        let restored = Document::parse(&document.serialize());
        assert!(restored.entries.is_empty() && !restored.enabled);
    }
}
