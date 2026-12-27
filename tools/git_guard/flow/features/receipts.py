"""Named Rust observations and optional, explicitly trusted product records. No approvals."""
import hashlib
import json
from pathlib import Path
import re

from dashboard.common import decode, read_file, sha
from .catalog import need

RESULTS = {"live": ("pass", "fail"), "human": ("accepted", "returned", "deferred")}


def rust_name(path):
    # link.rs mounts the swarm module with #[path].
    path = path.replace("coordination/domain/swarm/", "coordination/domain/link/swarm/")
    return path.removeprefix("core/src/").replace(".rs#", "::").replace("/", "::")


def rust_outcomes(output, refs):
    """Keep only exact mapped test names. Never persist console text or captured content."""
    table = {rust_name(ref): ref for ref in refs}
    outcomes = {}
    for line in output.splitlines():
        match = re.fullmatch(rb"test ([a-zA-Z0-9_:]+) \.\.\. (ok|FAILED|ignored)", line)
        if match:
            ref = table.get(match[1].decode())
            if ref:
                outcomes[ref] = "ambiguous" if ref in outcomes else match[2].decode()
    return outcomes


def spec(card):
    if "declared_issues" in card:
        card = dict(card)
        card["issues"] = card.pop("declared_issues")
    return hashlib.sha256(json.dumps(card, sort_keys=True, ensure_ascii=False,
                                     separators=(",", ":")).encode()).hexdigest()


def load(path, digest):
    if not path and not digest:
        return {}
    need(path and digest, "必须同时指定仓外记录及已独立核实的文件 SHA-256")
    path = Path(path).absolute()
    need(path.resolve() == path and Path.cwd().resolve() not in path.parents, "请使用仓外普通文件")
    data = read_file(path)
    need(hashlib.sha256(data).hexdigest() == digest, "产品记录摘要不符")
    doc = decode(data)
    need(set(doc) == {"format", "records"} and doc["format"] == "work-feature-results/1"
         and isinstance(doc["records"], list), "产品记录格式错误")
    records = {}
    for r in doc["records"]:
        need(set(r) == {"id", "head", "spec", "kind", "result", "source"}
             and all(isinstance(v, str) for v in r.values()), "产品证据字段错误")
        need(re.fullmatch(r"[A-Z]+-\d{3}", r["id"]) and re.fullmatch(r"[a-f0-9]{64}", r["spec"])
             and r["result"] in RESULTS.get(r["kind"], ())
             and re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9._#-]{0,79}", r["source"]), "产品依据或结论无效")
        key = (r["id"], r["kind"], sha(r["head"]), r["spec"])
        need(key not in records, "同一版本的产品记录有歧义")
        records[key] = r
    return records


def product(records, key, card, head):
    digest = spec(card)
    result = {"head": head, "spec": digest}
    for kind in RESULTS:
        matched = records.get((key, kind, head, digest))
        if matched:
            result[kind] = dict(state=matched["result"], source=matched["source"])
        else:
            prior = any(k[:2] == (key, kind) for k in records)
            result[kind] = dict(state="stale" if prior else "unknown")
    return result
