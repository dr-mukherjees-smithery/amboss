//! Amboss's capabilities behind one dependency. Each capability is a crate
//! of its own; an app turns on the ones it uses as features (`clock`,
//! `persistence`, …), each a module here (`amboss_capabilities::clock`)
//! with the capability's contract — its types and trait. Feature `impl`
//! adds the implementations of every capability turned on: an app's domain
//! crate uses the contracts only, its shells turn `impl` on as well. Each
//! speaks its capability's own domain — a database, files of bytes, the
//! device, its keys — never an app's.

/// The id the app is published under, whatever the features: the generated
/// `APP_ID` names it here.
pub use amboss_device_info::AppId;

#[cfg(feature = "apple_peer_wifi")]
pub use amboss_apple_peer_wifi as apple_peer_wifi;
#[cfg(feature = "background_wake")]
pub use amboss_background_wake as background_wake;
#[cfg(feature = "ble")]
pub use amboss_ble as ble;
#[cfg(feature = "clock")]
pub use amboss_clock as clock;
#[cfg(feature = "crypto")]
pub use amboss_crypto as crypto;
#[cfg(feature = "device_info")]
pub use amboss_device_info as device_info;
#[cfg(feature = "document_folder")]
pub use amboss_document_folder as document_folder;
#[cfg(feature = "download_staging")]
pub use amboss_download_staging as download_staging;
#[cfg(feature = "hotspot")]
pub use amboss_hotspot as hotspot;
#[cfg(feature = "media_library")]
pub use amboss_media_library as media_library;
#[cfg(feature = "nearby")]
pub use amboss_nearby as nearby;
#[cfg(feature = "pdf")]
pub use amboss_pdf as pdf;
#[cfg(feature = "persistence")]
pub use amboss_persistence as persistence;
#[cfg(feature = "platform_events")]
pub use amboss_platform_events as platform_events;
#[cfg(feature = "private_files")]
pub use amboss_private_files as private_files;
#[cfg(feature = "random")]
pub use amboss_random as random;
#[cfg(feature = "secret_store")]
pub use amboss_secret_store as secret_store;
#[cfg(feature = "secure_hardware")]
pub use amboss_secure_hardware as secure_hardware;
#[cfg(feature = "store")]
pub use amboss_store as store;
#[cfg(feature = "text_measure")]
pub use amboss_text_measure as text_measure;
#[cfg(feature = "text_recognition")]
pub use amboss_text_recognition as text_recognition;
#[cfg(feature = "wifi_aware")]
pub use amboss_wifi_aware as wifi_aware;
#[cfg(feature = "wire")]
pub use amboss_wire as wire;

/// The Kotlin entry point `AmbossJni.nativeInit()`: stores the `JavaVM` and
/// looks up the classes of every capability whose implementation is on —
/// on the calling (main) thread, whose class loader knows the app's
/// classes; a thread attached later would not.
#[cfg(all(target_os = "android", feature = "impl"))]
#[unsafe(no_mangle)]
#[allow(
    non_snake_case,
    reason = "JNI names an entry after its Kotlin class and method"
)]
pub extern "system" fn Java_ch_smithery_amboss_AmbossJni_nativeInit(
    mut env: jni::JNIEnv<'_>,
    _class: jni::objects::JClass<'_>,
) {
    if let Ok(jvm) = env.get_java_vm() {
        amboss_ffi_android::jni::set_jvm(jvm);
    }
    #[cfg(feature = "background_wake")]
    amboss_background_wake::init(&mut env);
    #[cfg(feature = "ble")]
    amboss_ble::init(&mut env);
    amboss_device_info::init(&mut env);
    #[cfg(feature = "document_folder")]
    amboss_document_folder::init(&mut env);
    #[cfg(feature = "hotspot")]
    amboss_hotspot::init(&mut env);
    #[cfg(feature = "media_library")]
    amboss_media_library::init(&mut env);
    #[cfg(feature = "secure_hardware")]
    amboss_secure_hardware::init(&mut env);
    #[cfg(feature = "secret_store")]
    amboss_secret_store::init(&mut env);
    #[cfg(feature = "store")]
    amboss_store::init(&mut env);
    #[cfg(feature = "text_measure")]
    amboss_text_measure::init(&mut env);
    #[cfg(feature = "text_recognition")]
    amboss_text_recognition::init(&mut env);
    #[cfg(feature = "wifi_aware")]
    amboss_wifi_aware::init(&mut env);
    if env.exception_check().unwrap_or(false) {
        env.exception_describe().ok();
        env.exception_clear().ok();
    }
}

#[cfg(test)]
mod tests {
    // Scenario: an app turns on no capability; the app id is there, at the
    // root, where the generated `APP_ID` names it.
    #[test]
    fn the_app_id_is_there_with_no_feature_on() {
        const ID: Option<crate::AppId> = match crate::AppId::try_new("app.example") {
            Ok(id) => Some(id),
            Err(_) => None,
        };
        assert_eq!(ID.map(|id| id.as_str()), Some("app.example"));
    }
}
