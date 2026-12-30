#!/bin/sh
# Run from the repository root. Select tests only, never rewrite their inputs.
set -eu
bot=no
case "$#:${1:-}" in
    0:) set -- --skip combined_p7::bot:: ;;
    1:--bot) bot=yes; shift ;;
    *) echo 'Usage: sh core/tests/project_journey/check.sh [--bot]' >&2; exit 2 ;;
esac

root=$(mktemp -d "${TMPDIR:-/tmp}/work-p8.XXXXXXXX")
trap 'rm -rf "$root"' EXIT
trap 'exit 1' HUP INT TERM
export CI=1 WORK_QUIET=1 PORT=0 WORK_TEST_ROOT="$root" TMPDIR="$root/"
export CARGO_NET_OFFLINE=true CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-1}"
sh app/cargo.sh test --offline --locked -p records --test project_journey -- \
    --format pretty combined_p7:: "$@" > "$root/output" || { cat "$root/output"; exit 1; }
cat "$root/output"
for name in p8_c07_normal p8_c07_reject p8_c08_reject unknown_before_withdrawal; do
    grep -Fxq "test combined_p7::${name} ... ok" "$root/output"
done
if [ "$bot" = yes ]; then
    grep -Fxq 'test combined_p7::bot::combined_p7_selected_bot_receives_one_excerpt ... ok' "$root/output"
fi
