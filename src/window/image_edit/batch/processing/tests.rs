use super::*;
use gtk::gdk_pixbuf::Pixbuf;
use std::fs;

fn options(operation: Operation) -> Options {
    Options {
        operation,
        format: Format::Png,
        collision: Collision::Skip,
    }
}

#[test]
fn dimensions_use_each_source_and_guard_the_existing_pixel_budget() {
    let fit = Resize::Fit(Size(100, 100));
    for (source, mode, expected) in [
        (Size(640, 320), fit, (100, 50)),
        (Size(320, 640), fit, (50, 100)),
        (Size(640, 320), Resize::Exact(Size(70, 90)), (70, 90)),
        (Size(640, 320), Resize::Percent(25.), (160, 80)),
    ] {
        let (_, Size(w, h)) = Operation::Resize(mode).result(source);
        assert_eq!((w, h), expected);
    }
    let (_, too_large) = Operation::Resize(Resize::Percent(3200.)).result(Size(800, 700));
    assert!(!too_large.valid());
    assert!(!Size(i32::MAX, i32::MAX).valid());
    assert!(!Size(0, 100).valid());
}

#[test]
fn unsupported_media_never_reaches_the_decoder() {
    let dir = tempfile::tempdir().unwrap();
    let cancel = gio::Cancellable::new();
    for filename in [
        "video.mp4",
        "unknown.txt",
        "animation.gif",
        "animation.apng",
    ] {
        assert_eq!(
            process(
                &dir.path().join(filename),
                dir.path(),
                options(Operation::Rotate(2)),
                None,
                &cancel
            )
            .unwrap(),
            Outcome::Unsupported
        );
    }
    assert_eq!(
        process(
            &dir.path().join("still.tiff"),
            dir.path(),
            options(Operation::Sanitize),
            None,
            &cancel
        )
        .unwrap(),
        Outcome::Unsupported
    );
    assert_eq!(
        options(Operation::Convert(65.)).output(Path::new("Fotoğraf.jpg")),
        Path::new("Fotoğraf-converted.png")
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

fn texture(image: &Pixbuf) -> gdk::Texture {
    let format = if image.has_alpha() {
        gdk::MemoryFormat::R8g8b8a8
    } else {
        gdk::MemoryFormat::R8g8b8
    };
    gdk::MemoryTexture::new(
        image.width(),
        image.height(),
        format,
        &image.read_pixel_bytes(),
        image.rowstride() as usize,
    )
    .upcast()
}

fn values(image: &Pixbuf) -> Vec<(u8, u8)> {
    let bytes = image.read_pixel_bytes();
    let stride = image.rowstride() as usize;
    let channels = image.n_channels() as usize;
    (0..image.height() as usize)
        .flat_map(|y| {
            let bytes = &bytes;
            (0..image.width() as usize).map(move |x| {
                let at = y * stride + x * channels;
                (bytes[at], if channels == 4 { bytes[at + 3] } else { 255 })
            })
        })
        .collect()
}

fn png_chunks(mut bytes: &[u8]) -> Vec<[u8; 4]> {
    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    bytes = &bytes[8..];
    let mut chunks = Vec::new();
    while !bytes.is_empty() {
        let size = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
        chunks.push(bytes[4..8].try_into().unwrap());
        bytes = &bytes[size + 12..];
    }
    assert_eq!(chunks.last(), Some(b"IEND"));
    chunks
}

fn jpeg_app_segments(mut bytes: &[u8]) -> Vec<u8> {
    assert!(bytes.starts_with(b"\xff\xd8"));
    bytes = &bytes[2..];
    let mut markers = Vec::new();
    while bytes[0] == 0xff && bytes[1] != 0xda {
        let marker = bytes[1];
        if (0xe0..=0xef).contains(&marker) || marker == 0xfe {
            markers.push(marker);
        }
        let length = usize::from(u16::from_be_bytes(bytes[2..4].try_into().unwrap()));
        bytes = &bytes[length + 2..];
    }
    markers
}

#[test]
fn controlled_outputs_preserve_pixels_strip_metadata_and_protect_files() {
    gtk::init().unwrap();
    let src = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let cancel = gio::Cancellable::new();
    let path = src.path().join("transparent.png");
    let source = Pixbuf::from_bytes(
        &glib::Bytes::from_static(&[
            70, 0, 0, 255, 110, 0, 0, 255, 150, 0, 0, 255, 175, 0, 0, 255, 205, 0, 0, 255, 235, 0,
            0, 128,
        ]),
        gtk::gdk_pixbuf::Colorspace::Rgb,
        true,
        8,
        3,
        2,
        12,
    );
    source
        .savev(&path, "png", &[("tEXt::Author", "Private Author")])
        .unwrap();
    let original = fs::read(&path).unwrap();
    assert!(png_chunks(&original).contains(b"tEXt"));
    let decoded = texture(&Pixbuf::from_file(&path).unwrap());
    let pixels = values(&source);
    let verify = |operation, dimensions, order: &[usize]| {
        let opts = options(operation);
        let target = out.path().join(opts.output(&path));
        assert_eq!(
            opts.publish(&decoded, &path, out.path(), None, &cancel)
                .unwrap(),
            Outcome::Written
        );
        let image = Pixbuf::from_file(&target).unwrap();
        assert_eq!((image.width(), image.height()), dimensions);
        if !order.is_empty() {
            assert_eq!(
                values(&image),
                order.iter().map(|&i| pixels[i]).collect::<Vec<_>>()
            );
        }
        fs::remove_file(target).unwrap();
    };
    verify(Operation::Resize(Resize::Fit(Size(6, 6))), (6, 4), &[]);
    verify(Operation::Resize(Resize::Exact(Size(3, 4))), (3, 4), &[]);
    verify(Operation::Rotate(1), (2, 3), &[3, 0, 4, 1, 5, 2]);
    verify(Operation::Rotate(3), (2, 3), &[2, 5, 1, 4, 0, 3]);
    verify(Operation::Rotate(2), (3, 2), &[5, 4, 3, 2, 1, 0]);
    verify(
        Operation::Flip(Transform::Horizontal),
        (3, 2),
        &[2, 1, 0, 5, 4, 3],
    );
    verify(
        Operation::Flip(Transform::Vertical),
        (3, 2),
        &[3, 4, 5, 0, 1, 2],
    );

    let sanitize = options(Operation::Sanitize);
    let png = out.path().join(sanitize.output(&path));
    assert_eq!(
        sanitize
            .publish(&decoded, &path, out.path(), None, &cancel)
            .unwrap(),
        Outcome::Written
    );
    let bytes = fs::read(&png).unwrap();
    assert!(png_chunks(&bytes).iter().all(|chunk| {
        matches!(
            chunk,
            b"IHDR" | b"IDAT" | b"IEND" | b"sRGB" | b"gAMA" | b"cHRM" | b"sBIT"
        )
    }));
    assert_eq!(values(&Pixbuf::from_file(&png).unwrap()), pixels);
    assert_eq!(
        sanitize
            .publish(&decoded, &path, out.path(), None, &cancel)
            .unwrap(),
        Outcome::Existing
    );
    assert_eq!(fs::read(png).unwrap(), bytes);

    let input = Path::new("tests/fixtures/images/orientation-6.jpg");
    let jpeg = fs::read(input).unwrap();
    assert!(jpeg_app_segments(&jpeg).contains(&0xe1));
    let trusted = Pixbuf::from_file(input)
        .unwrap()
        .apply_embedded_orientation()
        .unwrap();
    assert_eq!((trusted.width(), trusted.height()), (32, 64));
    let sanitized = Options {
        format: Format::Jpeg(96),
        ..sanitize
    };
    let decoded = texture(&trusted);
    assert_eq!(
        sanitized
            .publish(&decoded, input, out.path(), None, &cancel)
            .unwrap(),
        Outcome::Written
    );
    let output = out.path().join(sanitized.output(input));
    // The encoder may add standard JFIF/Adobe descriptors. Source APP1,
    // ICC APP2, IPTC APP13 and COM are excluded from the generated file.
    assert!(
        jpeg_app_segments(&fs::read(&output).unwrap())
            .into_iter()
            .all(|marker| matches!(marker, 0xe0 | 0xee))
    );
    let checked = Pixbuf::from_file(output).unwrap();
    assert_eq!((checked.width(), checked.height()), (32, 64));
    let oriented_png = sanitize.output(input);
    sanitize
        .publish(&decoded, input, out.path(), None, &cancel)
        .unwrap();
    assert_eq!(
        values(&Pixbuf::from_file(out.path().join(oriented_png)).unwrap()),
        values(&trusted)
    );

    cancel.cancel();
    assert!(
        options(Operation::Resize(Resize::Percent(50.)))
            .publish(&decoded, input, out.path(), None, &cancel)
            .is_err()
    );
    assert_eq!(fs::read_dir(out.path()).unwrap().count(), 3);
    assert_eq!(fs::read(path).unwrap(), original);
    assert_eq!(fs::read(input).unwrap(), jpeg);
}
