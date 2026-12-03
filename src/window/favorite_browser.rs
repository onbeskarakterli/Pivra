//! One-directory browsing for local and mounted favorite folders.
use adw::prelude::*;
use gtk::{gio, glib};
use std::{cell::RefCell, path::PathBuf, rc::Rc};

struct Entry {
    path: PathBuf,
    folder: bool,
}

pub(super) struct Browser {
    window: glib::WeakRef<adw::ApplicationWindow>,
    stack: glib::WeakRef<gtk::Stack>,
    path: RefCell<Option<PathBuf>>,
    pending: RefCell<Option<glib::JoinHandle<()>>>,
    title: gtk::Label,
    status: gtk::Label,
    parent: gtk::Button,
    entries: gio::ListStore,
}

impl Browser {
    pub(super) fn new(window: &adw::ApplicationWindow, stack: &gtk::Stack) -> Rc<Self> {
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let back = gtk::Button::with_label("Favorites");
        back.set_widget_name("favorite-browser-back");
        let parent = gtk::Button::from_icon_name("go-up-symbolic");
        parent.set_widget_name("favorite-browser-parent");
        parent.set_tooltip_text(Some("Parent Folder"));
        let title = gtk::Label::builder()
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .hexpand(true)
            .xalign(0.)
            .css_classes(["heading"])
            .build();
        header.append(&back);
        header.append(&parent);
        header.append(&title);

        let status = gtk::Label::builder()
            .name("favorite-browser-status")
            .wrap(true)
            .xalign(0.)
            .css_classes(["dim-label"])
            .build();
        let entries = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = gtk::SingleSelection::new(Some(entries.clone()));
        selection.set_autoselect(false);
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(|_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            row.set_margin_top(5);
            row.set_margin_bottom(5);
            row.append(&gtk::Image::new());
            row.append(
                &gtk::Label::builder()
                    .ellipsize(gtk::pango::EllipsizeMode::Middle)
                    .hexpand(true)
                    .xalign(0.)
                    .build(),
            );
            item.set_child(Some(&row));
        });
        factory.connect_bind(|_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();
            let entry = item.item().and_downcast::<glib::BoxedAnyObject>().unwrap();
            let entry = entry.borrow::<Entry>();
            let row = item.child().unwrap();
            let icon = row.first_child().and_downcast::<gtk::Image>().unwrap();
            icon.set_icon_name(Some(if entry.folder {
                "folder-symbolic"
            } else if pivra::discovery::candidate_kind(&entry.path)
                == Some(pivra::media::MediaKind::Video)
            {
                "video-x-generic-symbolic"
            } else {
                "image-x-generic-symbolic"
            }));
            let label = row.last_child().and_downcast::<gtk::Label>().unwrap();
            label.set_label(&entry.path.file_name().unwrap_or_default().to_string_lossy());
            label.set_tooltip_text(Some(&entry.path.to_string_lossy()));
        });
        let list = gtk::ListView::new(Some(selection), Some(factory));
        list.set_widget_name("favorite-browser-entries");
        list.set_single_click_activate(true);
        list.add_css_class("boxed-list");
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .max_content_height(192)
            .propagate_natural_height(true)
            .child(&list)
            .build();
        let page = gtk::Box::new(gtk::Orientation::Vertical, 6);
        page.append(&header);
        page.append(&status);
        page.append(&scroll);
        stack.add_named(&page, Some("browse"));

        let browser = Rc::new(Self {
            window: window.downgrade(),
            stack: stack.downgrade(),
            path: RefCell::default(),
            pending: RefCell::default(),
            title,
            status,
            parent,
            entries,
        });
        let weak = Rc::downgrade(&browser);
        list.connect_activate(move |_, index| {
            let Some(browser) = weak.upgrade() else {
                return;
            };
            let Some(item) = browser
                .entries
                .item(index)
                .and_downcast::<glib::BoxedAnyObject>()
            else {
                return;
            };
            let entry = item.borrow::<Entry>();
            if entry.folder {
                browser.open(entry.path.clone());
            } else if let Some(window) = browser.window.upgrade() {
                let uri = gio::File::for_path(&entry.path).uri().to_variant();
                gio::prelude::ActionGroupExt::activate_action(&window, "open-file", Some(&uri));
            }
        });
        let weak = Rc::downgrade(&browser);
        browser.parent.connect_clicked(move |_| {
            let Some(browser) = weak.upgrade() else {
                return;
            };
            let parent = browser
                .path
                .borrow()
                .as_ref()
                .and_then(|path| path.parent())
                .map(PathBuf::from);
            if let Some(parent) = parent {
                browser.open(parent);
            }
        });
        let weak = Rc::downgrade(&browser);
        back.connect_clicked(move |_| {
            if let Some(browser) = weak.upgrade() {
                browser.cancel();
                if let Some(stack) = browser.stack.upgrade() {
                    stack.set_visible_child_name("favorites");
                }
            }
        });
        let weak = Rc::downgrade(&browser);
        stack.connect_unmap(move |_| {
            if let Some(browser) = weak.upgrade()
                && browser.cancel()
            {
                // A hidden or closed window should not keep an outstanding scan.
                if let Some(stack) = browser.stack.upgrade() {
                    stack.set_visible_child_name("favorites");
                }
            }
        });
        browser
    }

    fn cancel(&self) -> bool {
        if let Some(job) = self.pending.borrow_mut().take() {
            job.abort();
            true
        } else {
            false
        }
    }

    pub(super) fn open(self: &Rc<Self>, path: PathBuf) {
        self.cancel();
        if let Some(stack) = self.stack.upgrade() {
            stack.set_visible_child_name("browse");
        }
        let location = path.to_string_lossy();
        self.title.set_label(&location);
        self.title.set_tooltip_text(Some(&location));
        self.parent.set_sensitive(path.parent().is_some());
        self.path.replace(Some(path.clone()));
        self.entries.remove_all();
        self.status.set_label("Loading folder…");
        self.status.set_visible(true);

        let owner = Rc::downgrade(self);
        let task = glib::MainContext::default().spawn_local(async move {
            let result = read_folder(path).await;
            let Some(browser) = owner.upgrade() else {
                return;
            };
            browser.pending.borrow_mut().take();
            match result {
                Ok(items) if items.is_empty() => {
                    browser.status.set_label("No folders or supported media")
                }
                Ok(items) => {
                    let entries: Vec<_> =
                        items.into_iter().map(glib::BoxedAnyObject::new).collect();
                    browser.entries.splice(0, 0, &entries);
                    browser.status.set_visible(false);
                }
                Err(error) => browser
                    .status
                    .set_label(&format!("Could not read folder · {error}")),
            }
        });
        self.pending.replace(Some(task));
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.cancel();
    }
}

async fn read_folder(path: PathBuf) -> Result<Vec<Entry>, glib::Error> {
    use gio::{FileQueryInfoFlags, FileType};
    let directory = gio::File::for_path(&path);
    let list = directory
        .enumerate_children_future(
            "standard::name,standard::type",
            FileQueryInfoFlags::NONE,
            glib::Priority::DEFAULT,
        )
        .await?;
    let mut entries = Vec::new();
    loop {
        let batch = list.next_files_future(128, glib::Priority::DEFAULT).await?;
        if batch.is_empty() {
            break;
        }
        entries.extend(batch.into_iter().filter_map(|info| {
            let path = path.join(info.name());
            let folder = info.file_type() == FileType::Directory;
            (folder
                || info.file_type() == FileType::Regular
                    && pivra::discovery::candidate_kind(&path).is_some())
            .then_some(Entry { path, folder })
        }));
    }
    // Sort only the entries in this directory, off the GTK thread.
    gio::spawn_blocking(move || {
        entries.sort_unstable_by(|a, b| {
            b.folder
                .cmp(&a.folder)
                .then_with(|| pivra::natural::compare_paths(&a.path, &b.path))
        });
        entries
    })
    .await
    .map_err(|_| glib::Error::new(gio::IOErrorEnum::Failed, "Could not sort folder entries"))
}
