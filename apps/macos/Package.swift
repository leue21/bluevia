// swift-tools-version: 6.0
// BlueBud, the menu-bar app on bluevia. Build it with ./build.sh, which generates the Rust
// bindings into Sources/BlueviaFFI and Sources/bluevia_ffiFFI first and then assembles
// BlueBud.app.

import Foundation
import PackageDescription

/// The static Rust library, built by build.sh (`cargo build --release -p bluevia-ffi`).
let rustLibrary = URL(fileURLWithPath: #filePath)
    .deletingLastPathComponent()
    .appendingPathComponent("../../target/release/libbluevia_ffi.a")
    .standardizedFileURL.path

let package = Package(
    name: "BlueBud",
    platforms: [.macOS(.v14)],
    targets: [
        // The C header and module map UniFFI generates.
        .systemLibrary(name: "bluevia_ffiFFI", path: "Sources/bluevia_ffiFFI"),
        // The Swift side UniFFI generates.
        .target(
            name: "BlueviaFFI",
            dependencies: ["bluevia_ffiFFI"],
            linkerSettings: [
                .unsafeFlags([rustLibrary]),
                .linkedFramework("CoreBluetooth"),
                .linkedFramework("IOBluetooth"),
                .linkedFramework("Foundation"),
            ]
        ),
        .executableTarget(
            name: "BlueBud",
            dependencies: ["BlueviaFFI"]
        ),
        .testTarget(
            name: "BlueBudTests",
            dependencies: ["BlueBud", "BlueviaFFI"]
        ),
    ],
    swiftLanguageModes: [.v5]
)
