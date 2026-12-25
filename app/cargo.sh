#!/bin/sh
set -eu
if [ -x "$PWD/.local/rust/bin/cargo" ]; then
  export PATH="$PWD/.local/rust/bin:$PATH"
  export CARGO_HOME="$PWD/.local/cargo"
elif [ -n "${HOME:-}" ] && [ -z "${CARGO_HOME:-}${RUSTUP_HOME:-}" ]; then
  # An existing Work rustup shim may be on PATH without its paired homes.
  work_rust="$HOME/.local/share/work-rust"
  if [ "$(command -v cargo || true)" = "$work_rust/cargo/bin/cargo" ] &&
     [ -f "$work_rust/rustup/settings.toml" ]; then
    export CARGO_HOME="$work_rust/cargo" RUSTUP_HOME="$work_rust/rustup"
  fi
fi
# macOS clears inherited DYLD variables when invoking the system shell.
if [ "$(uname -s)" = Darwin ]; then
  rust_lib="$(rustc --print sysroot)/lib"
  if [ -f "$rust_lib/libLLVM.dylib" ]; then
    export DYLD_FALLBACK_LIBRARY_PATH="$rust_lib${DYLD_FALLBACK_LIBRARY_PATH:+:$DYLD_FALLBACK_LIBRARY_PATH}"
  fi
fi
exec cargo "$@"
