// swift-tools-version: 6.2
// The Swift side of amboss_shell_ffi: the C ABI's header (`AmbossShellFFI`),
// the views a shell pulls over any byte transport (`AmbossViews`), and the
// native transport over the C ABI (`AmbossShell`). The app links its Rust
// library, which exports the C ABI (`amboss_shell_ffi::export_shell!`).
import PackageDescription

let package = Package(
    name: "AmbossShell",
    platforms: [.iOS(.v17), .macOS(.v14)],
    products: [
        .library(name: "AmbossShell", targets: ["AmbossShell", "AmbossViews"])
    ],
    targets: [
        .target(name: "AmbossShellFFI"),
        .target(name: "AmbossViews"),
        .target(name: "AmbossShell", dependencies: ["AmbossShellFFI", "AmbossViews"]),
        // The views over a fake transport: no Rust library linked.
        .testTarget(name: "AmbossViewsTests", dependencies: ["AmbossViews"]),
        // The C ABI in C, in place of an app's Rust library: what the native
        // transport's tests link.
        .target(name: "AmbossShellStub", dependencies: ["AmbossShellFFI"], path: "Tests/AmbossShellStub"),
        .testTarget(name: "AmbossShellTests", dependencies: ["AmbossShell", "AmbossShellStub"]),
    ]
)
