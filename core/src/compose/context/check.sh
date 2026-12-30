#!/bin/sh
# Run from the task root. Before integration, pass the reviewed P6 commit
# as a full SHA. Register the public module only in this private copy.
set -eu
root=$(mktemp -d "${TMPDIR:-/tmp}/work-context.XXXXXXXX")
trap 'rm -rf "$root"' EXIT
trap 'exit 1' HUP INT TERM
mkdir "$root/src" "$root/tests"
git archive --format=tar HEAD -o "$root/base.tar"
tar -xf "$root/base.tar" -C "$root/src"
if [ "$#" -ne 0 ]; then
    [ "$#" = 1 ] && [ "$1" = "$(git rev-parse --verify --end-of-options "$1^{commit}")" ] || exit 2
    printf 'P6 materials %s\n' "$1"
    git archive --format=tar -o "$root/p6.tar" "$1" core/src/compose/materials.rs \
        core/src/materials/domain/disclose.rs core/src/materials/domain/source.rs
    tar -xf "$root/p6.tar" -C "$root/src"
fi
grep -q 'fn compose_materials_disclose_reference_bound' "$root/src/core/src/compose/materials.rs" || {
    echo 'Missing P6 bound disclosure. Pass the reviewed P6 commit ID.' >&2
    exit 1
}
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
#[path = "project_context/registered.rs"]
mod registered;
RUST
sh app/cargo.sh test --locked --offline -p records --test project_context > "$root/project" || {
    cat "$root/project"
    exit 1
}
cat "$root/project"
for name in p7_c07_normal p7_c07_reject reopened_request_cannot_move_a_receipt_between_recipients; do
    grep -q "test cases::${name} ... ok" "$root/project"
done
grep -Fq 'test registered::one_original_request_and_no_body_in_binding ... ok' "$root/project"
