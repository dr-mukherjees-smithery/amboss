// swift-tools-version: 5.9
// FlatBuffers-Swift at flatc's version (25.9.23), for `tests/swift_layer.rs`:
// `xcrun swift package resolve --package-path generator/flat_tests/tests/swift`
// checks it out under `.build/checkouts/flatbuffers` (gitignored), whose
// `swift/Sources` the test compiles beside the fixture's Swift layer. No
// target: the test builds its own.
import PackageDescription

let package = Package(
    name: "SwiftLayerTest",
    dependencies: [
        .package(url: "https://github.com/google/flatbuffers", exact: "25.9.23")
    ],
    targets: []
)
