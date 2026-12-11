//! The Swift build of a capability crate, for its build script: compiles the
//! crate's Swift and the shared sources of `amboss_ffi_apple`
//! (`swift/Results.swift`) into one static library and tells rustc to link
//! it with the Swift runtime and the frameworks it uses — for every Apple
//! target: iOS devices and simulators, macOS, and Mac Catalyst
//! (`target_abi = "macabi"`). Elsewhere (Linux, Android) it does nothing.
//!
//! Each crate's library, Swift module and C symbols carry the crate's name
//! (`libamboss_<cap>_swift.a`, `Amboss<Cap>`, `amboss_<cap>_*`), so they link
//! next to each other and next to an app's own Swift library. The shared
//! sources' helpers are `internal`, so every module carries its own copy.

use std::{
    env, fmt, fs,
    path::{Path, PathBuf},
    process::Command,
};

/// What a capability crate compiles.
pub struct SwiftLibrary<'a> {
    /// The archive's name: `lib<library>.a`, `-l <library>`.
    pub library: &'a str,
    /// The Swift module its sources form.
    pub module: &'a str,
    /// The crate's own Swift files, relative to its manifest directory.
    pub sources: &'a [&'a str],
    /// The frameworks it uses on every Apple platform.
    pub frameworks: &'a [&'a str],
    /// The frameworks it uses on iOS, the simulator and Mac Catalyst only
    /// (`UIKit`).
    pub ios_frameworks: &'a [&'a str],
}

/// Why the Swift build failed.
#[derive(Debug)]
pub enum BuildError {
    /// A variable cargo sets for every build script is missing.
    Cargo(&'static str),
    /// `amboss_ffi_apple`'s shared sources are not known: the crate does
    /// not depend on it for this target.
    NoSharedSources,
    /// Neither `SDKROOT` nor `xcrun` names an SDK for the platform.
    NoSdk(&'static str),
    /// A tool did not start, or failed.
    Tool { tool: &'static str, detail: String },
    /// A directory could not be made or read.
    Io { path: PathBuf, detail: String },
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cargo(variable) => write!(f, "cargo did not set {variable}"),
            Self::NoSharedSources => write!(
                f,
                "DEP_AMBOSS_FFI_APPLE_SWIFT_DIR is not set: depend on amboss_ffi_apple for Apple targets"
            ),
            Self::NoSdk(sdk) => write!(
                f,
                "SDK root for {sdk} not found; set SDKROOT or install Xcode"
            ),
            Self::Tool { tool, detail } => write!(f, "{tool} failed: {detail}"),
            Self::Io { path, detail } => write!(f, "{}: {detail}", path.display()),
        }
    }
}

impl std::error::Error for BuildError {}

/// Which Apple platform a target is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    IosDevice,
    IosSimulator,
    MacCatalyst,
    MacOs,
}

impl Platform {
    /// The platform cargo builds for now; `None` when it is no Apple one.
    pub fn of_target() -> Option<Self> {
        let target = env::var("TARGET").unwrap_or_default();
        let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
        let abi = env::var("CARGO_CFG_TARGET_ABI").unwrap_or_default();
        let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
        let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
        match os.as_str() {
            "macos" => Some(Self::MacOs),
            "ios" if abi == "macabi" => Some(Self::MacCatalyst),
            // In Rust today, both `aarch64-apple-ios-sim` and `x86_64-apple-ios`
            // are simulators.
            "ios" if target.contains("-sim") || target_env.contains("sim") || arch == "x86_64" => {
                Some(Self::IosSimulator)
            }
            "ios" => Some(Self::IosDevice),
            _ => None,
        }
    }

    /// The SDK `xcrun` names it by.
    fn sdk(self) -> &'static str {
        match self {
            Self::IosDevice => "iphoneos",
            Self::IosSimulator => "iphonesimulator",
            Self::MacCatalyst | Self::MacOs => "macosx",
        }
    }

    /// The toolchain's Swift library folder for the platform.
    fn toolchain_dir(self) -> &'static str {
        match self {
            Self::IosDevice => "iphoneos",
            Self::IosSimulator => "iphonesimulator",
            Self::MacCatalyst => "maccatalyst",
            Self::MacOs => "macosx",
        }
    }

    /// The Swift target triple, with the app's minimum OS: the same
    /// variables rustc and cc read, so the Swift objects are never built
    /// for a different minimum than the app they end up in. The app's dev
    /// shell sets them; the fallbacks only apply to a bare `cargo build`.
    fn swift_target(self, arch: &str) -> String {
        let arch = match arch {
            "aarch64" => "arm64",
            other => other,
        };
        match self {
            Self::IosDevice => format!(
                "{arch}-apple-ios{}",
                min_version("IPHONEOS_DEPLOYMENT_TARGET", "15.0")
            ),
            Self::IosSimulator => format!(
                "{arch}-apple-ios{}-simulator",
                min_version("IPHONEOS_DEPLOYMENT_TARGET", "15.0")
            ),
            Self::MacCatalyst => format!(
                "{arch}-apple-ios{}-macabi",
                min_version("IPHONEOS_DEPLOYMENT_TARGET", "15.0")
            ),
            Self::MacOs => format!(
                "{arch}-apple-macosx{}",
                min_version("MACOSX_DEPLOYMENT_TARGET", "12.0")
            ),
        }
    }

    fn has_uikit(self) -> bool {
        !matches!(self, Self::MacOs)
    }
}

/// Compiles `swift` for the Apple target cargo builds for, and links it;
/// on any other target it does nothing.
pub fn compile(swift: &SwiftLibrary) -> Result<(), BuildError> {
    let manifest_dir = PathBuf::from(cargo_var("CARGO_MANIFEST_DIR")?);
    swift
        .sources
        .iter()
        .for_each(|path| println!("cargo:rerun-if-changed={path}"));
    for variable in [
        "IPHONEOS_DEPLOYMENT_TARGET",
        "MACOSX_DEPLOYMENT_TARGET",
        "SDKROOT",
        "DEVELOPER_DIR",
    ] {
        println!("cargo:rerun-if-env-changed={variable}");
    }

    let Some(platform) = Platform::of_target() else {
        return Ok(());
    };
    let shared = shared_sources()?;
    shared
        .iter()
        .for_each(|path| println!("cargo:rerun-if-changed={}", path.display()));
    let sources: Vec<PathBuf> = swift
        .sources
        .iter()
        .map(|source| manifest_dir.join(source))
        .chain(shared)
        .collect();

    let arch = cargo_var("CARGO_CFG_TARGET_ARCH")?;
    let sdk_root = sdk_root(platform)?;
    let out_dir = PathBuf::from(cargo_var("OUT_DIR")?);
    let object = compile_object(swift.module, platform, &arch, &sdk_root, &out_dir, &sources)?;
    archive(swift.library, &out_dir, &object)?;
    link(swift, platform, &sdk_root, &out_dir);
    Ok(())
}

fn cargo_var(name: &'static str) -> Result<String, BuildError> {
    env::var(name).map_err(|_| BuildError::Cargo(name))
}

/// The `.swift` files `amboss_ffi_apple` shares with every capability's
/// module, from its `links` metadata.
fn shared_sources() -> Result<Vec<PathBuf>, BuildError> {
    let dir = env::var_os("DEP_AMBOSS_FFI_APPLE_SWIFT_DIR")
        .map(PathBuf::from)
        .ok_or(BuildError::NoSharedSources)?;
    let entries = fs::read_dir(&dir).map_err(|error| io_error(&dir, &error))?;
    let mut sources: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "swift")
        })
        .collect();
    sources.sort();
    Ok(sources)
}

/// One module, so the files see each other: compiled whole into one object.
fn compile_object(
    module: &str,
    platform: Platform,
    arch: &str,
    sdk_root: &str,
    out_dir: &Path,
    sources: &[PathBuf],
) -> Result<PathBuf, BuildError> {
    let module_cache_dir = out_dir.join("swift-module-cache");
    fs::create_dir_all(&module_cache_dir).map_err(|error| io_error(&module_cache_dir, &error))?;
    let module_cache_arg = module_cache_dir.display().to_string();
    let clang_module_cache_arg = format!("-fmodules-cache-path={module_cache_arg}");
    let swift_target = platform.swift_target(arch);

    // Catalyst's UIKit and its Swift overlays live in the macOS SDK's iOS
    // support tree; the driver does not add it for a `-macabi` target.
    let catalyst_search: Vec<String> = if platform == Platform::MacCatalyst {
        let ios_support = PathBuf::from(sdk_root).join("System/iOSSupport");
        vec![
            "-Fsystem".to_string(),
            ios_support
                .join("System/Library/Frameworks")
                .display()
                .to_string(),
            "-I".to_string(),
            ios_support.join("usr/lib/swift").display().to_string(),
        ]
    } else {
        Vec::new()
    };

    let object = out_dir.join(format!("{module}.o"));
    run(
        "swiftc",
        Command::new("swiftc")
            .args([
                "-c",
                "-wmo",
                "-parse-as-library",
                "-emit-object",
                "-O",
                "-module-cache-path",
                &module_cache_arg,
                "-Xcc",
                &clang_module_cache_arg,
                "-sdk",
                sdk_root,
                "-target",
                &swift_target,
                "-runtime-compatibility-version",
                "none",
                "-module-name",
                module,
            ])
            .args(&catalyst_search)
            .args(sources)
            .arg("-o")
            .arg(&object)
            .env("CLANG_MODULE_CACHE_PATH", &module_cache_dir)
            .env("SWIFT_MODULECACHE_PATH", &module_cache_dir),
    )?;
    Ok(object)
}

fn archive(library: &str, out_dir: &Path, object: &Path) -> Result<(), BuildError> {
    run(
        "libtool",
        Command::new("libtool")
            .arg("-static")
            .arg("-o")
            .arg(out_dir.join(format!("lib{library}.a")))
            .arg(object),
    )
}

/// The library, the Swift runtime (the SDK's stubs and the toolchain's
/// libraries) and the frameworks.
fn link(swift: &SwiftLibrary, platform: Platform, sdk_root: &str, out_dir: &Path) {
    let sdk = PathBuf::from(sdk_root);
    println!(
        "cargo:rustc-link-search=native={}",
        sdk.join("usr/lib/swift").display()
    );
    let toolchain_swift =
        PathBuf::from(developer_dir()).join("Toolchains/XcodeDefault.xctoolchain/usr/lib/swift");
    println!(
        "cargo:rustc-link-search=native={}",
        toolchain_swift.display()
    );
    println!(
        "cargo:rustc-link-search=native={}",
        toolchain_swift.join(platform.toolchain_dir()).display()
    );
    if platform == Platform::MacCatalyst {
        // Catalyst's UIKit lives in the macOS SDK's iOS support tree.
        let ios_support = sdk.join("System/iOSSupport/System/Library/Frameworks");
        println!("cargo:rustc-link-arg=-F{}", ios_support.display());
        println!(
            "cargo:rustc-link-search=native={}",
            sdk.join("System/iOSSupport/usr/lib/swift").display()
        );
    }
    println!("cargo:rustc-link-lib=swiftCore");
    let ios_frameworks: &[&str] = if platform.has_uikit() {
        swift.ios_frameworks
    } else {
        &[]
    };
    swift
        .frameworks
        .iter()
        .chain(ios_frameworks)
        .for_each(|framework| println!("cargo:rustc-link-lib=framework={framework}"));
    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static={}", swift.library);
}

fn run(tool: &'static str, command: &mut Command) -> Result<(), BuildError> {
    let status = command.status().map_err(|error| BuildError::Tool {
        tool,
        detail: error.to_string(),
    })?;
    if status.success() {
        Ok(())
    } else {
        Err(BuildError::Tool {
            tool,
            detail: status.to_string(),
        })
    }
}

fn io_error(path: &Path, error: &std::io::Error) -> BuildError {
    BuildError::Io {
        path: path.to_path_buf(),
        detail: error.to_string(),
    }
}

fn min_version(variable: &str, fallback: &str) -> String {
    env::var(variable)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

fn xcrun_sdk_path(sdk: &str) -> Option<String> {
    let out = Command::new("xcrun")
        .args(["--sdk", sdk, "--show-sdk-path"])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn sdk_root(platform: Platform) -> Result<String, BuildError> {
    [env::var("SDKROOT").ok(), xcrun_sdk_path(platform.sdk())]
        .into_iter()
        .flatten()
        .find(|candidate| fs::metadata(candidate).is_ok())
        .ok_or(BuildError::NoSdk(platform.sdk()))
}

fn developer_dir() -> String {
    env::var("DEVELOPER_DIR").ok().unwrap_or_else(|| {
        Command::new("xcode-select")
            .arg("-p")
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
            .unwrap_or_else(|| "/Applications/Xcode.app/Contents/Developer".to_string())
    })
}
