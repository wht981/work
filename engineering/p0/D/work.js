'use strict';

const $ = id => document.getElementById(id);
const icons = {
  split: 'M3 4h18v16H3z M14 4v16',
  list: 'M4 6h1m4 0h11M4 12h1m4 0h11M4 18h1m4 0h11',
  help: 'M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0M9 9a3 3 0 1 1 5 2.2Q12 12 12 14m0 3v.1',
  book: 'M5 19V5a2 2 0 0 1 2-2h12v14H7a2 2 0 0 0 0 4h12v-4M9 3v14',
  pen: 'M4 16 16 4a2.8 2.8 0 0 1 4 4L8 20l-5 1zM14 6l4 4',
  back: 'M20 12H4m7-7-7 7 7 7',
  tray: 'M3 13l4-9h10l4 9v7H3zM3 13h5l2 3h4l2-3h5',
  diff: 'M3 7h8m-4-4v8m6 6h8',
  clock: 'M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0M12 7v5l3 2',
  check: 'M4 12l5 5L20 6',
  chevron: 'M9 6l6 6-6 6',
  fork: 'M6 20V4m-3 3 3-3 3 3M6 16c0-6 12-2 12-10m-3 1 3-3 3 3',
  unknown: 'M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0M12 8v5m0 3v.1',
  play: 'M7 4v16l12-8z'
};
const icon = name => `<svg class="icon" viewBox="0 0 24 24" aria-hidden="true"><path d="${icons[name]}"/></svg>`;
document.querySelectorAll('[data-icon]').forEach(el => el.insertAdjacentHTML('afterbegin', icon(el.dataset.icon)));

const items = [
  { project: 'Work / 前端', title: '回车应该发送还是换行？', state: '待决定', icon: 'fork' },
  { project: 'Work / 编辑器', title: '草稿恢复提示', state: '待验收', icon: 'check',
    body: '编辑器会话提交了第 2 版。重开文稿时，在光标下方短暂提示恢复位置。暂缓后沿用原提示。' },
  { project: 'Work / 兼容性', title: '输入法兼容调查', state: '未知', icon: 'unknown',
    body: '09:24 已确认受理，09:26 断线。是否仍在运行、是否已有结果都未知。没有自动重试。' },
  { project: 'Atlas / 前端', title: '移动端布局检查', state: '运行中', icon: 'play',
    body: '09:32 正在核对窄窗的按钮间距。Atlas 的前端会话独立运行，不受 Work 的回车选择影响。' }
];
const reports = [
  { name: '前端实现', choice: '回车发送', evidence: '短消息连续输入时，直接按回车少一次组合键。长段落需要用 Shift + 回车换行。' },
  { name: '交互验证', choice: '回车换行', evidence: '写多行草稿时，回车发送容易误发半句话。改用 ⌘ / Ctrl + 回车发送，需要重新熟悉快捷键。' }
];
const draft = $('draft');
const narrow = matchMedia('(max-width: 780px)');
let layout = narrow.matches ? 'closed' : 'side';
let current = 0;
let report = 0;
let version = 'C';
let diffOpen = false;
let late = false;
let savedScroll = 0;
let composing = false;
// Report outcomes stay separate. Only acceptance resolves the shared question.
const outcomes = new Map();
const history = [];
const selected = () => current === 0 ? reports[report] : items[current];
const target = () => current === 0 ? 'C 版 · ' + selected().name : '草稿恢复提示 · 第 2 版';
const winner = () => reports.find(r => outcomes.get(r) === '已采纳');

function state(i) {
  if (i !== 0) return outcomes.get(items[i]) || items[i].state;
  if (winner()) return '已决定';
  if (reports.every(r => outcomes.get(r) === '已退回')) return '待修订';
  if (reports.every(r => ['已退回','已暂缓'].includes(outcomes.get(r)))) return '已暂缓';
  return items[0].state;
}

function queueRow(item, i) {
  const status = state(i);
  return `<button class="row" aria-label="${item.project} ${item.title} ${status}" data-item="${i}" aria-pressed="${current === i}">
    ${icon(item.icon)}<span><small>${item.project}</small><b>${item.title}</b></span>
    <span class="badge" data-status="${status}">${status}</span>${icon('chevron')}
  </button>`;
}

function delta() {
  if (!diffOpen) return '';
  if (current === 1) return '<div class="diff"><del>−  已恢复</del><ins>+  已回到上次编辑的第 3 行</ins></div>';
  return `<div class="diff"><del>−  B　回车直接发送</del>
    <ins>+  C　选词中，回车只确认候选词</ins>
    <ins>+  C　结束选词后，${selected().choice}（建议）</ins></div>`;
}

function reportStatus(r) {
  const status = outcomes.get(r);
  if (winner() && winner() !== r && status !== '已退回') return '未选用';
  return status || '待验收';
}

function decision() {
  const picked = winner();
  const summary = picked ? 'C 版已采纳「' + picked.choice + '」 · ' + picked.name : 'C 版' + state(0);
  const heads = `<div class="versions"><div class="switch">
    <button data-version="B" aria-pressed="${version === 'B'}">B 旧版</button>
    <button data-version="C" aria-pressed="${version === 'C'}">C 当前</button>
    </div><span>${summary}</span></div>`;
  if (version === 'B') return heads + `<h3>历史版本 B · 只读</h3>
    <p>回车直接发送，未区分输入法选词状态。</p>
    <p class="test">${late ? 'B 版迟到的自动测试通过了 8 项，只覆盖英文输入。' : 'B 版自动测试尚未返回。'}</p>
    <p>这里的结果只适用于 B 版。切回 C 版查看两份建议。</p>`;
  return heads + `<div class="section-title"><b>两份报告</b><span class="conflict">${icon('fork')}意见冲突</span></div>
    <div class="reports">${reports.map((r,i) => `<button data-report="${i}" aria-pressed="${report === i}">
      <small>${r.name} · C</small><strong>${r.choice}</strong>
      <span>${reportStatus(r)}</span></button>`).join('')}</div>
    <p>${selected().evidence}</p>
    <p class="test">${icon('clock')}C 版自动测试未到${late ? '，迟到的结果仅属 B 版' : ''}</p>`;
}

function actions() {
  const result = outcomes.get(selected());
  const locked = (current === 0 && winner()) || ['已退回','已采纳'].includes(result);
  const compare = current === 0 ? 'B → C' : '第 1 → 2 版';
  return `<button class="toggle" data-action="diff" aria-expanded="${diffOpen}">
      ${icon('diff')}<span>${diffOpen ? '收起差异' : '查看差异'}</span><small aria-hidden="true">${compare}</small>
    </button>${delta()}` + (locked ? '' : `
    <div class="actions">
      <button class="primary" data-action="accept">${icon('check')}${current === 0 ? '采纳建议' : '采纳第 2 版'}</button>
      <button data-action="reject">退回</button>
      <button data-action="edit">提修改意见</button>
      <button data-action="later">${result === '已暂缓' ? '恢复处理' : '暂缓'}</button>
    </div>
    <small class="hint">${current === 0 ? '采纳会确定 C 版的回车行为。其余操作只针对所选报告。' : '反馈仅适用于第 2 版。'}</small>`);
}

function render(focus, reset = false) {
  document.body.dataset.layout = layout;
  for (const mode of ['side','hub']) $(mode).setAttribute('aria-pressed', mode === layout);
  const hub = layout === 'hub';
  $('queue').innerHTML = hub ? '<h2>集中验收</h2>' + items.map(queueRow).join('') : '';
  $('others').innerHTML = hub ? '' : '<h3>其他事项</h3>' +
    items.map((t,i) => i === current ? '' : queueRow(t,i)).join('');
  const item = items[current];
  $('scope').textContent = item.project;
  const status = state(current);
  $('detail').innerHTML = `<span class="badge" data-status="${status}">${status}</span>
    <h2>${item.title}</h2>` + (current === 0 ? decision() : '<p>' + item.body + '</p>') +
    (current < 2 && (current !== 0 || version === 'C') ? actions() : '');
  for (const entry of history.filter(e => e.item === current && version === 'C')) {
    const line = document.createElement('p');
    line.className = 'log';
    line.textContent = entry.text;
    $('detail').append(line);
  }
  if (reset) document.querySelector('.scroll').scrollTop = 0;
  if (focus) document.querySelector(focus)?.focus();
}

function updatePosition() {
  const lines = draft.value.slice(0, draft.selectionStart).split('\n');
  $('position').textContent = '第 ' + lines.length + ' 行，第 ' + (Array.from(lines.at(-1)).length + 1) + ' 列';
}
draft.onblur = () => { savedScroll = draft.scrollTop; };
draft.oninput = draft.onselect = draft.onkeyup = draft.onclick = updatePosition;
function show(mode) {
  if (document.activeElement === draft) draft.blur();
  layout = mode;
  render('#back', true);
}
function resume() {
  if (layout !== 'closed') {
    if (!late) $('notice').textContent = '迟到测试仅归入 B 版';
    late = true;
    layout = 'closed';
    render();
  }
  // Keep the native editor mounted so backward selections and undo history survive.
  draft.focus({preventScroll:true});
  draft.scrollTop = savedScroll;
  draft.scrollIntoView({block:'nearest'});
  updatePosition();
}

function record(result, comment = '') {
  if (result === '恢复处理') outcomes.delete(selected());
  else outcomes.set(selected(), result);
  const text = '模拟记录 · ' + target() + ' ' + result + (comment ? '　' + comment : '');
  history.unshift({item:current, text});
  $('notice').textContent = '本地模拟 · ' + result;
  render('#back', true);
}

function feedback(edit) {
  $('feedback-title').textContent = edit ? '提修改意见' : '退回这份交付';
  $('target').textContent = target();
  $('comment').required = edit;
  $('comment').value = '';
  $('comment').placeholder = edit ? '希望改哪里？' : '退回原因（选填）';
  $('confirm').textContent = edit ? '记录意见' : '确认退回';
  $('feedback').showModal();
  $('comment').focus();
}
$('feedback').querySelector('form').onsubmit = event => {
  event.preventDefault();
  const note = $('comment').value.trim();
  if ($('comment').required && !note) return $('comment').focus();
  $('feedback').close();
  record($('comment').required ? '已提修改意见' : '已退回', note);
};
$('cancel').onclick = () => $('feedback').close();
$('help').onclick = () => $('guide').showModal();
$('side').onclick = () => show('side');
$('hub').onclick = () => show('hub');
$('open').onclick = () => show('side');
$('back').onclick = resume;
document.querySelector('main').addEventListener('click', event => {
  const btn = event.target.closest('button');
  if (!btn) return;
  const data = btn.dataset;
  if (data.item !== undefined) {
    current = Number(data.item);
    version = 'C';
    diffOpen = false;
    render('#back', true);
  } else if (data.report !== undefined) {
    report = Number(data.report);
    render('[data-report="' + report + '"]');
  } else if (data.version) {
    version = data.version;
    render('[data-version="' + version + '"]');
  } else if (data.action === 'diff') {
    diffOpen = !diffOpen;
    render('[data-action="diff"]');
  } else if (data.action === 'accept') record('已采纳');
  else if (data.action === 'later') record(btn.textContent === '暂缓' ? '已暂缓' : '恢复处理');
  else if (data.action === 'reject' || data.action === 'edit') feedback(data.action === 'edit');
});
document.addEventListener('compositionstart', () => composing = true);
document.addEventListener('compositionend', () => composing = false);
document.addEventListener('keydown', event => {
  if (event.isComposing || composing || event.keyCode === 229 || document.querySelector('dialog[open]')) return;
  if (event.key === 'Escape' && layout !== 'closed') {
    event.preventDefault();
    resume();
  } else if (event.altKey && event.key === 'Enter') {
    event.preventDefault();
    show(layout === 'hub' ? 'hub' : 'side');
  }
});
narrow.onchange = () => {
  if (layout === 'side' && narrow.matches && document.activeElement === draft) {
    layout = 'closed';
    render();
  }
};
render();
draft.focus();
draft.setSelectionRange(draft.value.length, draft.value.length);
updatePosition();
