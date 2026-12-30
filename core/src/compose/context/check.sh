#!/bin/sh
# Run from the task root. Until the shared root registers context, compile it only in a
# private copy. Use HEAD for all neighbors and this tree's context sources.
set -eu
root=$(mktemp -d "${TMPDIR:-/tmp}/work-context.XXXXXXXX")
trap 'rm -rf "$root"' EXIT
trap 'exit 1' HUP INT TERM
mkdir "$root/src" "$root/tests"
git archive --format=tar HEAD -o "$root/base.tar"
tar -xf "$root/base.tar" -C "$root/src"
cp -R core/src/compose/context "$root/src/core/src/compose/"
cp -R core/tests/project_context "$root/src/core/tests/"
cd "$root/src"
entry=core/src/compose/mod.rs
if ! grep -Eq '(^|[[:space:]])mod context;' "$entry"; then
    printf '\npub mod context;\n' >> "$entry"
fi
export CI=1 WORK_QUIET=1 PORT=0 WORK_TEST_ROOT="$root/tests" TMPDIR="$root/tests/"
export CARGO_TARGET_DIR="$root/target" CARGO_NET_OFFLINE=true
sh app/cargo.sh test --locked --offline -p records --lib compose:: > "$root/results" || {
    cat "$root/results"
    exit 1
}
cat "$root/results"
grep -q 'compose::context::tests::two_selected_only_one_approved_keeps_origin_and_never_sends .* ok' "$root/results"

# Exercise exactly the same cases as the single-line check, this time as
# a consumer of the public library, with no path import of production code.
cat > core/tests/project_context.rs <<'RUST'
use records::compose::context::project;
#[path = "project_context/fixture.rs"]
mod fixture;
#[path = "project_context/cases.rs"]
mod cases;
RUST
sh app/cargo.sh test --locked --offline -p records --test project_context > "$root/project" || {
    cat "$root/project"
    exit 1
}
cat "$root/project"
for name in p7_c07_normal p7_c07_reject; do
    grep -q "test cases::${name} ... ok" "$root/project"
done
