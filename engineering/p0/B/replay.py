"""只供 P0-B 使用的可信本地回放器，不接受外部命令或真实材料。"""
import hashlib
import json
import sqlite3
from pathlib import Path

from scenario import ACCEPT, CORRECT, LATE, OPEN, REVOKE


def database(path=":memory:"):
    db = sqlite3.connect(path)
    db.row_factory = sqlite3.Row
    db.executescript(Path(__file__).with_name("schema.sql").read_text(encoding="utf-8"))
    return db


def rows(db, sql, *args):
    return [dict(r) for r in db.execute(sql, args)]


def pending(db, project):
    return rows(db, "SELECT * FROM needs_me WHERE project=? ORDER BY id", project)


def unknown(db, project):
    return rows(db, "SELECT * FROM unknown_runs WHERE project=? ORDER BY id", project)


def evidence(db, question, at_judgment=None):
    # 用作判断时可见材料的上界，撤回后的内容即使回看也不再提供。
    return rows(db, """
        SELECT * FROM evidence WHERE question=? AND
        (? IS NULL OR seq < (SELECT seq FROM judgments WHERE id=? AND question=?))
        ORDER BY seq
    """, question, at_judgment, at_judgment, question)


def current_version(db, project, artifact):
    row = db.execute("SELECT id FROM versions WHERE project=? AND artifact=? AND current",
                     (project, artifact)).fetchone()
    if not row:
        raise ValueError("未找到当前版本")
    return row[0]


def status(db, version):
    versions = rows(db, "SELECT * FROM versions WHERE id=?", version)
    if not versions:
        raise ValueError("未找到指定版本")
    judgments = rows(db, """
        SELECT * FROM judgments WHERE version=? AND effective ORDER BY seq
    """, version)
    tests = rows(db, """
        SELECT * FROM evidence WHERE version=? AND kind='test' ORDER BY seq
    """, version)
    return dict(versions[0], judgments=judgments, tests=tests)


FIELDS = {
    "project": "name",
    "version": "artifact revision source run previous",
    "delegate": "who scope criterion",
    "run": "delegation external at",
    "lost": "run at reason",
    "reconciled": "run at reason",
    "ask": "version reason",
    "judge": "question version prior verdict reason",
    "report": "question version source finding basis",
    "test": "version run source finding basis",
    "revoke": "source",
}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def validate(db, key, kind, project, data):
    require(kind in FIELDS and set(data) == set(FIELDS[kind].split()), "未知类型或字段不符")
    nullable = {"version": ("previous", "run"), "test": ("run",), "judge": ("prior",)}
    for field, value in data.items():
        if value is None and field in nullable.get(kind, ()):
            continue
        require(isinstance(value, str) and value.strip(), f"字段无效 {field}")

    def ref(target, expected):
        row = db.execute("SELECT data FROM events WHERE id=? AND kind=? AND project=?",
                         (target, expected, project)).fetchone()
        require(row, f"引用缺失、类型或项目不符 {target}")
        return json.loads(row[0])

    if kind == "project":
        require(key == project, "项目标识不符")
        return
    ref(project, "project")
    if kind == "version":
        history = rows(db, "SELECT * FROM versions WHERE project=? AND artifact=?",
                       project, data["artifact"])
        head = next((v["id"] for v in history if v["current"]), None)
        require(head == data["previous"], "前一版本已变化")
        require(all(v["revision"] != data["revision"] for v in history), "版本已存在")
        if data["run"]:
            ref(data["run"], "run")
    if kind == "run":
        ref(data["delegation"], "delegate")
    if kind in ("lost", "reconciled"):
        ref(data["run"], "run")
        if kind == "lost":
            require(not rows(db, "SELECT id FROM events WHERE kind='lost' AND data ->> 'run'=?",
                             data["run"]), "本次尝试已记录断线")
        else:
            require(rows(db, "SELECT id FROM unknown_runs WHERE id=?", data["run"]),
                    "没有待核对的断线")
    if "version" in data:
        version = ref(data["version"], "version")
        if kind == "test":
            require(data["run"] is None or data["run"] == version["run"], "尝试与版本不符")
            require(data["finding"] in ("通过", "失败", "未知"), "测试结论不明")
        if kind in ("ask", "judge"):
            require(current_version(db, project, version["artifact"]) == data["version"],
                    "请核对当前版本")
    if "question" in data:
        question = ref(data["question"], "ask")
        require(question["version"] == data["version"], "问题与版本不符")
    if kind == "judge":
        require(data["verdict"] in ("接受", "退回", "重议"), "判断无效")
        prior = db.execute("SELECT id FROM judgments WHERE question=? AND effective",
                           (data["question"],)).fetchone()
        require(data["prior"] == (prior[0] if prior else None), "人工判断已变化")
    if kind in ("report", "test"):
        require(not rows(db, """
            SELECT id FROM events WHERE kind='revoke' AND project=? AND data ->> 'source'=?
        """, project, data["source"]), "该项目已撤回此证据来源")


def _record(db, id, kind, project, **data):
    require(all(isinstance(s, str) and s.strip() for s in (id, kind, project)), "缺少标识")
    canonical = json.dumps([kind, project, data], sort_keys=True, ensure_ascii=False)
    digest = hashlib.sha256(canonical.encode()).hexdigest()
    prior = db.execute("SELECT seq, digest FROM events WHERE id=?", (id,)).fetchone()
    if prior:
        require(prior["digest"] == digest, f"同标识不同内容 {id}")
        return prior["seq"]

    validate(db, id, kind, project, data)
    body = None
    if kind in ("report", "test"):
        body = (id, data.pop("finding"), data.pop("basis"))
    receipt = db.execute("""
        INSERT INTO events(id, kind, project, digest, data) VALUES (?, ?, ?, ?, ?)
    """, (id, kind, project, digest, json.dumps(data, ensure_ascii=False))).lastrowid
    if body:
        db.execute("INSERT INTO bodies VALUES (?, ?, ?)", body)
    if kind == "revoke":
        db.execute("""
            DELETE FROM bodies WHERE event IN (
                SELECT id FROM evidence WHERE project=? AND source=?
            )
        """, (project, data["source"]))
    return receipt


def import_batch(db, events):
    with db:
        db.execute("BEGIN IMMEDIATE")
        return [_record(db, **event) for event in events]


def show_version(db, key):
    v = status(db, key)
    decisions = [d["verdict"] + "（" + d["reason"] + "）" for d in v["judgments"]]
    tests = ["依据已撤回" if t["withdrawn"] else f"{t['basis']} · {t['finding']} [{t['source']}]"
             for t in v["tests"]]
    print(f"  {v['revision']}（{'当前' if v['current'] else '历史'}）"
          f"  人工：{'、'.join(decisions) or '未判断'}  自动测试：{'、'.join(tests) or '无证据'}")


def demo(db):
    receipts = import_batch(db, OPEN)
    repeated = import_batch(db, OPEN)
    print(f"重复导入 {len(OPEN)} 个事件，回执{'相同' if receipts == repeated else '不一致'}")
    questions = pending(db, "work")
    print(f"现在什么需要我 · 前端 [work] 有 {len(questions)} 个共同决定")
    for q in questions:
        print(f"  {q['version']}  {q['reason']}")
        for r in evidence(db, q["id"]):
            print(f"  [{r['source']}] {r['finding']}，{r['basis']}")
    print(f"同名项目 · 前端 [other] 有 {len(pending(db, 'other'))} 个待决定事项")
    print("还有哪些未知")
    for r in unknown(db, "work"):
        print(f"  {r['id']} · {r['who']} {r['accepted']} 接手，{r['last_seen']} {r['reason']}")
    import_batch(db, [ACCEPT])
    print(f"接受 C 后 · 剩余 {len(pending(db, 'work'))} 个待决定事项")
    show_version(db, current_version(db, "work", "composer"))
    import_batch(db, [LATE])
    print(f"B 的测试迟到后 · 仍有 {len(unknown(db, 'work'))} 项执行结果未知")
    for key in ("vA", "vB", current_version(db, "work", "composer")):
        show_version(db, key)
    print("\n追加演练 · 本人纠正原判断，随后撤回 editor 来源")
    import_batch(db, [CORRECT, REVOKE])
    show_version(db, current_version(db, "work", "composer"))
    for q in pending(db, "work"):
        print(f"  重新待决定 · {q['reason']}")
        for r in evidence(db, q["id"]):
            print(f"  [{r['source']}] {r['finding'] or '依据已撤回'}")


if __name__ == "__main__":
    connection = database()
    try:
        demo(connection)
    finally:
        connection.close()
