#!/bin/sh
set -eu
cd "$(dirname "$0")"
export CARGO_HOME="${CARGO_HOME:-$PWD/.local/cargo}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/.local/target}"
if [ -x .local/rust/bin/cargo ]; then
  export PATH="$PWD/.local/rust/bin:$PATH"
  export DYLD_FALLBACK_LIBRARY_PATH="$PWD/.local/rust/lib"
fi
cargo build --manifest-path src-tauri/Cargo.toml --locked --release -j 6
bundle='out/Work A Rust.app/Contents'
mkdir -p "$bundle/MacOS" "$bundle/Resources"
cp "$CARGO_TARGET_DIR/release/work-a-tauri" "$bundle/MacOS/"
cat > "$bundle/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>work-a-tauri</string>
<key>CFBundleIdentifier</key><string>local.work.p0a.rust</string>
<key>CFBundleName</key><string>Work A Rust</string>
<key>CFBundleVersion</key><string>1</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
plutil -lint "$bundle/Info.plist"
