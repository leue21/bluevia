#!/bin/sh
# Builds BlueBud.app: the Rust library, its Swift bindings, the Swift app, the bundle.
#   ./build.sh            release build into build/BlueBud.app
#   open build/BlueBud.app --args --mock   runs with the demo devices
set -eu
cd "$(dirname "$0")"
ROOT=../..
GENERATED=build/bindings

cargo build --release --locked -p bluevia-ffi --manifest-path "$ROOT/Cargo.toml"
# A build tool: the slow optimization of release builds would be wasted on it.
cargo run --locked -q -p bluevia-ffi --bin uniffi-bindgen --manifest-path "$ROOT/Cargo.toml" -- \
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

# Shortcuts reads the app's actions from metadata, which Xcode projects extract while
# building. Its tool comes with Xcode, not with the Command Line Tools.
if EXTRACTOR=$(xcrun -f appintentsmetadataprocessor 2>/dev/null); then
    LISTS=build/appintents
    mkdir -p "$LISTS"
    find "$PWD/Sources/BlueBud" -name '*.swift' > "$LISTS/sources"
    # The intents' constant values come from the compiler. Only newer SwiftPM versions ask
    # for them, so this compiles the app once more for the values alone.
    echo '["AppEntity","AppEnum","AppIntent","AppIntentsPackage","AppShortcutsProvider","DynamicOptionsProvider","EntityQuery","TransientEntity"]' \
        > "$LISTS/protocols.json"
    rm -f "$LISTS/BlueBud.swiftconstvalues"
    values() {
        xcrun --sdk macosx swiftc -swift-version 5 -target arm64-apple-macos14.0 \
            -I Sources/bluevia_ffiFFI -I "$LISTS" "$@"
    }
    values -emit-module -parse-as-library -suppress-warnings -module-name BlueviaFFI \
        -o "$LISTS/BlueviaFFI.swiftmodule" Sources/BlueviaFFI/bluevia_ffi.swift
    values -c -wmo -parse-as-library -suppress-warnings -module-name BlueBud \
        -o "$LISTS/BlueBud.o" -emit-const-values-path "$LISTS/BlueBud.swiftconstvalues" \
        -Xfrontend -const-gather-protocols-file -Xfrontend "$LISTS/protocols.json" \
        Sources/BlueBud/*.swift
    echo "$PWD/$LISTS/BlueBud.swiftconstvalues" > "$LISTS/values"
    "$EXTRACTOR" --output "$APP/Contents/Resources" --toolchain-dir "${EXTRACTOR%/usr/bin/*}" \
        --module-name BlueBud --sdk-root "$(xcrun --sdk macosx --show-sdk-path)" \
        --xcode-version "$(xcodebuild -version | awk '/Build version/{print $3}')" \
        --platform-family macOS --deployment-target 14.0 --target-triple arm64-apple-macos14.0 \
        --source-file-list "$LISTS/sources" --swift-const-vals-list "$LISTS/values" \
        --force --quiet-warnings >"$LISTS/log" 2>&1 || { cat "$LISTS/log" >&2; exit 1; }
    if ! grep -q SetNoiseModeIntent "$APP/Contents/Resources/Metadata.appintents/extract.actionsdata"; then
        echo "App Intents metadata lacks BlueBud's actions" >&2
        exit 1
    fi
else
    echo "no Xcode: built without Shortcuts actions" >&2
fi
# macOS keys the Bluetooth permission to the app's signature. An ad-hoc signature changes
# with every build, so the permission would be asked again; a development certificate
# keeps it. SIGN_IDENTITY overrides the choice ("-" for ad hoc).
IDENTITY=${SIGN_IDENTITY:-$(security find-identity -v -p codesigning 2>/dev/null \
    | awk '/"Apple Development: /{print $2; exit}')}
# The hardened runtime keeps other software from loading code into BlueBud, which would
# then share its Bluetooth permission.
codesign --force --options runtime --sign "${IDENTITY:--}" "$APP"
if [ "${IDENTITY:--}" = "-" ]; then
    echo "built $APP (ad hoc: macOS asks for Bluetooth again after each build)"
else
    echo "built $APP (signed with a development certificate)"
fi
