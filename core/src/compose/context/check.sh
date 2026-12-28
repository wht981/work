#!/bin/sh
# Run from the task root. Until D1 registers context, compile it only in a
# private copy. Use HEAD for all neighbors and this tree's context sources.
set -eu
root=$(mktemp -d "${TMPDIR:-/tmp}/work-context.XXXXXXXX")
trap 'rm -rf "$root"' EXIT
trap 'exit 1' HUP INT TERM
mkdir "$root/src" "$root/tests"
git archive --format=tar HEAD -o "$root/base.tar"
tar -xf "$root/base.tar" -C "$root/src"
cp -R core/src/compose/context "$root/src/core/src/compose/"
cd "$root/src"
entry=core/src/compose/mod.rs
if ! grep -Eq '(^|[[:space:]])mod context;' "$entry"; then
    printf '\nmod context;\n' >> "$entry"
fi
export CI=1 WORK_QUIET=1 PORT=0 WORK_TEST_ROOT="$root/tests" TMPDIR="$root/tests/"
export CARGO_TARGET_DIR="$root/target" CARGO_NET_OFFLINE=true
sh app/cargo.sh test --locked --offline -p records --lib compose:: > "$root/results" || {
    cat "$root/results"
    exit 1
}
cat "$root/results"
grep -q 'compose::context::tests::two_selected_only_one_approved_keeps_origin_and_never_sends .* ok' "$root/results"
