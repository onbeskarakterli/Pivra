//! Lightweight local folder bookmarks and same-window catalog admission.

use super::{
    FileContext, FolderWatch, ImageView, display_selected, empty_state, places, undo::Undo,
    update_title,
};
use adw::prelude::*;
use gtk::{gio, glib};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const SETTINGS: &str = "favorite-folders.conf";
const MAX: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Favorite {
    label: String,
    uri: String,
}

fn valid_label(label: &str) -> bool {
    !label.trim().is_empty() && label.len() <= 256 && !label.chars().any(char::is_control)
}

fn parse(text: &str) -> Vec<Favorite> {
    let mut items: Vec<Favorite> = Vec::new();
    for (label, uri) in text.lines().filter_map(|line| line.split_once('\t')) {
        if valid_label(label) && places::local_uri(uri) && !items.iter().any(|item| item.uri == uri)
        {
            items.push(Favorite {
                label: label.into(),
                uri: uri.into(),
            });
            if items.len() == MAX {
                break;
            }
        }
    }
    items
}

fn save(items: &[Favorite]) {
    let text: String = items
        .iter()
        .map(|item| format!("{}\t{}\n", item.label, item.uri))
        .collect();
    places::save(SETTINGS, &text);
}

thread_local! {
    static FAVORITES: RefCell<Vec<Favorite>> = RefCell::new(
        parse(&places::read(SETTINGS, 144 * 1024).unwrap_or_default())
    );
}

struct OpenFolder {
    window: glib::WeakRef<adw::ApplicationWindow>,
    title: glib::WeakRef<adw::WindowTitle>,
    context: Rc<RefCell<FileContext>>,
    watch: Rc<RefCell<Option<Rc<FolderWatch>>>>,
    view: ImageView,
    undo: Rc<Undo>,
    pending: RefCell<Option<Arc<AtomicBool>>>,
}

impl OpenFolder {
    fn cancel(&self) {
        if let Some(old) = self.pending.borrow_mut().take() {
            old.store(true, Ordering::Relaxed);
        }
    }

    fn select(self: &Rc<Self>, folder: PathBuf) {
        self.cancel();
        let token = Arc::new(AtomicBool::new(false));
        self.pending.replace(Some(token.clone()));
        let expected = self.context.borrow().revision;
        let worker = token.clone();
        let source = folder.clone();
        let job = gio::spawn_blocking(move || first_candidate(&source, &worker));
        let owner = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = job.await;
            let Some(owner) = owner.upgrade() else { return };
            if token.load(Ordering::Relaxed) {
                return;
            }
            owner.pending.borrow_mut().take();
            if owner.context.borrow().revision != expected {
                return;
            }
            let Some(window) = owner.window.upgrade().filter(|window| window.is_visible()) else {
                return;
            };
            match result {
                Ok(Ok(Some(path))) => gio::prelude::ActionGroupExt::activate_action(
                    &window,
                    "open-file",
                    Some(&gio::File::for_path(path).uri().to_variant()),
                ),
                Ok(Ok(None)) => {
                    let target = gio::File::for_path(&folder).uri().to_variant();
                    if !super::image_edit::session::guard(
                        &window,
                        "show-empty-favorite",
                        Some(&target),
                    ) {
                        owner.show_empty(&window, &folder);
                    }
                }
                Ok(Err(error)) => owner
                    .undo
                    .notify(&format!("Could not open favorite folder · {error}")),
                Err(_) => owner.undo.notify("Could not scan favorite folder"),
            }
        });
    }

    fn show_empty(&self, window: &adw::ApplicationWindow, folder: &Path) {
        let Some(title) = self.title.upgrade() else {
            return;
        };
        gio::prelude::ActionGroupExt::activate_action(window, "slideshow-stop", None);
        if let Some(watch) = self.watch.borrow_mut().take() {
            watch.stop();
        }
        let mut context = self.context.borrow_mut();
        context.collection = pivra::catalog::MediaCollection::new(Vec::new());
        context.own_rename = None;
        context.suffix = None;
        context.warning = false;
        context.revision = context.revision.wrapping_add(1);
        update_title(window, &title, &context);
        display_selected(&self.view, &context);
        empty_state::show_folder(window, &folder.to_string_lossy());
    }
}

fn first_candidate(path: &Path, token: &AtomicBool) -> std::io::Result<Option<PathBuf>> {
    let report = pivra::discovery::scan_directory(path, token)?;
    let first = report
        .collection
        .items()
        .first()
        .map(|item| item.path().to_owned());
    if first.is_none() && !report.issues.is_empty() {
        return Err(std::io::Error::other("No readable media entries"));
    }
    Ok(first)
}

pub(super) fn install(
    window: &adw::ApplicationWindow,
    title: &adw::WindowTitle,
    context: &Rc<RefCell<FileContext>>,
    watch: &Rc<RefCell<Option<Rc<FolderWatch>>>>,
    view: &ImageView,
    undo: &Rc<Undo>,
) -> gtk::MenuButton {
    let state = Rc::new(OpenFolder {
        window: window.downgrade(),
        title: title.downgrade(),
        context: context.clone(),
        watch: watch.clone(),
        view: view.clone(),
        undo: undo.clone(),
        pending: RefCell::new(None),
    });
    let button = gtk::MenuButton::builder()
        .icon_name("user-bookmarks-symbolic")
        .tooltip_text("Favorite Folders")
        .build();
    button.set_widget_name("favorite-folders-button");
    let popover = gtk::Popover::new();
    let owner = state.clone();
    let empty = gio::SimpleAction::new("show-empty-favorite", Some(glib::VariantTy::STRING));
    let state_for_empty = Rc::downgrade(&state);
    empty.connect_activate(move |_, value| {
        if let Some(state) = state_for_empty.upgrade()
            && let Some(window) = state.window.upgrade()
            && let Some(folder) = value
                .and_then(|value| value.str())
                .and_then(|uri| gio::File::for_uri(uri).path())
            && !super::image_edit::session::guard(&window, "show-empty-favorite", value)
        {
            state.show_empty(&window, &folder);
        }
    });
    window.add_action(&empty);
    popover.connect_show(move |popover| rebuild(&owner, popover));
    button.set_popover(Some(&popover));
    let owner = Rc::downgrade(&state);
    window.connect_close_request(move |_| {
        if let Some(owner) = owner.upgrade() {
            owner.cancel();
        }
        glib::Propagation::Proceed
    });
    button
}

fn rebuild(state: &Rc<OpenFolder>, popover: &gtk::Popover) {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let add = gtk::Button::with_label("Add Current Folder");
    add.set_widget_name("favorite-add-current");
    let current = state
        .context
        .borrow()
        .collection
        .current()
        .and_then(|item| item.path().parent())
        .map(Path::to_owned);
    add.set_sensitive(current.is_some());
    if let Some(folder) = current {
        let popup = popover.downgrade();
        let notify = state.undo.clone();
        add.connect_clicked(move |_| {
            let uri = gio::File::for_path(&folder).uri().to_string();
            let label: String = folder
                .file_name()
                .unwrap_or(folder.as_os_str())
                .to_string_lossy()
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .take(64)
                .collect();
            FAVORITES.with(|catalog| {
                let mut items = catalog.borrow_mut();
                if items.iter().any(|item| item.uri == uri) {
                    notify.notify("Folder is already a favorite");
                } else if items.len() >= MAX {
                    notify.notify("Favorite folder limit reached");
                } else if places::local_uri(&uri) && valid_label(&label) {
                    items.push(Favorite {
                        label: label.clone(),
                        uri,
                    });
                    save(&items);
                    notify.notify("Favorite folder added");
                }
            });
            if let Some(popover) = popup.upgrade() {
                popover.popdown();
            }
        });
    }
    content.append(&add);
    let rows = gtk::Box::new(gtk::Orientation::Vertical, 4);
    FAVORITES.with(|catalog| {
        let items = catalog.borrow();
        if items.is_empty() {
            let label = gtk::Label::new(Some("No favorite folders"));
            label.add_css_class("dim-label");
            rows.append(&label);
        }
        for item in items.iter() {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            let open = gtk::Button::with_label(&item.label);
            open.set_widget_name("open-favorite-folder");
            open.set_hexpand(true);
            open.add_css_class("flat");
            let folder = gio::File::for_uri(&item.uri)
                .path()
                .expect("local bookmark");
            open.set_tooltip_text(Some(&folder.to_string_lossy()));
            let owner = state.clone();
            let popup = popover.downgrade();
            open.connect_clicked(move |_| {
                if let Some(popover) = popup.upgrade() {
                    popover.popdown();
                }
                owner.select(folder.clone());
            });
            let edit = gtk::Button::from_icon_name("document-edit-symbolic");
            edit.set_tooltip_text(Some("Rename Favorite"));
            let popup = popover.downgrade();
            let owner = state.window.clone();
            let record = item.clone();
            edit.connect_clicked(move |_| {
                if let Some(popover) = popup.upgrade() {
                    popover.popdown();
                }
                if let Some(window) = owner.upgrade() {
                    rename_label(&window, &record);
                }
            });
            let remove = gtk::Button::from_icon_name("list-remove-symbolic");
            remove.set_tooltip_text(Some("Remove Favorite"));
            let popup = popover.downgrade();
            let uri = item.uri.clone();
            remove.connect_clicked(move |_| {
                FAVORITES.with(|catalog| {
                    let mut items = catalog.borrow_mut();
                    items.retain(|item| item.uri != uri);
                    save(&items);
                });
                if let Some(popover) = popup.upgrade() {
                    popover.popdown();
                }
            });
            for control in [&open, &edit, &remove] {
                row.append(control);
            }
            rows.append(&row);
        }
    });
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .max_content_height(240)
        .propagate_natural_height(true)
        .child(&rows)
        .build();
    content.append(&scroll);
    popover.set_child(Some(&content));
}

fn rename_label(window: &adw::ApplicationWindow, favorite: &Favorite) {
    let dialog = adw::MessageDialog::new(Some(window), Some("Rename Favorite"), None);
    dialog.set_destroy_with_parent(true);
    dialog.add_responses(&[("cancel", "Cancel"), ("rename", "Rename")]);
    dialog.set_close_response("cancel");
    let label = gtk::Entry::new();
    label.set_max_length(64);
    label.set_text(&favorite.label);
    dialog.set_extra_child(Some(&label));
    let owner = dialog.downgrade();
    label.connect_changed(move |entry| {
        if let Some(dialog) = owner.upgrade() {
            dialog.set_response_enabled("rename", valid_label(&entry.text()));
        }
    });
    let uri = favorite.uri.clone();
    dialog.connect_response(None, move |_, response| {
        if response != "rename" || !valid_label(&label.text()) {
            return;
        }
        FAVORITES.with(|catalog| {
            let mut items = catalog.borrow_mut();
            if let Some(item) = items.iter_mut().find(|item| item.uri == uri) {
                item.label = label.text().trim().to_owned();
                save(&items);
            }
        });
    });
    dialog.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favorites_deduplicate_and_find_local_candidates() {
        let items = parse(
            "Fotoğraflar\tfile:///tmp/pictures\nDuplicate\tfile:///tmp/pictures\nRemote\thttps://example.invalid/",
        );
        assert_eq!(
            items,
            [Favorite {
                label: "Fotoğraflar".into(),
                uri: "file:///tmp/pictures".into()
            }]
        );
        let folder = tempfile::tempdir().unwrap();
        let token = AtomicBool::new(false);
        assert!(first_candidate(folder.path(), &token).unwrap().is_none());
        assert!(first_candidate(&folder.path().join("missing"), &token).is_err());
        for name in ["10.png", "2.png"] {
            std::fs::write(folder.path().join(name), b"candidate").unwrap();
        }
        assert_eq!(
            first_candidate(folder.path(), &token).unwrap(),
            Some(folder.path().join("2.png"))
        );
    }
}
