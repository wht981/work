#!/bin/sh
set -eu
if [ -x "$PWD/.local/rust/bin/cargo" ]; then
  export PATH="$PWD/.local/rust/bin:$PATH"
  export CARGO_HOME="$PWD/.local/cargo"
fi
# macOS clears inherited DYLD variables when invoking the system shell.
if [ "$(uname -s)" = Darwin ]; then
  rust_lib="$(rustc --print sysroot)/lib"
  if [ -f "$rust_lib/libLLVM.dylib" ]; then
    export DYLD_FALLBACK_LIBRARY_PATH="$rust_lib${DYLD_FALLBACK_LIBRARY_PATH:+:$DYLD_FALLBACK_LIBRARY_PATH}"
  fi
fi
exec cargo "$@"
