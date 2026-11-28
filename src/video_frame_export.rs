//! On-demand export from the current video presentation, independent of playback.

use crate::image_view::ImageView;
use adw::prelude::*;
use gtk::{gdk, gdk_pixbuf, gio, glib};
use std::{
    cell::RefCell,
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io,
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
};

pub(super) const ACTION: &str = "save-video-frame";
const NO_VIDEO: &str = "No video stream is available";
const MAX_EDGE: i32 = 8192;
const MAX_PIXELS: i64 = 8192 * 4320;
const MAX_CAPTURES: usize = 2;
static CAPTURES: [AtomicBool; MAX_CAPTURES] = [const { AtomicBool::new(false) }; MAX_CAPTURES];

struct Export {
    action: gio::SimpleAction,
    window: glib::WeakRef<adw::ApplicationWindow>,
    picture: glib::WeakRef<gtk::Picture>,
    stream: RefCell<Option<(gtk::MediaFile, Vec<glib::SignalHandlerId>)>>,
    notify: Box<dyn Fn(&str)>,
}

impl Export {
    fn unavailable(&self, media: Option<&gtk::MediaFile>) -> Option<&'static str> {
        let Some(media) = media else {
            return Some(NO_VIDEO);
        };
        if !supported_backend(media.type_().name()) {
            return Some("The current video backend does not support frame export");
        }
        if !self
            .picture
            .upgrade()
            .is_some_and(|picture| picture.is_mapped())
        {
            return Some("The video is not visible");
        }
        if !self
            .window
            .upgrade()
            .is_some_and(|window| window.renderer().is_some())
        {
            return Some("The video renderer is unavailable");
        }
        if media.error().is_some() {
            return Some("The video stream reported an error");
        }
        let (width, height) = (media.intrinsic_width(), media.intrinsic_height());
        if !media.is_prepared() || !media.has_video() || width <= 0 || height <= 0 {
            return Some("Waiting for a video frame");
        }
        if !supported_size(width, height) {
            return Some("The video frame exceeds the export size limit");
        }
        None
    }

    fn refresh(&self) {
        let stream = self.stream.borrow();
        let media = stream.as_ref().map(|(media, _)| media);
        let reason = self.unavailable(media);
        let state = reason.unwrap_or_default().to_variant();
        if self.action.state().as_ref() != Some(&state) {
            if std::env::var_os("PIVRA_TRACE_VIDEO").is_some() {
                let backend = media.map_or("none", |media| media.type_().name());
                eprintln!(
                    "PIVRA_VIDEO_FRAME_EXPORT backend={backend} status={}",
                    reason.unwrap_or("ready")
                );
            }
            self.action.set_state(&state);
        }
        self.action.set_enabled(reason.is_none());
    }

    fn bind(self: &Rc<Self>, media: Option<gtk::MediaFile>) {
        if let Some((previous, handlers)) = self.stream.borrow_mut().take() {
            for id in handlers {
                previous.disconnect(id);
            }
        }
        if let Some(media) = media {
            let mut handlers = Vec::new();
            for property in ["prepared", "has-video", "error"] {
                let weak = Rc::downgrade(self);
                handlers.push(media.connect_notify_local(Some(property), move |_, _| {
                    if let Some(export) = weak.upgrade() {
                        export.refresh();
                    }
                }));
            }
            let weak = Rc::downgrade(self);
            handlers.push(media.connect_invalidate_size(move |_| {
                if let Some(export) = weak.upgrade() {
                    export.refresh();
                }
            }));
            self.stream.replace(Some((media, handlers)));
        }
        self.refresh();
    }

    fn failure(&self, error: &str) {
        (self.notify)(&format!("Could not save video frame: {error}"));
    }
}

// A slot covers the on-demand download as well as the worker-owned pixels.
struct CaptureSlot<'a>(&'a AtomicBool);

impl<'a> CaptureSlot<'a> {
    fn acquire(slots: &'a [AtomicBool]) -> Option<Self> {
        slots
            .iter()
            .find(|slot| {
                slot.compare_exchange(false, true, Ordering::Relaxed, Ordering::Relaxed)
                    .is_ok()
            })
            .map(Self)
    }
}

impl Drop for CaptureSlot<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

pub(super) fn install(
    window: &adw::ApplicationWindow,
    view: &ImageView,
    selected_video: impl Fn() -> Option<PathBuf> + 'static,
    notify: impl Fn(&str) + 'static,
) {
    let action = gio::SimpleAction::new_stateful(ACTION, None, &NO_VIDEO.to_variant());
    action.set_enabled(false);
    let export = Rc::new(Export {
        action: action.clone(),
        window: window.downgrade(),
        picture: view.video_widget().downgrade(),
        stream: RefCell::new(None),
        notify: Box::new(notify),
    });
    // The picture becomes visible after ImageView attaches its stream and is
    // hidden before the stream is retired, including automatic stock fallback.
    let observer = Rc::downgrade(&export);
    view.on_video_visibility(move |media| {
        if let Some(export) = observer.upgrade() {
            export.bind(media);
        }
    });
    let observer = Rc::downgrade(&export);
    view.video_widget().connect_map(move |_| {
        if let Some(export) = observer.upgrade() {
            export.refresh();
        }
    });
    let observer = Rc::downgrade(&export);
    view.video_widget().connect_unmap(move |_| {
        if let Some(export) = observer.upgrade() {
            export.refresh();
        }
    });
    let closing = export.clone();
    window.connect_destroy(move |_| {
        closing.bind(None);
    });
    let weak = Rc::downgrade(&export);
    let view = view.clone();
    action.connect_activate(move |_, _| {
        let (Some(export), Some(path)) = (weak.upgrade(), selected_video()) else {
            return;
        };
        let Some(window) = export.window.upgrade().filter(|w| w.is_visible()) else {
            return;
        };
        if !export.action.is_enabled() {
            return;
        }
        let Some(slot) = CaptureSlot::acquire(&CAPTURES) else {
            export.failure("the frame capture queue is full");
            return;
        };
        let timestamp = view.current_video().map_or(0, |media| media.timestamp());
        let pixels = match view.capture_frame(&path).and_then(Pixels::from_texture) {
            Ok(pixels) => pixels,
            Err(error) => {
                export.failure(&error);
                return;
            }
        };
        let hold = window.application().map(|app| app.hold());
        let observer = Rc::downgrade(&export);
        let job = gio::spawn_blocking(move || {
            let _slot = slot;
            write_frame(&path, timestamp, pixels)
        });
        glib::MainContext::default().spawn_local(async move {
            // A captured frame may finish after navigation or the last window
            // closes. The writer owns CPU pixels and holds no GTK or GL object.
            let _hold = hold;
            let result = job
                .await
                .map_err(|_| io::Error::other("file worker failed"))
                .and_then(|result| result);
            let target = observer.upgrade().filter(|export| {
                export
                    .window
                    .upgrade()
                    .is_some_and(|window| window.is_visible())
            });
            match (target, result) {
                (Some(export), Ok(())) => (export.notify)("Video frame saved"),
                (Some(export), Err(error)) => export.failure(&error.to_string()),
                (None, Err(error)) => eprintln!("Pivra: could not save video frame: {error}"),
                (None, Ok(())) => {}
            }
        });
    });
    window.add_action(&action);
}

fn suggested_name(source: &Path, timestamp: i64) -> String {
    let stem: String = source
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .chars()
        .take(48)
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let stem = stem.trim_matches(|c: char| c == '.' || c.is_whitespace());
    let stem = if stem.is_empty() { "video" } else { stem };
    let ms = timestamp.max(0) / 1000;
    format!(
        "{stem}_{:02}-{:02}-{:02}-{:03}.png",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

fn supported_backend(name: &str) -> bool {
    // GTK uses a distinct GType for its built-in GStreamer backend. Both GTK
    // variants provide the same live paintable used by the custom GPU adapter.
    matches!(
        name,
        "GtkGstMediaFile" | "GtkGstMediaFileBuiltin" | "PivraGpuMediaFile"
    )
}

fn supported_size(width: i32, height: i32) -> bool {
    (1..=MAX_EDGE).contains(&width)
        && (1..=MAX_EDGE).contains(&height)
        && i64::from(width) * i64::from(height) <= MAX_PIXELS
}

struct Pixels {
    bytes: glib::Bytes,
    width: i32,
    height: i32,
    stride: i32,
}

impl Pixels {
    fn from_texture(texture: gdk::Texture) -> Result<Self, String> {
        let (width, height) = (texture.width(), texture.height());
        if !supported_size(width, height) {
            return Err("unsupported frame size".into());
        }
        // Read back from the renderer's output once. The writer retains only
        // sRGB pixels, never a live video or GL/DMA-BUF texture.
        let mut download = gdk::TextureDownloader::new(&texture);
        download.set_format(gdk::MemoryFormat::R8g8b8);
        download.set_color_state(&gdk::ColorState::srgb());
        let (bytes, stride) = download.download_bytes();
        let row = width as usize * 3;
        let size = stride
            .checked_mul(height as usize - 1)
            .and_then(|n| n.checked_add(row));
        if stride < row || size.is_none_or(|n| n > bytes.len()) || stride > i32::MAX as usize {
            return Err("could not read the rendered frame".into());
        }
        Ok(Self {
            bytes,
            width,
            height,
            stride: stride as i32,
        })
    }

    fn encode_png(self, file: File) -> io::Result<()> {
        let pixbuf = gdk_pixbuf::Pixbuf::from_bytes(
            &self.bytes,
            gdk_pixbuf::Colorspace::Rgb,
            false,
            8,
            self.width,
            self.height,
            self.stride,
        );
        let stream = gio::UnixOutputStream::take_fd(file.into());
        pixbuf
            .save_to_streamv(&stream, "png", &[], gio::Cancellable::NONE)
            .map_err(io::Error::other)?;
        stream
            .close(gio::Cancellable::NONE)
            .map_err(io::Error::other)
    }
}

fn write_frame(source: &Path, timestamp: i64, pixels: Pixels) -> io::Result<()> {
    let parent = source
        .parent()
        .ok_or_else(|| io::Error::other("missing video folder"))?;
    let directory = File::open(parent)?;
    let held = directory.metadata()?;
    let parent_fd = PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd()));
    let name = suggested_name(source, timestamp);
    let stem = name.strip_suffix(".png").expect("PNG output filename");
    let temporary = Temporary(
        glib::mkdtemp(parent_fd.join(".pivra-frame-XXXXXX"))
            .ok_or_else(io::Error::last_os_error)?,
    );
    let output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(temporary.path())?;
    pixels.encode_png(output)?;

    let staged = File::open(&temporary.0)?;
    for number in 1..=u32::MAX {
        let now = fs::metadata(parent)?;
        if (held.dev(), held.ino()) != (now.dev(), now.ino()) {
            return Err(io::Error::other("the video folder changed"));
        }
        let numbered;
        let target = if number == 1 {
            &name
        } else {
            numbered = format!("{stem}_{number}.png");
            &numbered
        };
        match pivra::rename::move_no_replace(
            &staged,
            OsStr::new("frame"),
            &directory,
            OsStr::new(target),
        ) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no available PNG filename",
    ))
}

struct Temporary(PathBuf);

impl Temporary {
    fn path(&self) -> PathBuf {
        self.0.join("frame")
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.path());
        let _ = fs::remove_dir(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn red_frame() -> Pixels {
        Pixels {
            bytes: glib::Bytes::from_owned([242, 12, 17].repeat(192 * 96)),
            width: 192,
            height: 96,
            stride: 192 * 3,
        }
    }

    #[test]
    fn accepts_builtin_and_module_gstreamer_frame_sources() {
        for name in [
            "GtkGstMediaFileBuiltin",
            "GtkGstMediaFile",
            "PivraGpuMediaFile",
        ] {
            assert!(supported_backend(name), "{name}");
        }
        assert!(!supported_backend("GtkNoMediaFile"));
    }

    #[test]
    fn safe_suggested_name_and_frame_budget() {
        assert_eq!(
            suggested_name(Path::new("/media/video.mp4"), 84_350_000),
            "video_00-01-24-350.png"
        );
        assert_eq!(
            suggested_name(Path::new("odd\nname.mp4"), -1),
            "odd_name_00-00-00-000.png"
        );
        assert!(suggested_name(Path::new(&"📽".repeat(100)), 0).len() < 255);
        assert!(supported_size(7680, 4320) && supported_size(4320, 7680));
        assert!(!supported_size(8192, 8192) && !supported_size(0, 144));
    }

    #[test]
    fn capture_slots_are_bounded_and_released() {
        let slots = [const { AtomicBool::new(false) }; MAX_CAPTURES];
        let first = CaptureSlot::acquire(&slots).unwrap();
        let second = CaptureSlot::acquire(&slots).unwrap();
        assert!(CaptureSlot::acquire(&slots).is_none());
        drop(first);
        assert!(CaptureSlot::acquire(&slots).is_some());
        drop(second);
        assert!(slots.iter().all(|slot| !slot.load(Ordering::Relaxed)));
    }

    #[test]
    fn concurrent_pngs_keep_existing_files_and_both_captured_frames() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.mp4");
        let timestamp = 350_000;
        let first = dir.path().join(suggested_name(&source, timestamp));
        fs::write(&first, b"already exported").unwrap();
        let blue = Pixels {
            bytes: glib::Bytes::from_owned([11, 20, 241].repeat(192 * 96)),
            ..red_frame()
        };
        std::thread::scope(|scope| {
            let red = scope.spawn(|| write_frame(&source, timestamp, red_frame()));
            let blue = scope.spawn(|| write_frame(&source, timestamp, blue));
            red.join().unwrap().unwrap();
            blue.join().unwrap().unwrap();
        });
        assert_eq!(fs::read(first).unwrap(), b"already exported");
        let mut colors = Vec::new();
        for suffix in [2, 3] {
            let path = dir.path().join(format!("source_00-00-00-350_{suffix}.png"));
            assert!(fs::read(&path).unwrap().starts_with(b"\x89PNG\r\n\x1a\n"));
            let image = gdk_pixbuf::Pixbuf::from_file(path).unwrap();
            assert_eq!((image.width(), image.height()), (192, 96));
            colors.push(image.read_pixel_bytes().as_ref()[0..3].to_vec());
        }
        colors.sort();
        assert_eq!(colors, [vec![11, 20, 241], vec![242, 12, 17]]);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[test]
    fn missing_or_unusable_video_directory_never_redirects_output() {
        let dir = tempfile::tempdir().unwrap();
        let regular = dir.path().join("not-a-folder");
        fs::write(&regular, b"keep").unwrap();
        for parent in [regular.clone(), dir.path().join("missing")] {
            assert!(write_frame(&parent.join("source.mp4"), 0, red_frame()).is_err());
        }
        assert_eq!(fs::read(&regular).unwrap(), b"keep");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
