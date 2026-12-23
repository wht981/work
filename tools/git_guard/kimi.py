"""Kimi Code adapter for a single trusted clone. No model or message transport."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

from guard import SCOPES, exists, require, value
from issues import api, available, live, number, status
from relay import KIMI, check_registration

FIRST = {
    63: ('公共 API 兼容契约与错误模型', '旧客户端通过，新类型可往返，错误目标和不兼容版本被拒绝'),
    64: ('会话与环境切换模拟器', '十情景及 A→B→A 可复跑，不串线、不重发'),
    65: ('事件、证据与回执模拟器', '重复乱序、撤权、缺端和跨目标证据均可独立复跑'),
}


def preflight(issue):
    remote = live(issue)
    available(remote)
    require(status(remote) == 'ready', '工单不可领取，先核对已有归属')
    page = 1
    while True:
        rows = api(f'pulls?state=open&per_page=100&page={page}')
        for pr in rows:
            branch = pr['head']['ref']
            require(not branch.partition('/')[2].startswith(f'{issue}-'), '同号 PR 已存在')
        if len(rows) < 100:
            break
        page += 1


def start(issue, identity):
    require(issue in FIRST and KIMI.fullmatch(identity), '仅支持已标识的首批 Kimi 任务 63、64、65')
    require(value('branch', '--show-current') == 'main' and not value('rev-parse', '--show-prefix'),
            '请在共享克隆 main 根目录领取')
    require(not value('status', '--porcelain'), '主工作树有改动，保留现场')
    subprocess.run(['git', 'work', 'sync', '--require-online'], stdout=subprocess.DEVNULL, check=True)
    subprocess.run(['git', 'work', 'doctor'], check=True)
    base = value('rev-parse', 'HEAD')
    require(base == value('rev-parse', 'origin/main'), '请先在主工作树快进 main')
    branch = next(b for b in SCOPES if number(b) == issue)
    path = Path.home() / '.codex' / 'worktrees' / f'kimi-{issue}' / 'work'
    require(not path.exists() and not exists('refs/heads/' + branch)
            and not exists('refs/remotes/origin/' + branch), '工作树或分支已存在，先查原任务，不自动接管')
    check_registration(dict(branch=branch, issue=issue))
    preflight(issue)
    goal, test = FIRST[issue]
    subprocess.run(['git', 'worktree', 'add', '-b', branch, str(path), base], check=True)
    print(f'任务目录 {path}，若领取中断请保留并核对远端状态。', flush=True)
    subprocess.run(['git', 'work', 'lifecycle', 'start', '--owner', f'kimi-{issue}',
                    '--goal', goal, '--acceptance', test, '--depends', base], cwd=path, check=True)
    subprocess.run(['git', 'work', 'relay', 'inbox'], cwd=path, check=True)


def hook(event, common):
    # Only the pinned clone's registered roots may supply the working directory.
    if event.get('hook_event_name') != 'UserPromptSubmit' or not event.get('cwd'):
        return
    cwd = Path(event['cwd']).resolve()
    roots = subprocess.check_output(['git', '--git-dir=' + str(common), 'worktree', 'list',
                                     '--porcelain', '-z'], cwd=common).split(b'\0')
    if b'worktree ' + os.fsencode(cwd) not in roots:
        return
    session = event.get('session_id')
    require(isinstance(session, str) and session.strip(), '缺少 Kimi session_id')
    identity = 'kimi:' + hashlib.sha256(session.encode()).hexdigest()
    env = dict(os.environ, WORK_KIMI_ID=identity)
    result = subprocess.check_output([sys.executable, '-EsB', str(Path(__file__).with_name('sync.py')),
                                      'prompt'], cwd=cwd, env=env, stdin=subprocess.DEVNULL)
    context = json.loads(result)['hookSpecificOutput']['additionalContext']
    return {'hookSpecificOutput': {'additionalContext':
            f'本聊天每条 Work 命令前使用 WORK_KIMI_ID={identity} 。只用自己的代号。\n' + context}}


if __name__ == '__main__':
    # Invoked only via the absolute path in the installed main snapshot.
    script = Path(__file__).resolve()
    common = script.parents[4]
    require(script.parents[3].name == 'work-policy' and common.name == '.git', '只用安装的主线钩子')
    try:
        output = hook(json.load(sys.stdin), common)
        if output:
            print(json.dumps(output, ensure_ascii=False))
    except (KeyError, OSError, ValueError, subprocess.CalledProcessError, SystemExit):
        print(json.dumps({'hookSpecificOutput': {'additionalContext':
                         'Work 钩子未完成，先核对 git work sync 与 relay inbox，暂停领取。'}}))
