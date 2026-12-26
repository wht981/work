"""Read-only development chat titles. Never read chat stores or mutate issues."""
import argparse
import json
import re
import sys
from pathlib import Path

PLAN = Path(__file__).resolve().parents[2] / "engineering/STAGES.md"
LINK = re.compile(r"\[#([1-9][0-9]*)\]\(https://github\.com/wht981/work/issues/\1\)")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def catalog(text):
    heading = "\n## 分工与工单\n\n"
    require(text.count(heading) == 1, "缺少唯一的分工表")
    rows = text.split(heading)[1].split("\n## ", 1)[0].splitlines()
    result = {}
    last = {}
    for line in rows[2:]:
        if not line.strip():
            continue
        if not line.startswith("|"):
            require(not line.lstrip().startswith(("P", "[#")), "分工表行格式错误")
            continue
        cells = [cell.strip() for cell in line.split("|")]
        require(len(cells) == 7 and not cells[0] and not cells[-1], "分工列数错误")
        _, code, goal, link, _, alias, _ = cells
        match = re.fullmatch(r"(P[0-4])-([A-Z]+)", code)
        issue = LINK.fullmatch(link)
        require(match and issue, f"{code} 分工编号或工单链接错误")
        phase, letters = match.groups()
        # Spreadsheet order: A=1, Z=26, AA=27. Each phase starts at A.
        position = 0
        for letter in letters:
            position = position * 26 + ord(letter) - ord("A") + 1
        require(position == last.get(phase, 0) + 1, f"{code} 重复或未按顺序登记")
        last[phase] = position
        number = int(issue[1])
        require(number not in result, f"#{number} 重复登记")
        name = goal if alias == "=" else alias
        require(goal and name and not re.search(r"[#\[\]|]| · |独立审查$", name),
                f"{code} 需要简短的会话任务名")
        result[number] = (code, name)
    require(result, "分工表为空")
    return result


def expected(table, number, review=False):
    require(type(number) is int and number in table, "未登记的工单，请核对分工表")
    require(type(review) is bool, "review 必须是布尔值")
    code, name = table[number]
    if review:
        name += " 独立审查" if name[-1].isascii() else "独立审查"
    return f"{code} · {name} #{number}"


def verify_remote(code, issue):
    phase = code.split("-")[0]
    prefix = re.match(r"^\[(P[0-9][^\]]*)\]", issue["title"])
    milestone = (issue.get("milestone") or {}).get("title", "")
    require(not prefix or prefix[1] in (phase, code), f"{code} 与工单前缀不符")
    require(re.match(rf"^{phase}\b", milestone), f"{code} 缺少对应里程碑")


def audit(table, rows):
    require(isinstance(rows, list) and rows, "须提供非空的任务标题数组")
    errors = []
    seen = set()
    for index, row in enumerate(rows, 1):
        try:
            require(isinstance(row, dict) and set(row) == {"issue", "review", "title"}
                    and isinstance(row["title"], str), "仅接受 issue、review、title")
            title = expected(table, row["issue"], row["review"])
            require(title not in seen, f"重复的任务角色 {title}")
            seen.add(title)
            require(row["title"] == title, f"预期 {title}")
        except ValueError as error:
            errors.append(f"第 {index} 项 {error}")
    require(not errors, "\n".join(errors))
    return f"已核对 {len(rows)} 个会话标题"


def main(argv, live):
    parser = argparse.ArgumentParser(prog="git work issues title")
    parser.add_argument("issue", nargs="?", type=int)
    parser.add_argument("--check", metavar="TITLE")
    parser.add_argument("--review", action="store_true")
    parser.add_argument("--live", action="store_true")
    parser.add_argument("--audit", action="store_true", help="从标准输入读取 JSON 数组")
    args = parser.parse_args(argv)
    try:
        table = catalog(PLAN.read_text(encoding="utf-8"))
        if args.audit:
            require(args.issue is None and args.check is None and not args.review and not args.live,
                    "--audit 请单独使用")
            print(audit(table, json.load(sys.stdin)))
            return
        title = expected(table, args.issue, args.review)
        if args.live:
            verify_remote(table[args.issue][0], live(args.issue))
        require(args.check is None or args.check == title, f"预期 {title}")
        print(title)
    except (ValueError, OSError) as error:
        parser.error(str(error))
