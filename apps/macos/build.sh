#!/bin/sh
# Builds Bluevia.app: the Rust library, its Swift bindings, the Swift app, the bundle.
#   ./build.sh            release build into build/Bluevia.app
#   open build/Bluevia.app --args --mock   runs with the demo device
set -eu
cd "$(dirname "$0")"
ROOT=../..
GENERATED=build/bindings

cargo build --release --locked -p bluevia-ffi --manifest-path "$ROOT/Cargo.toml"
cargo run --release --locked -q -p bluevia-ffi --bin uniffi-bindgen --manifest-path "$ROOT/Cargo.toml" -- \
    generate --library "$ROOT/target/release/libbluevia_ffi.dylib" --language swift --out-dir "$GENERATED"

# Git does not keep these folders while their generated files are absent.
mkdir -p Sources/BlueviaFFI Sources/bluevia_ffiFFI
cp "$GENERATED/bluevia_ffi.swift" Sources/BlueviaFFI/bluevia_ffi.swift
cp "$GENERATED/bluevia_ffiFFI.h" Sources/bluevia_ffiFFI/bluevia_ffiFFI.h
cp "$GENERATED/bluevia_ffiFFI.modulemap" Sources/bluevia_ffiFFI/module.modulemap

swift build -c release --product BlueviaApp

APP=build/Bluevia.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS"
cp "$(swift build -c release --show-bin-path)/BlueviaApp" "$APP/Contents/MacOS/Bluevia"
cp Resources/Info.plist "$APP/Contents/Info.plist"
# Ad-hoc signature so macOS can attribute the Bluetooth permission to the app.
codesign --force --sign - "$APP"
echo "built $APP"
