# BRIDGE.md — building & linking the Rust core into the macOS frontend

This frontend is an Xcode-less SwiftPM package. The Rust staticlib
(`libezstickynotes.a`, built from `crates/ezstickynotes-ffi/`) exposes a
tiny C ABI; everything else is Swift.

```
crates/ezstickynotes-ffi/            the C ABI (libezstickynotes.a)
frontends/macos/
  Package.swift                      SwiftPM package (macOS 14+)
  Sources/CEZstickynotes/include/    FFI header copy (kept in sync with the crate)
  Sources/EZstickynotes/             Swift app: Bridge, NoteStore, NotesView,
                                     NoteWindow, PasteIntake, ReminderScheduler
```

## 1. Build the Rust staticlib for macOS

On a Mac with the Rust toolchain:

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin

# Apple silicon:
cargo build --release -p ezstickynotes-ffi --target aarch64-apple-darwin
# Intel:
cargo build --release -p ezstickynotes-ffi --target x86_64-apple-darwin

# Universal binary:
lipo -create \
  target/aarch64-apple-darwin/release/libezstickynotes.a \
  target/x86_64-apple-darwin/release/libezstickynotes.a \
  -output libezstickynotes-universal.a
```

Cross-compiling from Linux works with `cargo-zigbuild` (same commands, with
`--target aarch64-apple-darwin` after `rustup target add`), but treat that as
a type-check; final builds should happen on a Mac. The staticlib is
self-contained: `ezstickynotes-core` and `smart-paste` compile into it, and
only system libraries remain for the linker.

## 2. Module map / header setup

The header `Sources/CEZstickynotes/include/ezstickynotes.h` is a verbatim
copy of `crates/ezstickynotes-ffi/include/ezstickynotes.h` (regenerate that
one with cbindgen when the ABI changes, then re-copy). SwiftPM's
`publicHeadersPath: "include"` on the `CEZstickynotes` target auto-generates
its module map, so Swift code simply does:

```swift
import CEZstickynotes
```

Linking: `libezstickynotes.a` is not on any default search path. Either set
`LIBRARY_PATH` when building (what `Scripts/make-app.sh` does):

```sh
LIBRARY_PATH=../../target/release swift build
```

…or pass it explicitly: `swift build -Xlinker -L/path/to/dir`. Linker
settings in `Package.swift` (`linkedLibrary("ezstickynotes")` plus
`resolv`, `CoreFoundation`, `Security`) satisfy the Rust staticlib's
remaining references. If you see `Undefined symbols: ___chkstk_darwin` or
similar on very old toolchains, also link `libiconv`.

Xcode alternative (not used here): create a bridging header containing
`#import "ezstickynotes.h"` and set `SWIFT_OBJC_BRIDGING_HEADER`, or drop the
header into a framework target with an explicit `module.modulemap`:

```
module CEZstickynotes {
    header "ezstickynotes.h"
    export *
}
```

## 3. Run

```sh
./Scripts/make-app.sh            # debug; release: ./Scripts/make-app.sh release
open build/EZstickynotes.app
```

The bundle matters: `UNUserNotificationCenter` requires a bundle ID, so
running the raw `.build/…/EZstickynotes` executable will trap when the
notification center initializes. Always launch the assembled `.app`.
First launch asks for notification permission (that prompt is expected).

## 4. Codesigning & notarization for distribution

```sh
# Developer ID Application certificate from an Apple Developer account:
codesign --force --options runtime \
         --timestamp \
         --sign "Developer ID Application: <NAME> (<TEAMID>)" \
         build/EZstickynotes.app

# Zip, submit to the notary service, wait, staple:
ditto -c -k --keepParent build/EZstickynotes.app EZstickynotes.zip
xcrun notarytool submit EZstickynotes.zip \
      --apple-id <apple-id> --team-id <TEAMID> --password <app-specific-pw> \
      --wait
xcrun stapler staple build/EZstickynotes.app

# Gatekeeper check from a "clean" machine:
spctl -a -vv build/EZstickynotes.app
```

Notes:

- With the **hardened runtime** (`--options runtime`, required for
  notarization) the app gets no JIT/library-loading entitlements by default —
  this app needs none, because the Rust core is statically linked.
- For the App Store / TestFlight path, additionally set
  `com.apple.security.app-sandbox` (and consider whether the notes folder
  should move into the container — the Rust store already honours
  `EZSTICKYNOTES_NOTES_DIR`, so point it at the app group/container path).
- Ad-hoc signed dev builds (`--sign -`) can show notifications while running
  from `build/`, but Gatekeeper will warn on other machines until properly
  signed and notarized.

## 5. ABI & memory rules (Swift side)

`Bridge.swift` is the only file that touches `CEZstickynotes` types directly.
Rules mirrored from the C header:

- Every `char*` returned by Rust is owned by the caller and must be released
  with `ezsn_string_free(_:)` (wrapped in `takeString`); never `free()`.
- Borrowed `const char*` arguments are strdup'd per call and freed after;
  Rust never retains them.
- Structured data crosses as JSON strings, decoded into `NoteSummary` /
  `NoteDetail` / `ScheduledEvent` here. Keep this file in sync with
  `crates/ezstickynotes-ffi/include/ezstickynotes.h` when the ABI changes.
