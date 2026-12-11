//! The names of what this capability stores, all `<app id>.media_library…`
//! — Rust builds them and hands them to Swift and Kotlin, so this module is
//! where they are decided. What is stored: the permission prompt's "asked
//! once" mark (Android) and the incremental listing's anchor (both).

use amboss_device_info::AppId;

/// Android's SharedPreferences file of the capability.
pub fn preferences(app_id: AppId) -> String {
    format!("{app_id}.media_library")
}

/// iOS UserDefaults key of the archived `PHPersistentChangeToken` the last
/// listing ended at.
pub fn change_token_key(app_id: AppId) -> String {
    format!("{app_id}.media_library.change_token")
}

/// iOS UserDefaults key of the cutoff the last listing covered.
pub fn last_cutoff_key(app_id: AppId) -> String {
    format!("{app_id}.media_library.last_cutoff_ms")
}

/// iOS UserDefaults key of when the last full listing ran.
pub fn last_full_fetch_key(app_id: AppId) -> String {
    format!("{app_id}.media_library.last_full_fetch_ms")
}

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: every stored name is `<app id>.<capability>…`.
    #[test]
    fn every_stored_name_is_the_app_ids() {
        let app = AppId::try_new("app.example").expect("an app id");
        assert_eq!(preferences(app), "app.example.media_library");
        assert_eq!(
            change_token_key(app),
            "app.example.media_library.change_token"
        );
        assert_eq!(
            last_cutoff_key(app),
            "app.example.media_library.last_cutoff_ms"
        );
        assert_eq!(
            last_full_fetch_key(app),
            "app.example.media_library.last_full_fetch_ms"
        );
    }
}
