"""Static checks on Git blobs and an isolated environment for trusted test runs."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import tempfile

CODE = re.compile(r"\.(?:[cm]?[jt]sx?|py|sh|bash|zsh)$", re.I)
TEST = re.compile(r"(?:^|[./_-])(?:__tests__|tests?|specs?|e2e|smoke|check|playwright|cypress|vitest|puppeteer|visual)(?:[./_-]|$)", re.I)
FRONT = re.compile(
    r"""--(?:headed|ui|debug|auto-open-devtools-for-tabs|open|start-maximized)(?!=(?:false|0)\b)(?=[\s='";&|]|$)"""
    r"""|['"]?headless['"]?\s*[:=]\s*(?:false\b|0\b|['"](?:false|0)['"])"""
    r"""|(?:PWDEBUG|WORK_PREVIEW|HEADED)\s*=\s*['"]?(?:1|true|console)\b"""
    r"""|(?:^|[;&|])[ \t]*"""
    r"""(?:(?:env|cross-env|exec|npx|[A-Z_]\w*=(?:"[^"\n]*"|'[^'\n]*'|[^\s;&|'" ]*))[ \t]+)*"""
    r"""(?:[^\s;&|]*/)?(?:open|xdg-open|osascript|start|ego-browser|electron|playwright\s+show-report)(?=\s|$)"""
    r"""|\b(?:pyautogui|robotjs|nut-js|webbrowser\.open|shell\.openExternal|shell\.openPath|app\.focus|app\.show|app\.dock\.show|page\.bringToFront|page\.pause|(?:win|mainWindow|browserWindow)\.(?:show|showInactive|focus))\b"""
    r"""|\b(?:npm|pnpm|yarn)\s+(?:run\s+)?(?:start|preview|dev)(?=\s|$)""", re.I | re.M)
SCRIPT = re.compile(r"^(?:pre|post)?(?:test|e2e|check|visual|smoke|ci|build|lint|typecheck|install|prepare)(?:$|[:._-])", re.I)
ALIAS = re.compile(r"\b(?:npm\s+run(?:-script)?|(?:pnpm|yarn)(?:\s+run)?)\s+([\w:.-]+)")


def relevant(path):
    return (Path(path).name == "package.json" or
            bool(CODE.search(path) and (TEST.search(path) or not path.endswith(".py"))))


def reject(path, reason):
    raise SystemExit(f"Work Quiet: {path} {reason}，见 engineering/QUIET.md")


def check_text(path, text):
    """Catch common literal mistakes. This is not a sandbox for arbitrary code."""
    if Path(path).name == "package.json":
        try:
            scripts = json.loads(text).get("scripts", {})
        except (ValueError, AttributeError):
            reject(path, "无效 package.json")
        if not isinstance(scripts, dict):
            reject(path, "无效 scripts")
        pending = [k for k in scripts if SCRIPT.match(k)]
        seen = set()
        while pending:
            key = pending.pop()
            if key in seen or key not in scripts:
                continue
            seen.add(key)
            cmd = scripts[key]
            if not isinstance(cmd, str) or FRONT.search(cmd + " "):
                reject(path, f"自动脚本 {key} 可能打开前台界面")
            for alias in ALIAS.findall(cmd):
                pending.extend([alias, "pre" + alias, "post" + alias])
        return
    if not CODE.search(path):
        return
    # Comments are not commands. Preserve line numbers in diagnostics.
    code = re.sub(r"(?m)^[ \t]*(?://|#).*", "", text)
    if path.endswith(".py"):
        # A Python name leading an expression isn't the Windows shell builtin.
        # Keep scanning its RHS (including any real browser launch options).
        code = re.sub(r"(?m)^([ \t]*)start\b", r"\1_python_start", code)
    if TEST.search(path) or path.endswith((".sh", ".zsh", ".bash")):
        match = FRONT.search(code)
        if match:
            reject(path, f"第 {code.count(chr(10), 0, match.start()) + 1} 行疑似前台测试")
    if path.endswith((".py", ".sh", ".bash", ".zsh")):
        return
    # BrowserWindow defaults to visible. Require a literal hidden default or
    # an explicit manual-mode condition, including P0-A's isolated profiles.
    for call in re.finditer(r"\bnew\s+(?:electron\.)?BrowserWindow\s*\(", code):
        options = code[call.end():].lstrip()
        if not options.startswith("{") or not re.search(
                r"""\bshow\s*:\s*(?:false|name\s*===\s*['"]manual['"]|manualPreview)\s*(?:,|}|$)""",
                re.split(r"[{}()]", options[1:], maxsplit=1)[0]):
            reject(path, "BrowserWindow 需显式隐藏，人工预览另行显示")


@contextmanager
def isolated():
    """One run, one temporary root. Child processes inherit the same root."""
    with tempfile.TemporaryDirectory(prefix="work-test-") as tmp:
        env = os.environ.copy()
        for key in ("PWDEBUG", "WORK_PREVIEW", "HEADED", "CHROME_USER_DATA_DIR",
                    "ELECTRON_RUN_AS_NODE", "PLAYWRIGHT_UI_MODE", "WORK_A_PROFILE"):
            env.pop(key, None)
        env.update(WORK_QUIET="1", WORK_TEST_ROOT=tmp, HEADLESS="1", BROWSER="none",
                   PLAYWRIGHT_HTML_OPEN="never", PLAYWRIGHT_TRACE_OPEN="never",
                   TMPDIR=tmp, TEMP=tmp, TMP=tmp, PORT="0", CI="1")
        yield env
