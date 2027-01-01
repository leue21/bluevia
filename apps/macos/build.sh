#!/bin/sh
# Builds BlueBud.app: the Rust library, its Swift bindings, the Swift app, the bundle.
#   ./build.sh            release build into build/BlueBud.app
#   open build/BlueBud.app --args --mock   runs with the demo devices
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

swift build -c release --product BlueBud

APP=${BLUEBUD_APP_PATH:-build/BlueBud.app}
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp Resources/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"
cp "$(swift build -c release --show-bin-path)/BlueBud" "$APP/Contents/MacOS/BlueBud"
cp Resources/Info.plist "$APP/Contents/Info.plist"
# macOS keys the Bluetooth permission to the app's signature. An ad-hoc signature changes
# with every build, so the permission would be asked again; a development certificate
# keeps it. SIGN_IDENTITY overrides the choice ("-" for ad hoc).
IDENTITY=${SIGN_IDENTITY:-$(security find-identity -v -p codesigning 2>/dev/null \
    | awk '/"Apple Development: /{print $2; exit}')}
codesign --force --sign "${IDENTITY:--}" "$APP"
if [ "${IDENTITY:--}" = "-" ]; then
    echo "built $APP (ad hoc: macOS asks for Bluetooth again after each build)"
else
    echo "built $APP (signed with a development certificate)"
fi
