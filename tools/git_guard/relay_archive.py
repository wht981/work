"""Append independent evidence for an agreed deferral, preserving the original roles."""
from pathlib import Path
import re
import time

import relay
import sync
from flow.archive import preview
from guard import ancestor, require, value
from issues import number
from lifecycle import SHA


def main_head():
    main = relay.head('main')
    store = sync.common() / 'work-policy'
    require(value('branch', '--show-current') == 'main'
            and value('rev-parse', 'refs/remotes/origin/main') == main
            and Path(__file__).resolve().parents[2] == store / main,
            '须由同步后的主线规范在 main 运行')
    sync.verify_installation(store, main)
    return main


def scope(data, a):
    item = data['cases'].get(a.id)
    require(item and item['level'] == 'note' and len(item['events']) == a.rev
            and a.rev >= 3, '仅支持原版本的非阻塞反馈')
    deferred, decision = item['events'][-2:]
    old = decision['sha']
    require(deferred['action'] == 'defer' and decision['action'] == 'agree'
            and old == deferred['sha'] and SHA.fullmatch(old)
            and SHA.fullmatch(a.sha) and old != a.sha and ancestor(old, a.sha),
            '须为已同意延期且被新提交取代的原版本')
    branches = (item['source'], item['target'], a.fix)
    n = number(a.fix)
    require(len({number(b) for b in branches}) == 3 and SHA.fullmatch(a.landed)
            and all(re.search(rf'#{n}(?!\d)', e['note']) for e in (deferred, decision)),
            '须明确指定原双方记录中的后续修复工单与完整落地提交')
    return item, branches


def plan(data, a):
    item, branches = scope(data, a)
    actor = relay.identity()
    coordinator = data['routes'].get('0', {})
    operator = coordinator.get('thread', '')
    nominating = a.cmd == 'archive-nominate'
    reviewer = a.reviewer if nominating else actor
    require(relay.THREAD.fullmatch(operator) and coordinator.get('branch') is None
            and (not nominating or actor == operator), '仅主规划聊天可提名')
    relay.parties(data, *branches[:2], item)
    excluded = {operator}
    for branch in branches:
        excluded.update(relay.participants(data, branch, None if branch == a.fix else item))
    # A completed partial delivery may have changed branches before this case
    # existed, so the case history alone cannot identify all former authors.
    issues = {number(b) for b in branches}
    for retired, thread in data.get('retired', {}).items():
        if number(retired) in issues:
            excluded.add(thread)
    for entry in data.get('handoffs', []):
        if number(entry['branch']) in issues:
            excluded.update((entry['previous'], entry['successor']))
    require(relay.THREAD.fullmatch(reviewer) and reviewer not in excluded,
            '须由未参与原任务及后续修复的独立聊天复验')
    heads = {branch: relay.head(branch) for branch in branches}
    require(heads[item['target']] == a.sha, '目标已变化')
    return dict(reviewer=reviewer, operator=operator, main=main_head(), heads=heads,
                participants=preview.digest(sorted(excluded)),
                target=item['target'], fix=a.fix, landed=a.landed, rev=a.rev, original=preview.digest(item))


def proof(candidate):
    main = candidate['main']
    remote, pulls = preview.online_state()
    require(remote['main'] == main, '主线已变化')
    result = {}
    for branch, head in candidate['heads'].items():
        entries = pulls.get(branch, [])
        require(remote.get(branch) == head and all(p['state'] == 'closed' for p in entries),
                '远端分支不一致或有开放 PR')
        row = preview.inspect(branch, main, head, entries)
        require(row['delivery'] in ('squash', 'merged'), '需要完整合入、补丁一致与任务记录一致')
        issue = preview.api('issues/' + str(number(branch)))
        require(issue['number'] == number(branch) and issue['state'] == 'closed'
                and issue['state_reason'] == 'completed' and 'pull_request' not in issue,
                '三方工单都须已完成')
        result[branch] = dict(pr=row['pr'], landed=row['landed'])
    fix = candidate['landed']
    original = result[candidate['target']]['landed']
    require(result[candidate['fix']]['landed'] == fix and original != fix
            and ancestor(original, fix), '后续修复提交不匹配或早于原交付')
    return result


def execute(a):
    verifying = a.cmd == 'archive-verify'
    if verifying:
        evidence = relay.note(a.note)
    with relay.ledger() as data:
        candidate = plan(data, a)
        previous = data.get('nominations', {}).get(a.id)
        if verifying:
            require(previous and previous['plan'] == candidate, '须由指定复验者按原提名版本签回')
    # Never hold the shared ledger lock across network calls.
    try:
        receipts = proof(candidate)
    except preview.ERRORS as exc:
        raise SystemExit('归档复验缺少在线证据，保留原记录') from exc
    with relay.ledger(True) as data:
        nominations = data.setdefault('nominations', {})
        require(plan(data, a) == candidate and nominations.get(a.id) == previous,
                '版本、身份或提名变化，请重新核对')
        if verifying:
            require(previous['receipts'] == receipts, '合入证据变化，请重新提名')
            data['cases'][a.id]['events'].append(dict(
                action='agree', sha=a.sha, note=evidence,
                archive=dict(**previous, verified=int(time.time()))))
            del nominations[a.id]
            return '已补录独立复验，原延期记录保留'
        nominations[a.id] = dict(plan=candidate, receipts=receipts, nominated=int(time.time()))
        return '已提名，等待独立复验'
