// swift-tools-version:5.9
// EZstickynotes — macOS SwiftUI frontend over the Rust core (FFI staticlib).
//
// The Rust side is NOT built by SwiftPM: build crates/ezstickynotes-ffi for
// your macOS targets first (see BRIDGE.md), then point the linker at the
// resulting libezstickynotes.a, e.g.:
//
//   LIBRARY_PATH=../../target/release swift run
//
import PackageDescription

let package = Package(
    name: "EZstickynotes",
    platforms: [
        .macOS(.v14)
    ],
    products: [
        .executable(name: "EZstickynotes", targets: ["EZstickynotes"])
    ],
    targets: [
        // Header-only C target: the (hand-maintained, cbindgen-compatible)
        // declarations of the ezstickynotes C ABI. SwiftPM auto-generates a
        // module map from publicHeadersPath, so Swift code can simply
        // `import CEZstickynotes`. Keep include/ezstickynotes.h in sync with
        // crates/ezstickynotes-ffi/include/ezstickynotes.h.
        .target(
            name: "CEZstickynotes",
            path: "Sources/CEZstickynotes",
            publicHeadersPath: "include"
        ),
        .executableTarget(
            name: "EZstickynotes",
            dependencies: ["CEZstickynotes"],
            path: "Sources/EZstickynotes",
            linkerSettings: [
                // The Rust staticlib (libezstickynotes.a). The directory that
                // contains it must be on the library search path — set
                // LIBRARY_PATH when invoking swift, see BRIDGE.md.
                .linkedLibrary("ezstickynotes"),
                // Runtime support the Rust staticlib expects from the host:
                .linkedLibrary("resolv"),                 // std::net resolver
                .linkedFramework("CoreFoundation"),        // std runtime glue
                .linkedFramework("Security"),              // getrandom/entropy
            ]
        ),
    ]
)
