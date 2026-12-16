//! The JNI base of Amboss's capabilities on Android: the Kotlin library in
//! `androidlib/` (package `ch.smithery.amboss`, `AmbossJni`) and the glue
//! Rust reaches Kotlin with.
//!
//! This crate holds the process's `JavaVM`. Whatever makes the process –
//! the app's activity, or a receiver that woke a process with no screen –
//! calls `AmbossJni.init(context)` and `AmbossJni.nativeInit()` once, before
//! any of its own native initialisation; `amboss_capabilities` implements
//! `nativeInit`, stores the JVM here and looks up each capability's classes.
//! The app's crates then use [`jni`]'s helpers instead of keeping a JVM
//! handle of their own.
//!
//! The app's Gradle build includes `androidlib/` as a project; it finds
//! this crate's checkout through `cargo metadata` (see the README).

pub mod jni;
