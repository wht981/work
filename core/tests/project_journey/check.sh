#!/bin/sh
# From a reviewed checkout only. Without arguments test its committed public
# facade. On the pre-registration baseline optionally load the reviewed P7
# module by full commit ID, without changing the production module tree.
set -eu
bot=no
if [ "${1:-}" = --bot ]; then
    bot=yes
    shift
fi
root=$(mktemp -d "${TMPDIR:-/tmp}/work-p8.XXXXXXXX")
trap 'rm -rf "$root"' EXIT
trap 'exit 1' HUP INT TERM
mkdir "$root/src" "$root/db"
head=$(git rev-parse HEAD)
printf 'P8 tree %s\n' "$head"
git archive --format=tar -o "$root/base.tar" "$head"
tar -xf "$root/base.tar" -C "$root/src"
entry="$root/src/core/tests/project_journey.rs"
test -f "$entry"
if [ "$#" = 0 ]; then
    echo 'use records::compose::context::project as p7;' >> "$entry"
else
    [ "$#" = 1 ] && [ "$1" = "$(git rev-parse --verify --end-of-options "$1^{commit}")" ] || exit 2
    printf 'P7 module only %s (registration unverified)\n' "$1"
    git archive --format=tar -o "$root/context.tar" "$1" core/src/compose/context/
    tar -xf "$root/context.tar" -C "$root/src"
    test -f "$root/src/core/src/compose/context/project.rs"
    echo 'pub use records::{chat,compose,events,materials,Core};' >> "$entry"
    echo '#[path="../src/compose/context/project.rs"] mod p7;' >> "$entry"
fi
echo '#[path="project_journey/combined.rs"] mod combined;' >> "$entry"
if [ "$bot" = yes ]; then
    echo '#[path = "bot.rs"] mod bot;' >> "$root/src/core/tests/project_journey/combined.rs"
fi
cd "$root/src"
export CI=1 WORK_QUIET=1 PORT=0 WORK_TEST_ROOT="$root/db" TMPDIR="$root/db/"
export CARGO_TARGET_DIR="$root/target" CARGO_NET_OFFLINE=true
sh app/cargo.sh test --offline --locked -p records --test project_journey -- \
    --format pretty combined_p7 > "$root/output" || { cat "$root/output"; exit 1; }
cat "$root/output"
for name in confirmation_and_bot_scope upgrade_and_project_switch_invalidate_approval \
    switch_revoke_then_return_to_same_name unknown_before_withdrawal; do
    grep -Fxq "test combined::combined_p7_${name} ... ok" "$root/output"
done
if [ "$bot" = yes ]; then
    grep -Fxq 'test combined::bot::combined_p7_selected_bot_receives_one_excerpt ... ok' "$root/output"
fi
