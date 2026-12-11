//! The names of what this capability stores, all `<app id>.secure_hardware…`
//! — Rust builds them and hands them to Kotlin, so this module is where they
//! are decided.

use amboss_device_info::AppId;

/// Android's SharedPreferences of the software keys (phones below Android
/// 12, whose Keystore cannot do ECDH).
pub fn software_keys(app_id: AppId) -> String {
    format!("{app_id}.secure_hardware.software_keys")
}

/// The alias of the Android Keystore key that wraps the software keys.
pub fn software_key_wrap(app_id: AppId) -> String {
    format!("{app_id}.secure_hardware.software_key_wrap")
}

/// The iOS keychain service of the item the app's own access group is asked
/// of: made for the question, deleted with the answer.
pub fn access_group_probe(app_id: AppId) -> String {
    format!("{app_id}.secure_hardware.access_group_probe")
}

/// The second name of a tag's key: what the key that replaces another is
/// made under while the tag's own name is taken. No tag ends so
/// ([`crate::check_tag`]).
pub fn second_key(tag: &str) -> String {
    format!("{tag}{SECOND_KEY}")
}

/// The tag of the key under `name`.
#[cfg(any(
    test,
    all(feature = "impl", any(target_os = "ios", target_os = "android"))
))]
pub(crate) fn tag_of_key(name: &str) -> &str {
    name.strip_suffix(SECOND_KEY).unwrap_or(name)
}

pub(crate) const SECOND_KEY: &str = ".secure_hardware.second";

#[cfg(test)]
mod tests {
    use super::*;

    // Scenario: a tag's second name is the tag's and no other's.
    #[test]
    fn a_tags_second_name_is_its_own() {
        for tag in ["leaf_1", "app.ephemeral.a", "", "\u{fc}"] {
            let second = second_key(tag);
            assert_eq!(second, format!("{tag}.secure_hardware.second"));
            assert_eq!((tag_of_key(&second), tag_of_key(tag)), (tag, tag));
        }
    }

    // Scenario: every stored name is `<app id>.<capability>…`.
    #[test]
    fn every_stored_name_is_the_app_ids() {
        let app = AppId::try_new("app.example").expect("an app id");
        assert_eq!(
            software_keys(app),
            "app.example.secure_hardware.software_keys"
        );
        assert_eq!(
            software_key_wrap(app),
            "app.example.secure_hardware.software_key_wrap"
        );
        assert_eq!(
            access_group_probe(app),
            "app.example.secure_hardware.access_group_probe"
        );
    }
}
