//! Lightweight local folder bookmarks and same-window catalog admission.

use super::{favorite_browser::Browser, places, undo::Undo};
use adw::prelude::*;
use gtk::{gio, glib};
use std::rc::Rc;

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

fn items(store: &gio::ListStore) -> impl Iterator<Item = (u32, Favorite)> + '_ {
    (0..store.n_items()).filter_map(|index| {
        let record = store.item(index).and_downcast::<glib::BoxedAnyObject>()?;
        let favorite = record.borrow::<Favorite>().clone();
        Some((index, favorite))
    })
}

fn save(store: &gio::ListStore) {
    let text: String = items(store)
        .map(|(_, item)| format!("{}\t{}\n", item.label, item.uri))
        .collect();
    places::save(SETTINGS, &text);
}

thread_local! {
    static FAVORITES: gio::ListStore = {
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        for favorite in parse(&places::read(SETTINGS, 144 * 1024).unwrap_or_default()) {
            store.append(&glib::BoxedAnyObject::new(favorite));
        }
        store
    };
    static SHOW: gio::SimpleAction = {
        let visible = places::read("show-favorites.conf", 16).is_none_or(|value| value.trim() != "false");
        let action = gio::SimpleAction::new_stateful("show-favorites", None, &visible.to_variant());
        action.connect_change_state(|action, value| {
            if let Some(visible) = value.and_then(|value| value.get::<bool>()) {
                places::save("show-favorites.conf", if visible { "true\n" } else { "false\n" });
                action.set_state(&visible.to_variant());
            }
        });
        action
    };
}

pub(super) fn install(
    window: &adw::ApplicationWindow,
    undo: &Rc<Undo>,
) -> (gtk::CheckButton, gtk::Stack) {
    let preference = gtk::CheckButton::with_label("Show Favorites");
    preference.set_widget_name("show-favorite-folders");
    preference.set_halign(gtk::Align::Center);
    preference.set_action_name(Some("win.show-favorites"));
    let stack = gtk::Stack::builder()
        .name("favorite-folders-panel")
        .vhomogeneous(false)
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    stack.add_named(&content, Some("favorites"));
    let browser = Browser::new(window, &stack);
    stack.set_visible_child_name("favorites");
    SHOW.with(|action| {
        window.add_action(action);
        action
            .bind_property("state", &stack, "visible")
            .transform_to(|_, state: glib::Variant| state.get::<bool>())
            .sync_create()
            .build();
    });

    let head = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let title = gtk::Label::new(Some("Favorites"));
    title.add_css_class("heading");
    title.set_hexpand(true);
    title.set_xalign(0.);
    head.append(&title);
    let add = gtk::Button::with_label("Add Folder");
    add.add_css_class("flat");
    add.set_widget_name("favorite-add-folder");
    let owner = window.downgrade();
    let notify = undo.clone();
    add.connect_clicked(move |_| {
        let Some(window) = owner.upgrade() else {
            return;
        };
        let notify = notify.clone();
        let dialog = gtk::FileDialog::builder()
            .title("Add Favorite Folder")
            .modal(true)
            .build();
        dialog.select_folder(Some(&window), gio::Cancellable::NONE, move |result| {
            if let Ok(folder) = result
                && let Some(path) = folder.path()
            {
                let uri = folder.uri().to_string();
                let label: String = path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
                    .chars()
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .take(64)
                    .collect();
                FAVORITES.with(|store| {
                    if items(store).any(|(_, item)| item.uri == uri) {
                        notify.notify("Folder is already a favorite");
                    } else if store.n_items() as usize >= MAX {
                        notify.notify("Favorite folder limit reached");
                    } else if places::local_uri(&uri) && valid_label(&label) {
                        store.append(&glib::BoxedAnyObject::new(Favorite { label, uri }));
                        save(store);
                        notify.notify("Favorite folder added");
                    }
                });
            }
        });
    });
    head.append(&add);
    content.append(&head);
    let rows = gtk::ListBox::new();
    rows.set_selection_mode(gtk::SelectionMode::None);
    rows.add_css_class("boxed-list");
    let window = window.downgrade();
    let undo = undo.clone();
    FAVORITES.with(|store| {
        rows.bind_model(Some(store), move |item| {
            let record = item
                .downcast_ref::<glib::BoxedAnyObject>()
                .expect("favorite");
            let item = record.borrow::<Favorite>().clone();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            let open = gtk::Button::new();
            open.set_widget_name("open-favorite-folder");
            let label = gtk::Label::builder()
                .label(&item.label)
                .xalign(0.)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .max_width_chars(40)
                .build();
            open.set_child(Some(&label));
            open.set_hexpand(true);
            open.add_css_class("flat");
            let folder = gio::File::for_uri(&item.uri)
                .path()
                .expect("local bookmark");
            open.set_tooltip_text(Some(&folder.to_string_lossy()));
            let browser = browser.clone();
            let title = item.label.clone();
            open.connect_clicked(move |_| browser.open(folder.clone(), title.clone()));
            let edit = gtk::Button::from_icon_name("document-edit-symbolic");
            edit.add_css_class("flat");
            edit.set_tooltip_text(Some("Rename Favorite"));
            let owner = window.clone();
            let record = item.clone();
            edit.connect_clicked(move |_| {
                if let Some(window) = owner.upgrade() {
                    rename_label(&window, &record);
                }
            });
            let remove = gtk::Button::from_icon_name("list-remove-symbolic");
            remove.add_css_class("flat");
            remove.set_tooltip_text(Some("Remove Favorite"));
            let owner = window.clone();
            let notify = undo.clone();
            remove.connect_clicked(move |_| {
                if let Some(window) = owner.upgrade() {
                    confirm_removal(&window, &item, &notify);
                }
            });
            for control in [&open, &edit, &remove] {
                row.append(control);
            }
            row.upcast()
        })
    });
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .max_content_height(192)
        .propagate_natural_height(true)
        .child(&rows)
        .build();
    content.append(&scroll);
    (preference, stack)
}

fn confirm_removal(window: &adw::ApplicationWindow, favorite: &Favorite, notify: &Rc<Undo>) {
    let path = gio::File::for_uri(&favorite.uri)
        .path()
        .expect("local bookmark");
    let dialog = adw::MessageDialog::new(
        Some(window),
        Some("Remove Favorite?"),
        Some(&format!(
            "{}\n{}\n\nOnly the favorite entry will be removed. The folder and its contents will remain on disk.",
            favorite.label,
            path.display()
        )),
    );
    dialog.set_destroy_with_parent(true);
    dialog.set_modal(true);
    dialog.add_responses(&[("cancel", "Cancel"), ("remove", "Remove")]);
    dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
    dialog.set_close_response("cancel");
    dialog.set_default_response(Some("cancel"));
    let favorite = favorite.clone();
    let notify = notify.clone();
    dialog.connect_response(None, move |_, response| {
        if response == "remove" {
            FAVORITES.with(|store| {
                if let Some((index, _)) = items(store).find(|(_, item)| item == &favorite) {
                    store.remove(index);
                    save(store);
                    notify.notify("Favorite removed");
                }
            });
        }
    });
    dialog.present();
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
        FAVORITES.with(|store| {
            if let Some((index, mut item)) = items(store).find(|(_, favorite)| favorite.uri == uri)
            {
                item.label = label.text().trim().to_owned();
                store.splice(index, 1, &[glib::BoxedAnyObject::new(item)]);
                save(store);
            }
        });
    });
    dialog.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favorites_deduplicate_local_bookmarks() {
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
    }
}
