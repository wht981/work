#!/bin/sh
set -eu
cd "$(dirname "$0")"
mkdir -p .local/tmp
export TMPDIR="${WORK_TEST_ROOT:-$PWD/.local/tmp}"
export CARGO_HOME="${CARGO_HOME:-$PWD/.local/cargo}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/.local/target}"
export WORK_QUIET=1
if [ -x .local/rust/bin/cargo ]; then
  export PATH="$PWD/.local/rust/bin:$PATH"
  export DYLD_FALLBACK_LIBRARY_PATH="$PWD/.local/rust/lib"
fi
cargo build --locked --release --features a3 --manifest-path src-tauri/Cargo.toml --bin a3-host --bin a3-shell -j 5
python3 -B test/a3.py "$@"
