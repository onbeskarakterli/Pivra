//! Locale-aware display name ordering for local media and favorite folders.

use gtk::glib::{self, FilenameCollationKey};
use std::{cmp::Ordering, ffi::OsString, path::Path};

fn display_key(path: &Path) -> (bool, FilenameCollationKey) {
    let name = glib::filename_display_name(Path::new(path.file_name().unwrap_or(path.as_os_str())));
    // Nautilus groups dotfiles and backup names starting with '#' last.
    (
        name.starts_with(['.', '#']),
        FilenameCollationKey::from(name),
    )
}

/// Build once per entry for catalog sorts. Keep exact path bytes as the final tie-breaker.
pub fn sort_key(path: &Path) -> (bool, FilenameCollationKey, OsString) {
    let (sort_last, key) = display_key(path);
    (sort_last, key, path.as_os_str().to_owned())
}

pub fn compare_paths(left: &Path, right: &Path) -> Ordering {
    display_key(left)
        .cmp(&display_key(right))
        .then(left.as_os_str().cmp(right.as_os_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};

    fn sorted(names: &[&str]) -> Vec<String> {
        let mut names: Vec<_> = names.iter().map(|s| s.to_string()).collect();
        names.sort_by(|a, b| compare_paths(Path::new(a), Path::new(b)));
        names
    }

    #[test]
    fn numbers_mixed_extensions_and_multiple_numeric_blocks() {
        assert_eq!(
            sorted(&["foto10.jpg", "foto2.mp4", "foto1.png"]),
            ["foto1.png", "foto2.mp4", "foto10.jpg"]
        );
        assert_eq!(
            sorted(&["a10b1", "a2b10", "a2b3"]),
            ["a2b3", "a2b10", "a10b1"]
        );
        assert_eq!(
            sorted(&["same.png", "same.jpg", "same.mp4"]),
            ["same.jpg", "same.mp4", "same.png"]
        );
    }

    #[test]
    fn numeric_equality_uses_width_after_all_primary_tokens() {
        assert_eq!(
            sorted(&["foto002", "foto02", "foto2", "foto000", "foto0"]),
            ["foto0", "foto000", "foto2", "foto02", "foto002"]
        );
        assert_eq!(
            sorted(&["a2b10", "a02b3", "a002b3", "a2b3"]),
            ["a2b3", "a02b3", "a002b3", "a2b10"]
        );
    }

    #[test]
    fn long_numbers_do_not_parse_integers() {
        let low = format!("photo{}", "9".repeat(10_000));
        let high = format!("photo1{}", "0".repeat(10_000));
        assert_eq!(
            compare_paths(Path::new(&low), Path::new(&high)),
            Ordering::Less
        );
        let padded = format!("photo{}{}", "0".repeat(10_000), "9".repeat(10_000));
        assert_eq!(
            compare_paths(Path::new(&low), Path::new(&padded)),
            Ordering::Less
        );
    }

    #[test]
    fn local_display_names_follow_glib_with_hidden_and_backup_names_last() {
        let names = [
            "foto10", "FOTO2", "Foto1", "foto2", "ı2", "İ2", "I2", "i2", "ş2", "ç2", "🦀2",
        ];
        let mut expected = names;
        expected.sort_by_cached_key(|name| (FilenameCollationKey::from(*name), *name));
        assert_eq!(sorted(&names), expected);
        assert_eq!(
            sorted(&[
                "cute10.jpg",
                "cute2.jpg",
                "#draft.jpg",
                ".hidden.jpg",
                "cute1.jpg",
                "cute.jpg"
            ]),
            ["cute.jpg", "cute1.jpg", "cute2.jpg", "cute10.jpg"]
                .into_iter()
                .chain(
                    sorted(&["#draft.jpg", ".hidden.jpg"])
                        .iter()
                        .map(String::as_str)
                )
                .collect::<Vec<_>>()
        );
        let invalid = OsString::from_vec(b"foto\xff2.png".to_vec());
        let shown = glib::filename_display_name(Path::new(&invalid));
        assert_eq!(
            display_key(Path::new(&invalid)),
            display_key(Path::new(shown.as_str()))
        );
        assert_ne!(
            compare_paths(Path::new(&invalid), Path::new(shown.as_str())),
            Ordering::Equal
        );
        assert_eq!(
            compare_paths(Path::new("b/same.png"), Path::new("a/same.png")),
            Ordering::Greater
        );
    }

    #[test]
    fn total_order_laws_and_permutations() {
        let mut names: Vec<OsString> = [
            "", "a", "A", "a0", "a00", "a2", "a02", "A002", "a2b3", "a02b10", "a10", "a-2", "a.2",
            "İ2", "ı2", "🦀2",
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        names.push(OsString::from_vec(b"a\xff2".to_vec()));
        names.push(OsString::from_vec(b"a\xfe10".to_vec()));
        let cmp = |a: &OsString, b: &OsString| compare_paths(Path::new(a), Path::new(b));
        for a in &names {
            for b in &names {
                assert_eq!(cmp(a, b), cmp(b, a).reverse());
                assert_eq!(cmp(a, b) == Ordering::Equal, a == b);
                for c in &names {
                    if cmp(a, b) != Ordering::Greater && cmp(b, c) != Ordering::Greater {
                        assert_ne!(cmp(a, c), Ordering::Greater);
                    }
                }
            }
        }
        let mut expected = names.clone();
        expected.sort_by(cmp);
        for rotation in 0..names.len() {
            let mut permuted = names.clone();
            permuted.rotate_left(rotation);
            if rotation % 2 == 0 {
                permuted.reverse();
            }
            permuted.sort_by(cmp);
            assert_eq!(permuted, expected);
        }
    }
}
