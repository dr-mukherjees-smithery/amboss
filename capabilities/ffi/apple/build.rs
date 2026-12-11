//! Tells the capability crates' build scripts where the shared Swift
//! sources are: `DEP_AMBOSS_FFI_APPLE_SWIFT_DIR`, which
//! `amboss_ffi_apple_build::compile` compiles into every module.

fn main() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("swift");
    println!("cargo:rerun-if-changed=swift");
    println!("cargo:swift_dir={}", dir.display());
}
