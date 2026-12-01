# ezstickynotes-ffi

A tiny C ABI over `ezstickynotes-core` + `smart-paste` for frontends that are
not the Linux/GTK frontend — the macOS/SwiftUI frontend first
(`frontends/macos/`), other ports later.

## Shape of the ABI

- Only C primitives cross the bridge: `const char*`, `int`, `double`.
  Structured data travels as UTF-8 JSON strings (`list_notes`, `load_note`,
  `scheduler_tick`).
- Every returned `char*` is **owned by the caller** and must be released with
  `ezsn_string_free()` — never with libc `free()`. `NULL` means "no result"
  and is always safe to pass to `ezsn_string_free()`.
- Panics never cross the boundary; every export is wrapped in `catch_unwind`.
- No GUI types anywhere: this crate depends only on the GUI-free logic crates.

See `include/ezstickynotes.h` for the full documented surface.

## The header

`include/ezstickynotes.h` is the source of truth for C consumers. It is
hand-maintained but cbindgen-compatible: `cbindgen.toml` is configured so

```sh
cargo install cbindgen
cbindgen --crate ezstickynotes-ffi \
         --output crates/ezstickynotes-ffi/include/ezstickynotes.h
```

regenerates an equivalent header (diff before committing). The macOS frontend
keeps a copy at `frontends/macos/Sources/CEZstickynotes/include/` — keep the
two in sync when the ABI changes.

## Building

Linux (sanity / tests only — the GUI frontend does not use this target):

```sh
cargo test -p ezstickynotes-ffi        # ABI unit tests run on Linux
cargo build --release -p ezstickynotes-ffi   # -> target/release/libezstickynotes.a
```

macOS (from any machine with the targets installed — see
`frontends/macos/BRIDGE.md` for the full walk-through):

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo build --release -p ezstickynotes-ffi --target aarch64-apple-darwin
cargo build --release -p ezstickynotes-ffi --target x86_64-apple-darwin
# optional universal binary:
lipo -create \
  target/aarch64-apple-darwin/release/libezstickynotes.a \
  target/x86_64-apple-darwin/release/libezstickynotes.a \
  -output libezstickynotes-universal.a
```

(Actual macOS linking requires Xcode/CLT on a Mac; on Linux these commands
type-check and produce `.a`s only with `cargo-zigbuild` or similar.)
