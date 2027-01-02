"""Offline UI catalog checks. Live prototype inspection is explicit and read-only."""
import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys

HERE = Path(__file__).resolve().parent
SHA = re.compile('[0-9a-f]{40}')
PENDING = {'视觉参考', '打磨中', '待分工', '候选', '局部试验', '待组合', '需返工', '待本人试用'}


def require(ok, why):
    if not ok:
        raise ValueError(why)


def read(name):
    return json.loads((HERE / (name + '.json')).read_text())


def safe(path):
    return (path and not path.startswith('/') and '..' not in PurePosixPath(path).parts
            and re.fullmatch(r'[\w./-]+', path))


def affected(rows, seeds):
    result = set(seeds)
    require(result <= {r['id'] for r in rows}, '未登记的变更对象')
    while True:
        expanded = result | {r['id'] for r in rows if result.intersection(r['uses'])}
        if expanded == result:
            return sorted(result)
        result = expanded


def validate(rows, pins, history):
    ids = {r['id'] for r in rows}
    require(len(ids) == len(rows) and {'ChatComposer', 'SidebarList'} <= ids, '重复标识或遗漏已反馈对象')
    for key, pin in pins.items():
        require(SHA.fullmatch(pin['sha']) and pin['files'], '缺少来源版本或对象')
        require(pin['branch'] == 'main' if key == '13' else
                re.fullmatch(r'[a-z0-9]+/' + key + r'-[a-z0-9-]+', pin['branch']), '工单与来源分支不符')
        require(not pin['root'] or safe(pin['root']), '来源目录无效')
        for path, oid in pin['files'].items():
            require(safe(path) and SHA.fullmatch(oid), '文件引用无效')
    for r in rows:
        key = r['id']
        require(re.fullmatch('[A-Za-z][A-Za-z0-9]*', key) and r['layer'] in ('基础', '组件', '流程'), key)
        require(r['state'] in PENDING, '技术状态不能写入本人验收')
        for field in ('title', 'scope', 'except', 'scenario', 'negative', 'check', 'review'):
            require(isinstance(r.get(field), str) and r[field].strip(), key + ' 缺少 ' + field)
        files = pins[str(r['owner'])]['files']
        require(r['watch'] and all(p in files for p in [r['entry'], *r['watch']]), key + ' 入口或证据引用失效')
        require(isinstance(r['uses'], list) and set(r['uses']) <= ids, key + ' 存在未知依赖')
        require(not (set(r['uses']) & set(affected(rows, [key]))), key + ' 依赖成环')
    for d in history:
        require(d['id'] in ids and d['quote'].strip() and d['scope'].strip(), '反馈必须有对象、原话和范围')
        require(d['decision'] in ('视觉参考', '打磨中', '本人通过', '本人退回'), '未知决定')
        if d['version'] is not None:
            require(SHA.fullmatch(d['version']), '本人决定应绑定完整版本')
        if d['decision'] == '本人通过':
            require(d['version'] and d.get('evidence', '').strip(), '通过需本人明确证据和锁定版本')
    originals = {('SidebarList', '视觉参考', '我实际满意的是侧栏列表', '仅列表视觉参考'),
                 ('ChatComposer', '打磨中', '对话框我指的是底部的输入框，目前还在打磨。', '普通对话底部输入框')}
    require(originals <= {(d['id'], d['decision'], d['quote'], d['scope']) for d in history
                          if d['version'] is None}, '保留原始局部反馈，后续决定另行追加')


def git(*args):
    return subprocess.check_output(['git', '--no-lazy-fetch', *args], text=True).strip()


def inspect(rows, pins):
    changed = set()
    for owner, pin in pins.items():
        sha, root = pin['sha'], pin['root']
        tip = git('rev-parse', '--verify', 'refs/heads/' + pin['branch'])
        require(git('rev-parse', sha + '^{commit}') == sha, '来源提交缺失')
        for path, expected in pin['files'].items():
            require(git('rev-parse', sha + ':' + root + path) == expected, '锁定对象不匹配 ' + path)
        if owner == '9':
            sources = json.loads(git('show', sha + ':' + root + 'sync/sources.json'))
            for source in sources:
                r = next((r for r in rows if r['id'] == source['id']), None)
                require(r and source['issue'] == r['owner'], '与 #9 来源登记冲突')
                ref = pins[str(r['owner'])]
                require(source['branch'] == ref['branch'] and source['root'] + '/' == ref['root']
                        and set(source['watch']) <= set([r['entry'], *r['watch']]), '来源路径变化')
                record = 'ui/' + r['id'] + '.json'
                require(record in r['watch'], '组件契约漏检')
                obj = json.loads(git('show', ref['sha'] + ':' + ref['root'] + record))
                require(obj['id'] == r['id'] and obj['issue'] == r['owner'] and obj['entry'] == r['entry']
                        and obj['evidence'] and obj['limits'], '组件契约与索引不一致')
        paths = set(git('diff', '--no-renames', '--name-only', sha, tip, '--', root or '.').splitlines())
        for r in rows:
            if str(r['owner']) == owner and paths.intersection(root + p for p in [r['entry'], *r['watch']]):
                changed.add(r['id'])
    return affected(rows, changed)


def pending(rows, cases):
    # Only map a relay case to the component it actually concerns.
    result = {}
    for r in rows:
        for key in r.get('relay', []):
            item = cases.get(key)
            if not item:
                result[key] = '本机缺少反馈，待核对'
                continue
            event = item['events'][-1]
            head = git('rev-parse', '--verify', 'refs/heads/' + item['target'])
            if event['action'] not in ('pass', 'agree') or head != event['sha']:
                result[key] = affected(rows, [r['id']])
    return result


def render(rows, pins, history):
    digest = hashlib.sha256(json.dumps([rows, pins, history], sort_keys=True).encode()).hexdigest()
    out = ['# UI 组件与流程复验索引', '', '由 check.py 生成。来源版本仅供复跑，历史反馈不自动转移到新提交。',
           '登记内容摘要　' + digest,
           '技术检查、独立复核和本人试用分别记录。未记录本人通过的对象均未验收。', '', '## 本人反馈历史', '']
    for d in history:
        out.append('- **{} · {}**　“{}”　{}。{}'.format(d['id'], d['decision'], d['quote'], d['scope'],
                   d['version'] or '反馈版本待核对') + ('　依据　' + d['evidence'] if d.get('evidence') else ''))
    for r in rows:
        pin = pins[str(r['owner'])]
        targets = [x for x in affected(rows, [r['id']]) if x != r['id']]
        out.extend(['', '## {} · {} · {}'.format(r['layer'], r['title'], r['id']), '',
                    '- {}　{} #{} · {} · {}'.format(r['state'], '仅借用来源' if r['state'] == '待分工'
                                                 else '归属', r['owner'], pin['branch'], pin['sha']),
                    '- 试用入口　' + pin['root'] + r['entry'],
                    '- 范围　' + r['scope'] + '。排除　' + r['except'],
                    '- 正常　' + r['scenario'] + '。异常　' + r['negative'],
                    '- 技术证据　' + r['check'], '- 复核　' + r['review'],
                    '- 本人验收　' + ('见同版本局部决定' if any(
                        d['id'] == r['id'] and d['version'] == pin['sha'] and
                        d['decision'] in ('本人通过', '本人退回') for d in history) else '未记录此版本验收'),
                    '- 变更后连带复验　' + ('、'.join(targets) or '仅本项')])
    return '\n'.join(out) + '\n'


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--sources', action='store_true')
    parser.add_argument('--pending', action='store_true')
    parser.add_argument('--changed', nargs='+')
    parser.add_argument('--render', action='store_true')
    args = parser.parse_args()
    rows, pins, history = map(read, ('registry', 'sources', 'decisions'))
    validate(rows, pins, history)
    result = render(rows, pins, history)
    if args.render:
        print(result, end='')
        return
    require((HERE / 'INDEX.md').read_text() == result, '索引过期，请核对来源后重新生成')
    print('离线索引通过，共', len(rows), '项。未判定本人验收。')
    if args.pending:
        cases = json.loads(git('work', 'relay', 'list'))
        print('反馈待复验', pending(rows, cases))
    if args.sources or args.changed:
        targets = inspect(rows, pins) if args.sources else []
        print('变更待复验', affected(rows, [*targets, *(args.changed or [])]))
        if targets:
            sys.exit(1)


if __name__ == '__main__':
    try:
        main()
    except (ValueError, KeyError, OSError, subprocess.CalledProcessError) as error:
        sys.exit('来源或登记待核对 ' + str(error))
