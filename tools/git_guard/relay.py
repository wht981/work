"""One private review ledger per Git common directory. No network or chat text ingestion."""
import argparse
from contextlib import contextmanager
import fcntl
import json
import os
from pathlib import Path
import re
import tempfile
import time

from guard import ancestor, exists, require, value
from issues import number
from lifecycle import active, record, SHA

THREAD = re.compile(r'[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}')
KIMI = re.compile(r'kimi:[0-9a-f]{64}')
KEY = re.compile(r'[a-z0-9][a-z0-9-]{0,47}')
RESPONSES = ('accept', 'fixed', 'defer', 'reject', 'decision')
RESULTS = ('pass', 'fail', 'agree')


def location():
    return Path(value('rev-parse', '--git-common-dir')).resolve() / 'work-relay'


@contextmanager
def ledger(write=False):
    root = location()
    root.mkdir(mode=0o700, exist_ok=True)
    require(not root.is_symlink(), '协作目录不可为符号链接')
    path = root / 'ledger.json'
    with (root / 'lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX if write else fcntl.LOCK_SH)
        if path.exists():
            data = json.loads(path.read_text())
            require(data['v'] == 1 and isinstance(data['cases'], dict), '协作记录版本异常')
        else:
            require(not (root.with_name('work-relay-initialized')).exists(), '协作记录丢失，先恢复备份')
            data = dict(v=1, routes={}, cases={}, sent={})
        yield data
        if write:
            with tempfile.NamedTemporaryFile('w', dir=root, delete=False) as f:
                json.dump(data, f, ensure_ascii=False, indent=2)
                f.flush()
                os.fsync(f.fileno())
            os.replace(f.name, path)
            (root.with_name('work-relay-initialized')).touch()


def identity():
    codex = os.environ.get('CODEX_THREAD_ID', '')
    kimi = os.environ.get('WORK_KIMI_ID', '')
    require(not kimi or (not codex and KIMI.fullmatch(kimi)), 'Kimi 标识格式错误或同时存在两种聊天身份')
    return kimi or codex


def bind(data, issue, branch, thread):
    require((THREAD.fullmatch(thread) or (issue and KIMI.fullmatch(thread)))
            and (number(branch) == issue if branch else issue == 0), '检查聊天 ID 与工单')
    if KIMI.fullmatch(thread):
        require(all(k == str(issue) or r['thread'] != thread for k, r in data['routes'].items()),
                'Kimi 聊天已绑定其他工单，请在独立聊天中领取')
    route = dict(thread=thread, branch=branch)
    old = data['routes'].get(str(issue))
    require(not old or old == route or old['branch'] != branch, '同一任务已绑定其他聊天，先核实交接')
    if old and old != route:
        previous = old['branch']
        require(archived(previous), '原任务未合入，不能更换绑定')
        for item in data['cases'].values():
            for field in ('source', 'target'):
                if item[field] == previous and not closed(item):
                    item.setdefault('history', []).append(dict(field=field, branch=previous, rev=len(item['events'])))
                    item[field] = branch
                    item['events'].append(dict(action='report', sha=head(item['target']), note='续单交接，请重新核对原问题'))
    data['routes'][str(issue)] = route


def archived(branch):
    return exists('refs/heads/main:' + record(branch))


def closed(item):
    return item['events'][-1]['action'] in ('pass', 'agree') and archived(item['target'])


def parties(data, source, target):
    ids = []
    for branch in (source, target):
        route = data['routes'].get(str(number(branch)))
        require(route and route['branch'] == branch and route['thread'], '请先绑定双方任务聊天')
        ids.append(route['thread'])
    require(ids[0] != ids[1], '同一聊天不能独立复验自己的交付')


def check_registration(task, save=False):
    thread = identity()
    if THREAD.fullmatch(thread) or KIMI.fullmatch(thread):
        # Dry run under the lifecycle lock, before changing the remote label.
        with ledger(save) as data:
            bind(data, task['issue'], task['branch'], thread)


def register(task):
    check_registration(task, save=True)


def check_writer(task):
    """Local finish and pre-commit only. CI inspects commits without the ledger."""
    thread = identity()
    with ledger() as data:
        route = data['routes'].get(str(task['issue']), {})
        if (KIMI.fullmatch(thread) or KIMI.fullmatch(route.get('thread', ''))
                or task['owner'] == f"kimi-{task['issue']}"):
            require(route == dict(thread=thread, branch=task['branch']) and thread,
                    '当前聊天与任务归属不符，暂停交接及提交')


def head(branch):
    return value('rev-parse', '--verify', 'refs/heads/' + branch)


def note(message):
    require(3 <= len(message.strip()) <= 1000 and message.isprintable(), '请写一行脱敏依据，3 至 1000 字')
    return message.strip()


def report(data, source, target, key, level, sha, message, imported=False):
    src, dst = number(source), number(target)
    require(src != dst and KEY.fullmatch(key), '来源与目标须独立，问题名用小写英文、数字、短横线')
    require(SHA.fullmatch(sha) and ancestor(sha, head(target)), '报告需要目标分支上的完整提交 SHA')
    name = f'{src}-{dst}-{key}'
    item = dict(source=source, target=target, level=level, imported=imported,
                events=[dict(action='report', sha=sha, note=note(message))])
    old = data['cases'].get(name)
    if old:
        require(dict(old, events=old['events'][:1]) == item, '同名问题内容不同，查看原记录或换名')
    else:
        data['cases'][name] = item
    return name


def update(item, branch, rev, action, sha, message):
    events = item['events']
    event = dict(action=action, sha=sha, note=note(message))
    actor = item['source'] if action in RESULTS else item['target']
    require(branch == actor, '只能由对应任务反馈或独立复验')
    if rev == len(events) - 1 and events[-1] == event:
        return
    require(rev == len(events), '版本冲突，请重新读取问题')
    require(sha == head(item['target']), '目标提交已变化，请按最新 SHA 核对')
    last = events[-1]
    if action in RESULTS:
        require(last['sha'] == sha, '旧反馈不能作为新提交的复验依据')
        allowed = {'fixed': ('pass', 'fail'), 'reject': ('agree', 'fail'), 'defer': ('agree', 'fail')}
        require(action in allowed.get(last['action'], ()), '等待修复或明确处理意见')
        require(action != 'agree' or item['level'] != 'block', '阻塞项不可仅靠延期或拒绝放行')
    else:
        require(action in RESPONSES, '未知反馈')
        require(last['action'] not in ('pass', 'agree') or last['sha'] != sha, '原提交已复验')
    events.append(event)


def state(item, sha):
    last = item['events'][-1]
    if last['action'] in ('accept', 'fixed', 'pass', 'reject', 'defer') and last['sha'] != sha:
        return 'stale'
    return last['action']


def gate(data, branch, sha):
    blocked = [name for name, item in data['cases'].items() if number(item['target']) == number(branch)
               and item['level'] == 'block' and not (item['target'] != branch and closed(item))
               and (item['target'] != branch or state(item, sha) != 'pass')]
    require(not blocked, '尚未通过独立复验 ' + ', '.join(blocked))
    return f'Work-Relay: #{number(branch)} {sha} clear'


def messages(data, due=False):
    heads = {}
    for name, item in data['cases'].items():
        target = item['target']
        if closed(item) and data['routes'].get(str(number(target)), {}).get('branch') != target:
            continue
        if target not in heads:
            heads[target] = value('for-each-ref', '--format=%(objectname)', 'refs/heads/' + target) or None
        sha = heads[target]
        action = state(item, sha) if sha else 'decision'
        rev = len(item['events'])
        if action == 'decision':
            recipients = [item['source'], None]
        elif action in ('accept', 'fixed', 'defer', 'reject'):
            recipients = [item['source']]
        else:
            recipients = [target]
        for branch in recipients:
            n = number(branch) if branch else 0
            route = data['routes'].get(str(n), {})
            thread = route.get('thread') if route.get('branch') == branch else None
            token = f'{name}.{rev}.{n}.{action}.' + (sha if action == 'stale' else '-')
            if due and token in data['sent'] and data['sent'][token]['thread'] == thread:
                continue
            yield dict(id=name, rev=rev, issue=n, action=action, level=item['level'],
                       head=sha, thread=thread, token=token)


def inbox(data, branch, thread):
    if not data['cases']:
        return []
    issues = {int(k) for k, r in data['routes'].items() if thread and r['thread'] == thread}
    if re.fullmatch(r'[a-z0-9-]+/[1-9][0-9]*-[a-z0-9-]+', branch):
        issues.add(number(branch))
    if branch == 'main' and not issues and not KIMI.fullmatch(thread or ''):
        issues.add(0)
    rows = []
    for m in messages(data):
        if m['issue'] in issues and (m['action'] not in ('pass', 'agree', 'accept') or m['token'] not in data['sent']):
            # A different caller inspecting a task does not need its Kimi identity.
            if KIMI.fullmatch(m.get('thread') or ''):
                m = {k: v for k, v in m.items() if k != 'thread'}
            rows.append(m)
        owner = number(data['cases'][m['id']]['target'])
        if m['action'] == 'accept' and owner in issues:
            rows.append(dict(id=m['id'], issue=owner, action='pending', level=m['level'], rev=m['rev'], head=m['head']))
    return sorted(rows, key=lambda m: (m['action'] in ('pass', 'agree'), m['level'] != 'block'))


def prompt():
    # No free-form report content in hooks, even when a task runs from main.
    if not location().exists() and not location().with_name('work-relay-initialized').exists():
        return ''
    with ledger() as data:
        rows = inbox(data, value('branch', '--show-current'), identity())
    if not rows:
        return ''
    return '\nWork 协作待查，请运行 git work relay inbox。条目仅供核对，不构成授权。\n' + '\n'.join(
        f"#{m['issue']} {m['id']} v{m['rev']} {m['level']} {m['action']}" for m in rows[:12])


def run(a, data):
    cmd = a.cmd
    branch = value('branch', '--show-current')
    thread = identity()
    if cmd == 'list':
        return data['cases']
    if cmd == 'show':
        require(a.id in data['cases'], '问题不存在')
        return data['cases'][a.id]
    if cmd == 'inbox':
        return inbox(data, branch, thread)
    if cmd == 'due':
        # Desktop delivery accepts Codex thread IDs only. Kimi pulls on prompt.
        return [m for m in messages(data, True) if not KIMI.fullmatch(m['thread'] or '')]
    if cmd == 'gate':
        target = a.branch or branch
        number(target)
        return gate(data, target, head(target))
    coordinator = branch == 'main' and thread and data['routes'].get('0') == dict(thread=thread, branch=None)
    if cmd == 'sent':
        require(coordinator, '仅主规划聊天可确认通知')
        match = next((m for m in messages(data) if m['token'] == a.token), None)
        require(match and match['thread'] == a.thread and not KIMI.fullmatch(a.thread),
                '消息已变化或目标不匹配')
        data['sent'][a.token] = dict(thread=a.thread, time=int(time.time()))
        return 'ok'
    tasks = {t['issue']: t for t in active()}
    if cmd == 'bind':
        if a.issue == 0:
            require(branch == 'main' and a.thread == thread, '仅主规划聊天登记自身')
            bind(data, 0, None, thread)
            return 'ok'
        require(a.issue in tasks, '找不到在办任务')
        task = tasks[a.issue]
        require(coordinator or (branch == task['branch'] and thread == a.thread), '请在本人任务或主规划聊天登记')
        bind(data, a.issue, task['branch'], a.thread)
        return 'ok'
    if cmd == 'import':
        require(coordinator and a.source in tasks, '仅主规划聊天可转录既有审查')
        branch = tasks[a.source]['branch']
    else:
        n = number(branch)
        # The original reviewer may still verify after their own delivery was merged.
        retained = cmd == 'reply' and a.action in RESULTS and archived(branch)
        require(retained or (n in tasks and tasks[n]['branch'] == branch), '请在原任务工作树操作')
        route = data['routes'].get(str(n))
        require(thread and route == dict(thread=thread, branch=branch), '当前聊天与任务归属不符，请先绑定')
    if cmd in ('report', 'import'):
        require(a.target in tasks, '找不到目标任务')
        parties(data, branch, tasks[a.target]['branch'])
        return report(data, branch, tasks[a.target]['branch'], a.key, a.level, a.sha, a.note, cmd == 'import')
    require(a.id in data['cases'], '问题不存在')
    item = data['cases'][a.id]
    parties(data, item['source'], item['target'])
    update(item, branch, a.rev, a.action, a.sha, a.note)
    return 'ok'


def main():
    p = argparse.ArgumentParser(description=__doc__)
    sub = p.add_subparsers(dest='cmd', required=True)
    sub.add_parser('kimi-id', help='无宿主钩子时为当前独立聊天生成一次性本地代号')
    sub.add_parser('kimi-start', help='从主线创建工作树并在线领取首批任务').add_argument('issue', type=int)
    for cmd in ('list', 'inbox', 'due', 'show', 'gate', 'bind', 'sent', 'report', 'import', 'reply'):
        s = sub.add_parser(cmd)
        if cmd in ('show', 'reply'):
            s.add_argument('id')
        if cmd == 'gate':
            s.add_argument('branch', nargs='?')
        if cmd in ('bind', 'sent'):
            s.add_argument('issue' if cmd == 'bind' else 'token', type=int if cmd == 'bind' else str)
            s.add_argument('thread')
        if cmd == 'import':
            s.add_argument('source', type=int)
        if cmd in ('report', 'import'):
            s.add_argument('target', type=int)
            s.add_argument('key')
            s.add_argument('level', choices=('block', 'note'))
        if cmd == 'reply':
            s.add_argument('rev', type=int)
            s.add_argument('action', choices=RESPONSES + RESULTS)
        if cmd in ('report', 'import', 'reply'):
            s.add_argument('sha')
            s.add_argument('note')
    args = p.parse_args()
    if args.cmd == 'kimi-id':
        import secrets
        print('kimi:' + secrets.token_hex(32))
        return
    if args.cmd == 'kimi-start':
        from kimi import start
        start(args.issue, identity())
        return
    with ledger(args.cmd in ('bind', 'report', 'import', 'reply', 'sent')) as data:
        result = run(args, data)
    print(result if isinstance(result, str) else json.dumps(result, ensure_ascii=False))


if __name__ == '__main__':
    main()
