//! Bounded private text storage for local viewer preferences.

use gtk::{gio, glib, prelude::*};
use std::io::Read;

pub(super) fn read(file: &str, max_bytes: u64) -> Option<String> {
    let path = glib::user_config_dir().join("pivra").join(file);
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(max_bytes + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= max_bytes).then_some(text)
}

pub(super) fn save(file: &str, text: &str) {
    let directory = glib::user_config_dir().join("pivra");
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        std::fs::create_dir_all(&directory)?;
        gio::File::for_path(directory.join(file)).replace_contents(
            text.as_bytes(),
            None,
            false,
            gio::FileCreateFlags::PRIVATE | gio::FileCreateFlags::REPLACE_DESTINATION,
            gio::Cancellable::NONE,
        )?;
        Ok(())
    })();
    if let Err(error) = result {
        eprintln!("Pivra: could not save {file}: {error}");
    }
}

pub(super) fn local_uri(uri: &str) -> bool {
    uri.starts_with("file://")
        && uri.len() <= 4096
        && !uri.contains(['\n', '\r', '\t'])
        && gio::File::for_uri(uri)
            .path()
            .is_some_and(|path| path.is_absolute())
}
