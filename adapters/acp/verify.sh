#!/bin/sh
# Run only in a trusted Work tree. Never writes a Cargo manifest into the checkout.
set -eu
cd "$(dirname "$0")/../.."
d="$(mktemp -d "${TMPDIR:-/tmp}/work-acp.XXXXXXXX")"
trap 'rm -rf "$d"' EXIT
# Include the current candidate before commit, using tracked + nonignored sources.
python3 -EsB - "$d" <<'PY'
from pathlib import Path
import shutil
import subprocess
import sys

dst = Path(sys.argv[1])
files = subprocess.check_output(["git","ls-files","-z","--cached","--others","--exclude-standard",
    "--","Cargo.toml","Cargo.lock","contracts","core","app","adapters","runtime","tools/git_guard"])
for name in files.decode().split("\0"):
    if not name:
        continue
    path = Path(name)
    if path.is_symlink() or path.resolve() != Path.cwd() / path:
        raise SystemExit("unexpected symlink")
    if path.is_file():
        (dst / path.parent).mkdir(parents=True,exist_ok=True)
        shutil.copyfile(path, dst / path)
root = dst / "Cargo.toml"
marker = '"runtime/process-pool"]'
raw = root.read_text()
if raw.count(marker) != 1 or (dst / "adapters/acp/Cargo.toml").exists():
    raise SystemExit("expected the original five-member workspace")
root.write_text(raw.replace(marker, '"runtime/process-pool","adapters/acp"]'))
shutil.copyfile(dst / "adapters/acp/manifest.toml", dst / "adapters/acp/Cargo.toml")
PY
cd "$d"
export CARGO_NET_OFFLINE=true CARGO_TARGET_DIR="$d/target" CARGO_BUILD_JOBS=2
python3 -EsB - <<'PY'
from pathlib import Path
import sys
sys.path.insert(0,"tools/git_guard")
import backend
files={str(p):p.read_text() for p in Path('.').rglob('*') if p.is_file() and backend.relevant(str(p))}
backend.inspect_files(files)
print("isolated six-member architecture check passed")
PY
sh app/cargo.sh fmt -p mock-acp -- --check
sh app/cargo.sh test --offline -p mock-acp --test protocol
sh app/cargo.sh clippy --offline --locked --all-targets -p mock-acp -- -D warnings
