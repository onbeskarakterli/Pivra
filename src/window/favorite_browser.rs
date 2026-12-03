//! One-directory browsing for local and mounted favorite folders.
use adw::prelude::*;
use gtk::{gio, glib};
use std::{
    cell::RefCell,
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io,
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

const O_DIRECTORY: i32 = 0x10000;
const O_NOFOLLOW: i32 = 0x20000;
const O_NONBLOCK: i32 = 0x800;

#[derive(Clone)]
enum Entry {
    Parent,
    Folder(OsString),
    Media(OsString),
}

struct Root {
    path: PathBuf,
    directory: File,
    label: String,
}

#[derive(Clone)]
struct Location {
    root: Arc<Root>,
    trail: Vec<OsString>,
}

impl Location {
    fn start(path: &Path, label: String) -> io::Result<Self> {
        let path = path.canonicalize()?;
        let directory = open_child(&path, O_DIRECTORY)?;
        verify_path(&directory, &path)?;
        Ok(Self {
            root: Arc::new(Root {
                path,
                directory,
                label,
            }),
            trail: Vec::new(),
        })
    }

    fn directory(&self) -> io::Result<(PathBuf, File)> {
        let mut path = self.root.path.clone();
        let mut directory = self.root.directory.try_clone()?;
        verify_path(&directory, &path)?;
        for name in &self.trail {
            directory = open_child(&fd_path(&directory).join(name), O_DIRECTORY)?;
            path.push(name);
            verify_path(&directory, &path)?;
        }
        Ok((path, directory))
    }

    fn media(&self, name: &OsStr) -> io::Result<PathBuf> {
        let (path, directory) = self.directory()?;
        let candidate = open_child(&fd_path(&directory).join(name), O_NONBLOCK)?;
        let file = path.join(name);
        verify_path(&candidate, &file)?;
        if candidate.metadata()?.is_file() {
            Ok(file)
        } else {
            Err(io::Error::other(
                "The media entry is no longer a regular file",
            ))
        }
    }

    fn entries(&self, cancel: &gio::Cancellable) -> io::Result<Vec<Entry>> {
        let (path, directory) = self.directory()?;
        let mut entries = Vec::new();
        for entry in fs::read_dir(fd_path(&directory))? {
            if cancel.is_cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let entry = entry?;
            let kind = entry.file_type()?;
            let name = entry.file_name();
            if kind.is_dir() {
                entries.push((true, name));
            } else if kind.is_file() && pivra::discovery::candidate_kind(Path::new(&name)).is_some()
            {
                entries.push((false, name));
            }
        }
        verify_path(&directory, &path)?;
        entries.sort_unstable_by(|(dir_a, name_a), (dir_b, name_b)| {
            dir_b
                .cmp(dir_a)
                .then_with(|| pivra::natural::compare_paths(Path::new(name_a), Path::new(name_b)))
        });
        Ok(entries
            .into_iter()
            .map(|(folder, name)| {
                if folder {
                    Entry::Folder(name)
                } else {
                    Entry::Media(name)
                }
            })
            .collect())
    }
}

fn fd_path(file: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

fn open_child(path: &Path, flags: i32) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(flags | O_NOFOLLOW)
        .open(path)
}

fn verify_path(file: &File, expected: &Path) -> io::Result<()> {
    if fs::read_link(fd_path(file))? != expected {
        return Err(io::Error::other(
            "The folder or file moved. Reopen the favorite to browse it again.",
        ));
    }
    Ok(())
}

pub(super) struct Browser {
    window: glib::WeakRef<adw::ApplicationWindow>,
    stack: glib::WeakRef<gtk::Stack>,
    location: RefCell<Option<Location>>,
    pending: RefCell<Option<(gio::Cancellable, glib::JoinHandle<()>)>>,
    title: gtk::Label,
    status: gtk::Label,
    entries: gio::ListStore,
}

impl Browser {
    pub(super) fn new(window: &adw::ApplicationWindow, stack: &gtk::Stack) -> Rc<Self> {
        let title = gtk::Label::builder()
            .name("favorite-browser-title")
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .hexpand(true)
            .xalign(0.)
            .css_classes(["heading"])
            .build();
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
            let (glyph, name, description) = match &*entry {
                Entry::Parent => (
                    "go-up-symbolic",
                    std::borrow::Cow::Borrowed("..."),
                    Some("Go back"),
                ),
                Entry::Folder(name) => ("folder-symbolic", name.to_string_lossy(), None),
                Entry::Media(name) => {
                    let glyph = if pivra::discovery::candidate_kind(Path::new(name))
                        == Some(pivra::media::MediaKind::Video)
                    {
                        "video-x-generic-symbolic"
                    } else {
                        "image-x-generic-symbolic"
                    };
                    (glyph, name.to_string_lossy(), None)
                }
            };
            icon.set_icon_name(Some(glyph));
            let label = row.last_child().and_downcast::<gtk::Label>().unwrap();
            label.set_label(&name);
            label.set_tooltip_text(description.or(Some(&name)));
            item.set_accessible_description(description.unwrap_or_default());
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
        page.append(&title);
        page.append(&status);
        page.append(&scroll);
        stack.add_named(&page, Some("browse"));

        let browser = Rc::new(Self {
            window: window.downgrade(),
            stack: stack.downgrade(),
            location: RefCell::default(),
            pending: RefCell::default(),
            title,
            status,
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
            let entry = item.borrow::<Entry>().clone();
            let location = browser.location.borrow().clone();
            match (entry, location) {
                (Entry::Parent, Some(mut location)) if !location.trail.is_empty() => {
                    location.trail.pop();
                    browser.browse(location);
                }
                (Entry::Parent, _) => browser.reset(),
                (Entry::Folder(name), Some(mut location)) => {
                    location.trail.push(name);
                    browser.browse(location);
                }
                (Entry::Media(name), Some(location)) => browser.activate_media(location, name),
                _ => {}
            }
        });
        let weak = Rc::downgrade(&browser);
        stack.connect_unmap(move |_| {
            if let Some(browser) = weak.upgrade()
                && browser.cancel()
            {
                // A hidden or closed window should not keep an outstanding scan.
                browser.reset();
            }
        });
        browser
    }

    fn cancel(&self) -> bool {
        if let Some((cancel, job)) = self.pending.borrow_mut().take() {
            cancel.cancel();
            job.abort();
            true
        } else {
            false
        }
    }

    fn reset(&self) {
        self.cancel();
        self.location.take();
        self.entries.remove_all();
        if let Some(stack) = self.stack.upgrade() {
            stack.set_visible_child_name("favorites");
        }
    }

    pub(super) fn open(self: &Rc<Self>, path: PathBuf, label: String) {
        self.location.take();
        let title = label.clone();
        self.load(&title, move || Location::start(&path, label));
    }

    fn browse(self: &Rc<Self>, location: Location) {
        let label = location.trail.last().map_or_else(
            || location.root.label.clone(),
            |name| name.to_string_lossy().into_owned(),
        );
        self.location.replace(Some(location.clone()));
        self.load(&label, move || Ok(location));
    }

    fn load(
        self: &Rc<Self>,
        label: &str,
        locate: impl FnOnce() -> io::Result<Location> + Send + 'static,
    ) {
        self.cancel();
        if let Some(stack) = self.stack.upgrade() {
            stack.set_visible_child_name("browse");
        }
        self.title.set_label(label);
        self.title.set_tooltip_text(None);
        self.entries.remove_all();
        self.entries
            .append(&glib::BoxedAnyObject::new(Entry::Parent));
        self.status.set_label("Loading folder…");
        self.status.set_visible(true);

        self.run(
            move |cancel| {
                let location = locate()?;
                let entries = location.entries(cancel)?;
                Ok((location, entries))
            },
            |browser, (location, list)| {
                let path: PathBuf = location
                    .trail
                    .iter()
                    .fold(location.root.path.clone(), |path, name| path.join(name));
                browser
                    .title
                    .set_tooltip_text(Some(&path.to_string_lossy()));
                browser.location.replace(Some(location));
                if list.is_empty() {
                    browser.status.set_label("No folders or supported media");
                } else {
                    let entries: Vec<_> = list.into_iter().map(glib::BoxedAnyObject::new).collect();
                    browser.entries.splice(1, 0, &entries);
                    browser.status.set_visible(false);
                }
            },
        );
    }

    fn activate_media(self: &Rc<Self>, location: Location, name: OsString) {
        self.cancel();
        self.run(
            move |_| location.media(&name),
            |browser, path| {
                if let Some(window) = browser.window.upgrade() {
                    let uri = gio::File::for_path(path).uri().to_variant();
                    gio::prelude::ActionGroupExt::activate_action(&window, "open-file", Some(&uri));
                }
            },
        );
    }

    fn run<T: Send + 'static>(
        self: &Rc<Self>,
        work: impl FnOnce(&gio::Cancellable) -> io::Result<T> + Send + 'static,
        finish: impl FnOnce(&Browser, T) + 'static,
    ) {
        let cancel = gio::Cancellable::new();
        let worker_cancel = cancel.clone();
        let owner = Rc::downgrade(self);
        let task = glib::MainContext::default().spawn_local(async move {
            let result = gio::spawn_blocking(move || work(&worker_cancel)).await;
            let Some(browser) = owner.upgrade() else {
                return;
            };
            browser.pending.borrow_mut().take();
            match result {
                Ok(Ok(value)) => finish(&browser, value),
                Ok(Err(error)) => {
                    browser
                        .status
                        .set_label(&format!("Could not open folder or media · {error}"));
                    browser.status.set_visible(true);
                }
                Err(_) => {
                    browser.status.set_label("Could not open folder or media");
                    browser.status.set_visible(true);
                }
            }
        });
        self.pending.replace(Some((cancel, task)));
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn favorite_boundary_rejects_replaced_folders_and_media_links() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("Album")).unwrap();
        fs::write(outside.path().join("photo.png"), b"outside").unwrap();
        symlink(outside.path(), root.path().join("Link")).unwrap();
        symlink(
            outside.path().join("photo.png"),
            root.path().join("photo.png"),
        )
        .unwrap();
        let mut location = Location::start(root.path(), "Favorite".into()).unwrap();
        let list = location.entries(&gio::Cancellable::new()).unwrap();
        assert!(matches!(list.as_slice(), [Entry::Folder(name)] if name == "Album"));
        assert!(location.media(OsStr::new("photo.png")).is_err());
        location.trail.push("Album".into());
        assert!(location.directory().is_ok());
        fs::rename(root.path().join("Album"), root.path().join("Old")).unwrap();
        symlink(outside.path(), root.path().join("Album")).unwrap();
        assert!(location.directory().is_err());
    }
}
