//! Generates the Swift (and Kotlin) bindings, e.g.
//! `cargo run -p bluevia-ffi --bin uniffi-bindgen -- generate --library
//! target/debug/libbluevia_ffi.dylib --language swift --out-dir bindings/swift`.

fn main() {
    uniffi::uniffi_bindgen_main()
}
