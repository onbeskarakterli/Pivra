//! Native logical-pixel presentation without changing Picture's minimum size.
use gtk::{gdk, glib, prelude::*, subclass::prelude::*};
use pivra::image_edit::Edit;
use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::Rc,
};
mod imp {
    use super::*;
    #[derive(Default)]
    pub struct ActualPaintable {
        pub texture: RefCell<Option<gdk::Texture>>,
        pub media: OnceCell<gdk::Paintable>,
        pub transform: OnceCell<Rc<RefCell<pivra::viewing::Transform>>>,
        pub edit: Cell<Edit>,
        pub mode: std::cell::Cell<pivra::viewing::ViewMode>,
        pub filter: OnceCell<Rc<Cell<pivra::viewing::Resampling>>>,
    }
    #[glib::object_subclass]
    impl ObjectSubclass for ActualPaintable {
        const NAME: &'static str = "PivraActualPaintable";
        type Type = super::ActualPaintable;
        type Interfaces = (gdk::Paintable,);
    }
    impl ObjectImpl for ActualPaintable {}
    impl gdk::subclass::prelude::PaintableImpl for ActualPaintable {
        fn intrinsic_width(&self) -> i32 {
            self.texture.borrow().as_ref().map_or_else(
                || self.media.get().map_or(0, |m| m.intrinsic_width()),
                |t| self.edit.get().size((t.width(), t.height())).0,
            )
        }
        fn intrinsic_height(&self) -> i32 {
            self.texture.borrow().as_ref().map_or_else(
                || self.media.get().map_or(0, |m| m.intrinsic_height()),
                |t| self.edit.get().size((t.width(), t.height())).1,
            )
        }
        fn snapshot(&self, snapshot: &gdk::Snapshot, width: f64, height: f64) {
            let image = if let Some(texture) = self.texture.borrow().as_ref() {
                {
                    let (w, h) = self.edit.get().size((texture.width(), texture.height()));
                    (f64::from(w), f64::from(h))
                }
            } else if let Some(media) = self.media.get() {
                (
                    media.intrinsic_width() as f64,
                    media.intrinsic_height() as f64,
                )
            } else {
                return;
            };
            let geometry = if let Some(transform) = self.transform.get() {
                transform
                    .borrow_mut()
                    .geometry(image, (width, height), self.mode.get())
            } else {
                self.mode.get().geometry(image, (width, height))
            };
            let Some(g) = geometry else {
                return;
            };
            let snapshot = snapshot
                .downcast_ref::<gtk::Snapshot>()
                .expect("GTK snapshot");
            snapshot.push_clip(&gtk::graphene::Rect::new(
                0.,
                0.,
                width as f32,
                height as f32,
            ));
            let filter = self
                .filter
                .get()
                .map_or(pivra::viewing::Resampling::default(), |f| f.get());
            if let Some(texture) = self.texture.borrow().as_ref() {
                super::draw_texture(snapshot, texture, self.edit.get(), g, filter);
            } else if let Some(media) = self.media.get() {
                snapshot.save();
                snapshot.translate(&gtk::graphene::Point::new(g.x as f32, g.y as f32));
                snapshot.scale((g.width / image.0) as f32, (g.height / image.1) as f32);
                media.snapshot(snapshot, image.0, image.1);
                snapshot.restore();
            }
            snapshot.pop();
        }
    }
}
fn draw_texture(
    snapshot: &gtk::Snapshot,
    texture: &gdk::Texture,
    edit: Edit,
    geometry: pivra::viewing::Geometry,
    filter: pivra::viewing::Resampling,
) {
    let filter = match filter {
        pivra::viewing::Resampling::Smooth => gtk::gsk::ScalingFilter::Linear,
        pivra::viewing::Resampling::Nearest => gtk::gsk::ScalingFilter::Nearest,
    };
    let g = geometry;
    if edit == Edit::default() {
        snapshot.append_scaled_texture(
            texture,
            filter,
            &gtk::graphene::Rect::new(g.x as f32, g.y as f32, g.width as f32, g.height as f32),
        );
        return;
    }
    let (width, height) = (texture.width() as f32, texture.height() as f32);
    let oriented = edit.oriented_size((texture.width(), texture.height()));
    let bounds = edit
        .crop
        .unwrap_or_else(|| pivra::image_edit::Crop::full(oriented));
    snapshot.push_clip(&gtk::graphene::Rect::new(
        g.x as f32,
        g.y as f32,
        g.width as f32,
        g.height as f32,
    ));
    snapshot.save();
    snapshot.translate(&gtk::graphene::Point::new(g.x as f32, g.y as f32));
    snapshot.scale(
        g.width as f32 / bounds.width as f32,
        g.height as f32 / bounds.height as f32,
    );
    snapshot.translate(&gtk::graphene::Point::new(
        -bounds.x as f32,
        -bounds.y as f32,
    ));
    if edit.mirror {
        snapshot.translate(&gtk::graphene::Point::new(oriented.0 as f32, 0.));
        snapshot.scale(-1., 1.);
    }
    let (x, y) = match edit.turns {
        1 => (height, 0.),
        2 => (width, height),
        3 => (0., width),
        _ => (0., 0.),
    };
    snapshot.translate(&gtk::graphene::Point::new(x, y));
    snapshot.rotate(f32::from(edit.turns) * 90.);
    snapshot.append_scaled_texture(
        texture,
        filter,
        &gtk::graphene::Rect::new(0., 0., width, height),
    );
    snapshot.restore();
    snapshot.pop();
}

pub(super) fn displayed_edit(picture: &gtk::Picture, texture: &gdk::Texture) -> Edit {
    picture
        .paintable()
        .and_downcast::<ActualPaintable>()
        .filter(|paintable| paintable.has_texture(texture))
        .map_or_else(Edit::default, |paintable| paintable.edit())
}

pub(super) fn displayed_size(picture: &gtk::Picture, texture: &gdk::Texture) -> (f64, f64) {
    let (w, h) = displayed_edit(picture, texture).size((texture.width(), texture.height()));
    (f64::from(w), f64::from(h))
}

glib::wrapper! { pub struct ActualPaintable(ObjectSubclass<imp::ActualPaintable>) @implements gdk::Paintable; }
impl ActualPaintable {
    pub fn video(
        media: &gtk::MediaFile,
        transform: Rc<RefCell<pivra::viewing::Transform>>,
        mode: pivra::viewing::ViewMode,
    ) -> Self {
        let object: Self = glib::Object::new();
        object
            .imp()
            .media
            .set(media.clone().upcast())
            .expect("new media paintable");
        object
            .imp()
            .transform
            .set(transform)
            .expect("new transform");
        object.imp().mode.set(mode);
        let weak = object.downgrade();
        media.connect_invalidate_contents(move |_| {
            if let Some(paintable) = weak.upgrade() {
                paintable.invalidate_contents();
            }
        });
        let weak = object.downgrade();
        media.connect_invalidate_size(move |_| {
            if let Some(paintable) = weak.upgrade() {
                paintable.invalidate_size();
            }
        });
        object
    }
    /// Replace an animation frame without replacing the paintable or its zoom state.
    pub fn update_texture(&self, texture: &gdk::Texture) {
        let old_size = self
            .imp()
            .texture
            .borrow()
            .as_ref()
            .map(|old| (old.width(), old.height()));
        self.imp().texture.replace(Some(texture.clone()));
        if old_size != Some((texture.width(), texture.height())) {
            self.invalidate_size();
        }
        self.invalidate_contents();
    }
    pub fn set_mode(&self, mode: pivra::viewing::ViewMode) {
        self.imp().mode.set(mode);
    }
    pub fn has_texture(&self, texture: &gdk::Texture) -> bool {
        self.imp()
            .texture
            .borrow()
            .as_ref()
            .is_some_and(|current| current == texture)
    }
    pub fn has_transform(&self, transform: &Rc<RefCell<pivra::viewing::Transform>>) -> bool {
        self.imp()
            .transform
            .get()
            .is_some_and(|current| Rc::ptr_eq(current, transform))
    }
    pub fn transformed(
        texture: &gdk::Texture,
        transform: Rc<RefCell<pivra::viewing::Transform>>,
        mode: pivra::viewing::ViewMode,
        filter: Rc<Cell<pivra::viewing::Resampling>>,
    ) -> Self {
        let object = Self::new(texture);
        object
            .imp()
            .transform
            .set(transform)
            .expect("new transform");
        object.imp().mode.set(mode);
        object.imp().filter.set(filter).expect("new filter");
        object
    }
    pub(super) fn edit(&self) -> Edit {
        self.imp().edit.get()
    }

    pub(super) fn set_edit(&self, edit: Edit) {
        if self.imp().edit.replace(edit) != edit {
            self.invalidate_size();
            self.invalidate_contents();
        }
    }

    pub(super) fn preview(texture: &gdk::Texture, edit: Edit) -> Self {
        let object = Self::new(texture);
        object.imp().edit.set(edit);
        object.imp().mode.set(pivra::viewing::ViewMode::Fit);
        object
    }

    pub fn new(texture: &gdk::Texture) -> Self {
        let object: Self = glib::Object::new();
        object.imp().texture.replace(Some(texture.clone()));
        object.imp().mode.set(pivra::viewing::ViewMode::Actual);
        object
    }
}
