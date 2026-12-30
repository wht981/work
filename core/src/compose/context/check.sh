#!/bin/sh
# From the repository root, test the checked-out library and its external consumer.
set -eu
[ "$#" = 0 ] || { echo 'Usage: sh core/src/compose/context/check.sh' >&2; exit 2; }
root=$(mktemp -d "${TMPDIR:-/tmp}/work-context.XXXXXXXX")
trap 'rm -rf "$root"' EXIT
trap 'exit 1' HUP INT TERM
export CI=1 WORK_QUIET=1 PORT=0 WORK_TEST_ROOT="$root" TMPDIR="$root/"
export CARGO_NET_OFFLINE=true CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"

sh app/cargo.sh test --locked --offline -p records --lib compose:: > "$root/results" || {
    cat "$root/results"
    exit 1
}
cat "$root/results"
grep -Fq 'compose::context::tests::two_selected_only_one_approved_keeps_origin_and_never_sends ... ok' "$root/results"

sh app/cargo.sh test --locked --offline -p records --test project_context > "$root/project" || {
    cat "$root/project"
    exit 1
}
cat "$root/project"
for name in p7_c07_normal p7_c07_reject reopened_request_cannot_move_a_receipt_between_recipients; do
    grep -Fq "test cases::${name} ... ok" "$root/project"
done
grep -Fq 'test registered::one_original_request_and_no_body_in_binding ... ok' "$root/project"
