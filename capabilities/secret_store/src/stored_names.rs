//! The names of what this capability stores, all `<app id>.secret_store…` —
//! Rust builds them and hands them to Swift and Kotlin, so this module is
//! where they are decided.

use amboss_device_info::AppId;

/// The directory where a secret is written before it replaces the one that
/// stands: under the app's no-backup files on Android, under Application
/// Support on iOS. What a kill leaves there is read by nobody.
pub fn aside_dir(app_id: AppId) -> String {
    format!("{app_id}.secret_store/aside")
}

/// The directory of the secrets kept on this phone alone: under the app's
/// no-backup files on Android, under Application Support on iOS – excluded
/// from the backup there.
pub fn device_dir(app_id: AppId) -> String {
    format!("{app_id}.secret_store/device")
}

/// Whether `name` can name a secret kept on this phone alone: one file's name
/// in its directory – letters, digits, `.`, `_`, `-`, not begun with a dot,
/// at most 255 bytes. Why not, where not.
#[cfg(any(feature = "impl", test))]
pub(crate) fn device_secret_name(name: &str) -> Result<(), String> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    match name {
        "" => Err("a secret's name is empty".to_string()),
        _ if name.len() > 255 => Err(format!("a secret's name has {} bytes", name.len())),
        _ if name.starts_with('.') => Err(format!("`{name}` begins with a dot")),
        _ if !name.chars().all(allowed) => Err(format!("`{name}` is no file's name")),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: every stored name is `<app id>.<capability>…`.
    #[test]
    fn every_stored_name_is_the_app_ids() {
        let app = AppId::try_new("app.example").expect("an app id");
        assert_eq!(aside_dir(app), "app.example.secret_store/aside");
        assert_eq!(device_dir(app), "app.example.secret_store/device");
    }

    // Scenario: a device secret's name is a file's name in one folder:
    // letters, digits, `.`, `_` and `-`, not begun with a dot, at most 255
    // bytes. Anything that could reach another folder or hide is refused.
    #[test]
    fn a_device_secrets_name_is_one_files() {
        let longest = "a".repeat(255);
        for name in ["marker", "pair.Ab-9_x", "a", "0", &longest] {
            assert_eq!(device_secret_name(name), Ok(()), "{name}");
        }
        let too_long = "a".repeat(256);
        for name in [
            "",
            ".",
            "..",
            ".hidden",
            "a/b",
            "../marker",
            "a\\b",
            "a b",
            "a\0b",
            "ä",
            &too_long,
        ] {
            assert!(device_secret_name(name).is_err(), "{name:?}");
        }
    }
}
