//! Shared native menus for operations on marked thumbnails.
use super::super::{
    ImageView,
    context_menu::{self, rows, submenu::Menus},
};
use super::batch;
use adw::prelude::*;
use gtk::{gdk, glib};
use std::rc::Rc;

fn count(window: &adw::ApplicationWindow) -> u64 {
    window
        .lookup_action("clear-thumbnail-selection")
        .and_then(|action| action.state())
        .and_then(|state| state.get::<(u64, u64)>())
        .map_or(0, |(_, count)| count)
}

fn populate(menu: &gtk::Popover, window: &adw::ApplicationWindow, menus: &Rc<Menus>) {
    let count = count(window);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let title = gtk::Label::builder()
        .label(if count == 1 {
            "1 item selected".into()
        } else {
            format!("{count} items selected")
        })
        .css_classes(["heading"])
        .xalign(0.)
        .margin_start(8)
        .margin_end(8)
        .margin_top(4)
        .margin_bottom(4)
        .build();
    content.append(&title);
    let separator = || content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    let enabled = |name| {
        window
            .lookup_action(name)
            .is_some_and(|action| action.is_enabled())
    };
    let add = |title, name| {
        let row = rows::action(window, menus, title, name, None, true);
        if name == "trash-selected" {
            row.add_css_class("destructive-action");
        }
        content.append(&row);
    };
    separator();
    let compare = super::super::compare_view::SELECTED;
    if count == 2
        && let Some(action) = window.lookup_action(compare)
    {
        let row = rows::action(window, menus, "Compare Images", compare, None, true);
        action
            .bind_property("enabled", &row, "visible")
            .sync_create()
            .build();
        content.append(&row);
    }
    if append_batch(&content, window, menus) {
        separator();
    }
    for (title, name) in [
        ("Copy To…", "copy-to"),
        ("Move To…", "move-to"),
        ("Copy Files", "copy-files"),
        ("Copy Paths", super::super::clipboard::PATHS),
    ] {
        if enabled(name) {
            add(title, name);
        }
    }
    if enabled("trash-selected") {
        separator();
        add("Move to Trash", "trash-selected");
    }
    separator();
    add("Select All", "select-all-thumbnails");
    if enabled("clear-thumbnail-selection") {
        add("Clear Selection", "clear-thumbnail-selection");
    }
    // Give native popup placement a scrollable minimum on short viewports.
    // A tall unscrollable menu is dismissed by GTK if the compositor can
    // allocate neither its full height above nor below the anchor.
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_width(true)
        .propagate_natural_height(true)
        .child(&content)
        .build();
    menu.set_child(Some(&scroll));
}

/// Add the same enabled operations to each entry point for marked media.
pub(in super::super) fn append_batch(
    content: &gtk::Box,
    window: &adw::ApplicationWindow,
    menus: &Rc<Menus>,
) -> bool {
    let enabled = |name| {
        window
            .lookup_action(name)
            .is_some_and(|action| action.is_enabled())
    };
    let can_batch = [
        batch::ACTION,
        batch::RESIZE,
        batch::ROTATE,
        batch::FLIP,
        "batch-rename",
        batch::SANITIZE,
    ]
    .into_iter()
    .any(enabled);
    if can_batch {
        context_menu::append_scoped_cascade(content, menus, "Batch", "batch", |choices, scope| {
            let row = |title, name| {
                if enabled(name) {
                    choices.append(&rows::action(window, scope, title, name, None, true));
                }
            };
            row("Convert…", batch::ACTION);
            row("Resize…", batch::RESIZE);
            for (title, id, action, options) in [
                ("Rotate", "batch-rotate", batch::ROTATE, batch::ROTATIONS),
                ("Flip", "batch-flip", batch::FLIP, batch::FLIPS),
            ] {
                if enabled(action) {
                    context_menu::add_submenu(
                        choices,
                        window,
                        scope,
                        title,
                        id,
                        action,
                        options.iter().copied(),
                    );
                }
            }
            row("Rename…", "batch-rename");
            row("Remove Metadata…", batch::SANITIZE);
        });
    }
    can_batch
}

fn populate_single(
    menu: &gtk::Popover,
    window: &adw::ApplicationWindow,
    menus: &Rc<Menus>,
    path: &std::path::Path,
) {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let uri = gtk::gio::File::for_path(path).uri();
    for (label, action) in [
        ("Open", "select-thumbnail-media"),
        ("Show in Files", "show-thumbnail-in-files"),
        ("Copy File Path", "copy-thumbnail-path"),
        ("Copy File", "copy-thumbnail-file"),
        ("Move to Trash", "trash-thumbnail"),
    ] {
        let row = rows::action(window, menus, label, action, Some(&uri), true);
        row.set_widget_name(&format!("context-action-{action}"));
        if action == "trash-thumbnail" {
            content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            row.add_css_class("destructive-action");
        }
        content.append(&row);
    }
    menu.set_child(Some(&content));
}

fn create_menu(window: &adw::ApplicationWindow, name: &str) -> (gtk::Popover, Rc<Menus>) {
    let menu = gtk::Popover::builder()
        .has_arrow(false)
        .position(gtk::PositionType::Top)
        .visible(false)
        .accessible_role(gtk::AccessibleRole::Menu)
        .build();
    menu.set_widget_name(name);
    menu.add_css_class("menu");
    let menus = context_menu::submenu::Menus::new(&menu, window);
    let state = Rc::downgrade(&menus);
    if let Some(clear) = window.lookup_action("clear-thumbnail-selection") {
        clear.connect_notify_local(Some("state"), move |_, _| {
            if let Some(state) = state.upgrade() {
                state.close();
            }
        });
    }
    (menu, menus)
}

pub(super) fn install(window: &adw::ApplicationWindow, view: &ImageView) {
    if let Some(button) = view.thumbnail_selection_button().upgrade() {
        let (menu, state) = create_menu(window, "thumbnail-selection-actions-menu");
        let popup = menu.downgrade();
        let owner = window.downgrade();
        button.set_create_popup_func(move |_| {
            if let (Some(popup), Some(window)) = (popup.upgrade(), owner.upgrade()) {
                populate(&popup, &window, &state);
            }
        });
        button.set_direction(gtk::ArrowType::Up);
        button.set_popover(Some(&menu));
        view.watch_thumbnail_popup(&menu);
    }
    let strip = view.thumbnail_widget();
    let (menu, state) = create_menu(window, "thumbnail-selection-menu");
    menu.set_parent(strip);
    view.watch_thumbnail_popup(&menu);
    if let Some(media) = window.lookup_action("context-media") {
        let view = view.clone();
        media.connect_notify_local(Some("state"), move |_, _| view.dismiss_thumbnail_popups());
    }
    let handle = {
        let menu = menu.downgrade();
        let owner = window.downgrade();
        let state = Rc::downgrade(&state);
        let view = view.clone();
        move |gesture: Option<&gtk::GestureClick>, x: f64, y: f64| {
            let (Some(menu), Some(window), Some(state)) =
                (menu.upgrade(), owner.upgrade(), state.upgrade())
            else {
                return false;
            };
            if menu.is_mapped() {
                return true;
            }
            let Some((path, marked)) = view.thumbnail_menu_target(x, y, gesture.is_none()) else {
                return false;
            };
            if marked && count(&window) >= 2 {
                populate(&menu, &window, &state);
            } else {
                populate_single(&menu, &window, &state, &path);
            }
            menu.set_pointing_to(Some(&gdk::Rectangle::new(
                x.round() as i32,
                y.round() as i32,
                1,
                1,
            )));
            if let Some(gesture) = gesture {
                gesture.set_state(gtk::EventSequenceState::Claimed);
            }
            menu.popup();
            true
        }
    };
    let click = gtk::GestureClick::new();
    click.set_button(3);
    click.set_propagation_phase(gtk::PropagationPhase::Capture);
    let pointer = handle.clone();
    click.connect_pressed(move |gesture, _, x, y| {
        pointer(Some(gesture), x, y);
    });
    strip.add_controller(click);
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let strip_ref = strip.downgrade();
    keys.connect_key_pressed(move |_, key, _, modifiers| {
        if (key == gdk::Key::Menu
            || key == gdk::Key::F10 && modifiers == gdk::ModifierType::SHIFT_MASK)
            && let Some(strip) = strip_ref.upgrade()
        {
            let center = strip
                .root()
                .and_then(|root| root.focus())
                .and_then(|child| child.compute_bounds(&strip))
                .map_or((f64::from(strip.width()) / 2., 0.), |bounds| {
                    (
                        f64::from(bounds.x() + bounds.width() * 0.5),
                        f64::from(bounds.y() + bounds.height() * 0.5),
                    )
                });
            if handle(None, center.0, center.1) {
                return glib::Propagation::Stop;
            }
        }
        glib::Propagation::Proceed
    });
    strip.add_controller(keys);
    strip.connect_unmap(move |_| state.close());
}
