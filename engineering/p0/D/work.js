'use strict';

const $ = id => document.getElementById(id);
const icons = {
  plus: 'M12 5v14M5 12h14',
  send: 'M12 20V4m-7 7 7-7 7 7',
  chat: 'M20 11a8.5 8.5 0 0 1-8.5 8.5A10 10 0 0 1 8 19l-5 2 1.5-5A8.5 8.5 0 1 1 20 11z',
  board: 'M3 4h18v16H3zM9 4v16m6-16v16',
  agents: 'M15 8a4 4 0 1 1-8 0 4 4 0 1 1 8 0M3 20c0-7 15-7 15 0M18 5q5 3 0 6m1 4q3 1 3 5',
  folder: 'M3 5h7l2 2h9v12H3z',
  split: 'M3 4h18v16H3z M14 4v16',
  help: 'M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0M9 9a3 3 0 1 1 5 2.2Q12 12 12 14m0 3v.1',
  back: 'M20 12H4m7-7-7 7 7 7',
  tray: 'M3 13l4-9h10l4 9v7H3zM3 13h5l2 3h4l2-3h5',
  diff: 'M3 7h8m-4-4v8m6 6h8',
  clock: 'M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0M12 7v5l3 2',
  chevron: 'M9 6l6 6-6 6',
  fork: 'M6 20V4m-3 3 3-3 3 3M6 16c0-6 12-2 12-10m-3 1 3-3 3 3',
  unknown: 'M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0M12 8v5m0 3v.1',
  play: 'M7 4v16l12-8z'
};
const icon = name => `<svg class="icon" viewBox="0 0 24 24" aria-hidden="true"><path d="${icons[name]}"/></svg>`;
document.querySelectorAll('[data-icon]').forEach(el => el.insertAdjacentHTML('afterbegin', icon(el.dataset.icon)));

const agents = ['架构助手','前端','交互验证','编辑器','平台工程','质量检查'];
const models = {Codex:['GPT-5','GPT-5 mini'], OpenCode:['Qwen3','DeepSeek V3'], 'Claude Code':['Sonnet','Opus']};
const stages = ['进行中','待验收','已阻塞','已完成','未知'];
const views = ['主对话','任务看板','Agent 全景'];
const options = list => list.map(name => `<option>${name}</option>`).join('');
const esc = value => String(value).replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('>','&gt;');
const iconNames = ['chat','board','agents'];
const draft = $('draft');
const mobile = matchMedia('(max-width: 760px)');
const tasks = [];
function task(id, title, stage, who, client, body, space='Work', model=models[client][0]) {
  const t = {id,title,stage,who,client,body,space,model,log:[],rev:1,held:false};
  tasks.push(t);
  return t;
}
const enter = task('WK-42','输入框的回车行为',1,1,'Codex','两份报告等待同一决定');
task('WK-39','恢复草稿与光标',1,3,'Claude Code','重开文稿时，提示上一次编辑的位置。').rev = 2;
task('WK-45','合并会话时间线',0,4,'OpenCode','正在整理重复事件，已核对 3 组样例。');
task('AT-17','适配移动端导航',0,1,'Codex','正在检查 320px 窄窗。','Atlas');
task('WK-41','排查中文输入法误发',4,5,'OpenCode','09:24 已受理，09:26 断线。运行结果未知，未自动重试。');
const blocked = task('WK-43','补齐回车快捷键测试',2,5,'OpenCode','等待 WK-42 确定回车行为。');
task('WK-37','会话断线后的提示',3,2,'OpenCode','已验收第 1 版。断线时只显示最后一次回执。');
task('AT-12','统一侧栏图标',3,1,'Claude Code','已验收第 1 版。图标与键盘提示已对齐。','Atlas');
task('WK-46','核对离线交接记录',0,0,'Codex','正在比对两次重开的交接记录。');

const reports = [
  {name:'前端', choice:'回车发送', client:'Codex', evidence:'短消息少按一个组合键。写长段落时，用 Shift + 回车换行。'},
  {name:'交互验证', choice:'回车换行', client:'OpenCode', evidence:'多行草稿不易误发。发送要改用 ⌘ / Ctrl + 回车。'}
];
const outcomes = new Map();
const winner = () => reports.find(r => outcomes.get(r) === '已采纳');
let current = enter;
let report = 0;
let version = 'C';
let diffOpen = false;
let late = false;
let composing = false;
let page = 1;
let thread = '';
let mine = false;
let returnPoint;
const chats = new Map();
const drafts = new Map();
const selected = () => current === enter ? reports[report] : current;
const target = () => current === enter ? 'C 版 · ' + selected().name : current.id + ' · 第 ' + current.rev + ' 版';
const channel = t => t.space + ' / ' + agents[t.who];
const belongs = (t,key) => channel(t) === key || (t === enter && key === 'Work / 交互验证');
const visibleTasks = () => tasks.filter(t => $('project').value === '全部项目' || t.space === $('project').value);
const running = () => visibleTasks().filter(t => t.stage === 0).at(-1);
const pending = () => (page === 1 ? visibleTasks() : tasks).filter(t => t.stage === 1 && !t.held);
const status = t => t.held ? '已暂缓' : t === enter && t.stage === 1 ? '待决定' : stages[t.stage];
const avatar = i => `<i class="avatar a${i}">${agents[i][0]}</i>`;
const dot = t => `<i class="dot s${t.stage}"></i>`;
const label = t => `<span class="status">${dot(t)}${status(t)}</span>`;
function point() {
  return {text:draft.value, start:draft.selectionStart, end:draft.selectionEnd,
    direction:draft.selectionDirection, scroll:draft.scrollTop};
}
function restore(p, focus=true) {
  if (draft.value !== p.text) draft.value = p.text;
  if (focus) draft.focus({preventScroll:true});
  draft.setSelectionRange(p.start,p.end,p.direction);
  draft.scrollTop = p.scroll;
}
function route(agent, client, model) {
  $(agent).innerHTML = options(agents);
  $(client).innerHTML = options(Object.keys(models));
  $(client).onchange = () => { $(model).innerHTML = options(models[$(client).value]); };
  $(client).onchange();
}
route('agent','client','model');
route('assignee','runtime','engine');
// Director is a presentation of the same home chat. No duplicate transcript,
// entry field, model picker or message delivery path lives in the face.
const embedded = window.parent !== window && location.hash === '#director';
const topics = {
  art: {title:'湖上的帆船', lead:'插图已经画好。', note:'可以试着调整构图，或告诉我想改哪里。', source:'插图草稿 · 第 1 版'},
  chat: {title:'小林的消息', lead:'小林想比较下午讨论的两个方案。', note:'要我先整理一份对照吗？', source:'小林 · 模拟消息'},
  run: {title:'缓存更新检查', lead:'缓存检查需要核对一处失效策略。', note:'可以先读完这一段，再查看细节。', source:'后台任务 · 本地样例'},
  ask: {title:'阅读插问', lead:'想从哪里开始？', note:'可以问我「为什么缩小后会看不清水纹？」', source:'阅读现场 · 本地选段'}
};
let topic = 'art';
let excerpt = '';
let mode = '';
let refreshPicker;
const keyFor = key => key || (embedded ? JSON.stringify([topic,excerpt]) : '');
const emit = (type,value) => window.parent.postMessage({type,value},'*');
const densityNames = {low:'精简', auto:'按需', high:'完整'};

function introduction() {
  const item = topics[topic];
  const shown = topic === 'art' ? '<img class="artwork" src="face/lake.svg" alt="远山与帆船">' : '';
  return shown + (excerpt ? '<blockquote id="quote">'+esc(excerpt)+'</blockquote>' : '') +
    '<p class="lead">'+item.lead+' <span class="aside">'+item.note+'</span></p>' +
    '<small class="extra">'+item.source+' · 仅本页可见</small>';
}

function directorReply(text) {
  const level = /^(只看重点|精简一点|少显示一些)[。！]?$/.test(text) ? 'low' :
    /^(显示全部|显示更多|多显示一些)[。！]?$/.test(text) ? 'high' :
    /^(恢复默认|按需显示)[。！]?$/.test(text) ? 'auto' : '';
  if (level) {
    emit('work-density',level);
    return '已切换到「'+densityNames[level]+'」。本页内生效。';
  }
  if (topic === 'ask') return '试着把帆船看作一块亮色。缩小后，两道相邻的水纹先混在一起，船帆的大轮廓仍然清楚。这就是高频细节先消失的例子。';
  if (topic === 'art') return '这条修改意见已留在插图草稿旁。原图保持不变，没有发起新的生成。';
  if (topic === 'chat') return '已记下整理要求。还需要两份方案的内容，没有向小林发送消息。';
  return '已记下检查要求。没有启动新任务，也没有改动缓存。';
}

function installDirector() {
  document.body.classList.add('director');
  draft.value = '';
  const tools = document.querySelector('.tools');
  const picker = document.createElement('button');
  picker.id = 'picker';
  picker.setAttribute('aria-label','选择 Agent、执行环境和模型');
  picker.setAttribute('aria-expanded','false');
  const hint = document.createElement('small');
  hint.id = 'shortcut';
  hint.textContent = /Mac/.test(navigator.platform) ? '⌘ ↵' : 'Ctrl ↵';
  tools.prepend(picker);
  tools.insertBefore(hint,tools.lastElementChild);
  function routes(open) {
    tools.classList.toggle('editing',open);
    picker.setAttribute('aria-expanded',String(open));
    picker.textContent = open ? '完成' : $('client').value;
    if (!open) picker.insertAdjacentHTML('beforeend',icon('chevron'));
    picker.title = [$('agent').value,$('client').value,$('model').value].join(' / ');
  }
  picker.onclick = () => routes(!tools.classList.contains('editing'));
  refreshPicker = () => routes(false);
  refreshPicker();
  // Follow a reply through size changes unless the reader scrolled back.
  const view = $('viewport');
  let pinned = true;
  view.addEventListener('scroll', () => {
    pinned = view.scrollHeight - view.scrollTop - view.clientHeight < 4;
  });
  const follow = new ResizeObserver(() => {
    if (page === 0 && pinned && view.clientHeight) view.scrollTop = view.scrollHeight;
  });
  follow.observe(view);
  follow.observe($('view'));
  document.addEventListener('pointerdown', event => {
    emit('work-touch');
    if (!tools.contains(event.target)) routes(false);
  });
  document.addEventListener('keydown', event => {
    if (event.isComposing || composing || event.keyCode === 229) return;
    emit('work-touch');
    if (event.key !== 'Escape' || document.querySelector('dialog[open]')) return;
    if (tools.classList.contains('editing')) {
      routes(false);
      draft.focus();
    } else emit('work-escape');
  });
  window.addEventListener('message', event => {
    const data = event.data;
    if (event.source !== window.parent || data?.type !== 'work-view' ||
        !Object.hasOwn(topics,data.topic) || !Object.hasOwn(densityNames,data.density) ||
        typeof data.quote !== 'string') return;
    const atEnd = view.scrollHeight - view.scrollTop - view.clientHeight < 4;
    const changed = topic !== data.topic || excerpt !== data.quote;
    const showChat = data.mode === 'compact' || data.mode === 'full';
    const opening = showChat && mode !== 'compact' && mode !== 'full';
    if (changed) {
      saveThread();
      topic = data.topic;
      excerpt = data.quote.slice(0,240);
      loadThread('');
    }
    if (mode === 'full' && data.mode !== 'full') {
      document.querySelectorAll('dialog[open]').forEach(dialog => dialog.close());
      document.body.classList.remove('menu');
    }
    mode = data.mode;
    document.body.dataset.density = data.density;
    document.body.classList.toggle('compactChat',mode === 'compact');
    if (!showChat) return;
    if (changed || opening || (mode === 'compact' && (page !== 0 || thread))) {
      switchThread('');
      page = 0;
      document.body.classList.remove('menu');
      render();
      $('viewport').scrollTop = $('viewport').scrollHeight;
    }
    routes(false);
    if (page === 0 && atEnd) view.scrollTop = view.scrollHeight;
    if (data.focus && !document.querySelector('dialog[open]')) draft.focus({preventScroll:true});
  });
  emit('work-ready');
}

function switchThread(key) {
  if (thread === key) return;
  saveThread();
  loadThread(key);
}
function saveThread() {
  drafts.set(keyFor(thread),{...point(),agent:$('agent').selectedIndex,client:$('client').value,model:$('model').value});
}
function loadThread(key) {
  thread = key;
  const saved = drafts.get(keyFor(key));
  const t = tasks.find(t => belongs(t,key));
  $('agent').selectedIndex = saved?.agent ?? (key ? agents.indexOf(key.split(' / ')[1]) : 0);
  $('client').value = saved?.client ?? (t === enter && $('agent').selectedIndex === 2 ? 'OpenCode' : t?.client || 'Codex');
  $('client').onchange();
  if (saved) $('model').value = saved.model;
  refreshPicker?.();
  restore(saved || {text:'',start:0,end:0,scroll:0}, false);
  $('notice').textContent = '本地模拟 · 不会发送';
}
function navigation() {
  $('nav').innerHTML = views.map((v,i) => `<button data-page="${i}" aria-pressed="${page === i && !thread}">${icon(iconNames[i])}${v}</button>`).join('');
  $('threads').innerHTML = ['Work','Atlas'].map(space => {
    const keys = [...new Set(tasks.filter(t => t.space === space).map(channel))];
    return `<h4>${icon('folder')}${space}</h4>` + keys.map(key => {
      const group = tasks.filter(t => belongs(t,key));
      const active = [1,2,4,0,3].map(stage => group.find(t => t.stage === stage)).find(Boolean);
      return `<button data-thread="${key}" aria-pressed="${key === thread}" aria-label="${key}">${key.split(' / ')[1]}${dot(active)}</button>`;
    }).join('');
  }).join('');
}
function card(t) {
  const special = t === enter && t.stage === 1;
  const desc = special ? '2 份报告 · 意见冲突' : t.body;
  return `<button class="card" data-task="${t.id}">
    <small>${t.id} ${t.space === 'Atlas' ? ' · Atlas' : ''}${t.held ? '<em>已暂缓</em>' : special ? '<em>待决定</em>' : ''}</small>
    <strong>${esc(t.title)}</strong>
    <span class="desc">${esc(desc)}</span>
    <span class="owner">${avatar(t.who)}${special ? avatar(2) : ''}${special ? '前端、交互验证' : agents[t.who]}<small>${special ? 'C 版' : t.client}</small></span>
  </button>`;
}
function board() {
  const tasksHere = visibleTasks();
  const columns = (mine ? [1] : [0,1,2,3]).map(i => {
    const group = tasksHere.filter(t => t.stage === i);
    return `<section class="lane"><h3>${dot({stage:i})}${stages[i]} <span>${group.length}</span></h3>
      <div class="stack">${group.map(card).join('') || '<small class="empty">暂无任务</small>'}</div></section>`;
  }).join('');
  const unknown = tasksHere.filter(t => t.stage === 4).map(t => `<button class="lost" data-task="${t.id}">${icon('unknown')}<b>状态未知</b> <span>${t.id}　${esc(t.title)}</span><small>已受理后断线 · 未重试</small>${icon('chevron')}</button>`).join('');
  return `<div class="lanes ${mine ? 'only' : ''}">${columns}</div>${mine ? '' : unknown}`;
}
function agentView() {
  return agents.map((name,i) => {
    const group = tasks.filter(t => t.who === i || (t === enter && i === 2));
    return `<section class="person"><h3>${avatar(i)}${name}</h3><div>${group.map(t =>
      `<button class="line" data-task="${t.id}"><small>${t.space} / ${t === enter && i === 2 ? 'OpenCode' : t.client}</small><b>${esc(t.title)}</b>${label(t)}</button>`).join('')}</div></section>`;
  }).join('');
}
function chat() {
  const list = thread ? tasks.filter(t => belongs(t,thread)) : tasks.filter(t => t.stage === 1 && !t.held);
  const text = thread ? '这个会话关联的任务' : list.length ? '有 ' + list.length + ' 项交付等你验收。' : '目前没有需要你验收的交付。';
  const intro = embedded && !thread ? introduction() : `<p>${text}</p>${list.map(t =>
    `<button class="line" data-task="${t.id}"><small>${t.id}</small><b>${esc(t.title)}</b>${label(t)}</button>`).join('')}`;
  return `<section class="chat">${intro}
    ${(chats.get(keyFor(thread)) || []).map(m => `<div class="bubble">${esc(m.text)}</div>
      <div class="answer"${embedded ? ' tabindex="0"' : ''}><small>${m.route}<span class="extra"> · ${m.time}</span></small><p>${esc(m.reply)}</p></div>`).join('')}</section>`;
}
function render() {
  navigation();
  $('title').textContent = thread || (embedded && page === 0 ? topics[topic].title : views[page]);
  $('to').textContent = thread || '主对话';
  $('filters').hidden = page !== 1;
  $('advance').hidden = mine || !running();
  $('advance').title = running() ? '模拟交付 ' + running().id + ' · ' + running().title : '';
  $('mine').setAttribute('aria-pressed',mine);
  $('view').innerHTML = [chat,board,agentView][page]();
}
function navigate(index, key='') {
  switchThread(key);
  page = index;
  document.body.classList.remove('menu');
  render();
  $('viewport').scrollTop = index === 0 ? $('viewport').scrollHeight : 0;
  if (!index) restore(point());
}
function send() {
  const text = draft.value.trim();
  if (!text) return draft.focus();
  const route = [$('agent').value,$('client').value,$('model').value].join(' / ');
  const list = chats.get(keyFor(thread)) || [];
  const related = tasks.filter(t => (t.who === $('agent').selectedIndex || (t === enter && $('agent').selectedIndex === 2)) && (!thread || t.space === thread.split(' / ')[0]));
  const time = new Date().toLocaleTimeString('zh-CN',{hour:'2-digit',minute:'2-digit'});
  list.push({text,route,time,reply:embedded && !thread ? directorReply(text) : '模拟回执 · 只收到本条消息。' + (related.length ?
    '当前任务：' + related.map(t => t.title + '（' + status(t) + '）').join('、') : '当前没有关联任务。')});
  chats.set(keyFor(thread),list);
  draft.value = '';
  navigate(0,thread);
}
function create() {
  $('goal').value = '';
  $('space').value = thread ? thread.split(' / ')[0] : $('project').value === 'Atlas' ? 'Atlas' : 'Work';
  $('assignee').value = $('agent').value;
  $('runtime').value = $('client').value;
  $('runtime').onchange();
  $('engine').value = $('model').value;
  $('create').showModal();
  $('goal').focus();
}
$('dispatch').onsubmit = event => {
  event.preventDefault();
  const title = $('goal').value.trim();
  if (!title) return $('goal').focus();
  const space = $('space').value;
  const id = (space === 'Atlas' ? 'AT-' : 'WK-') + (50 + tasks.length);
  const t = task(id,title,0,$('assignee').selectedIndex,$('runtime').value,
    '已受理 · 仅本条委托',space,$('engine').value);
  $('create').close();
  mine = false;
  $('project').value = '全部项目';
  navigate(1);
  reveal(t);
};
function reveal(t) {
  const el = document.querySelector('[data-task="'+t.id+'"]');
  el?.scrollIntoView({block:'nearest'});
  el?.focus({preventScroll:true});
  el?.classList.add('changed');
}
function delta() {
  if (!diffOpen) return '';
  if (current !== enter && (current !== tasks[1] || current.rev !== 2)) return '<div class="diff"><del>− 未提交</del><ins>+ ' + esc(current.body) + '</ins></div>';
  if (current === tasks[1] && current.rev === 2) return '<div class="diff"><del>−  已恢复</del><ins>+  已回到上次编辑的第 3 行</ins></div>';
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
  const summary = picked ? 'C 版已采纳「' + picked.choice + '」 · ' + picked.name : 'C 版' + status(enter);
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
      <small>${r.name} · ${r.client}</small><strong>${r.choice}</strong>
      <span>${reportStatus(r)}</span></button>`).join('')}</div>
    <p>${selected().evidence}</p>
    <p class="test">${icon('clock')}C 版自动测试未到${late ? '，迟到的结果仅属 B 版' : ''}</p>`;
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
function reviewActions() {
  const locked = current.stage !== 1 || outcomes.get(selected()) === '已退回';
  return `<button data-act="diff" aria-expanded="${diffOpen}">${icon('diff')}${diffOpen ? '收起差异' : '查看差异'}</button>
    ${delta()}${locked ? '' : `<div class="actions">
    <button class="dark" data-act="accept">${current === enter ? '采纳建议' : '通过验收'}</button>
    <button data-act="reject">退回</button><button data-act="edit">提修改意见</button>
    <button data-act="later">${selected().held ? '恢复处理' : '暂缓'}</button></div>
    <small>${current === enter ? '采纳后解除 WK-43 阻塞。退回和暂缓只影响所选报告。' : '只记录当前版本的反馈。'}</small>`}`;
}
function detail(focus='#back') {
  const t = current;
  const owner = t === enter ? '输入框 / ' + version + ' 版' : agents[t.who] + ' / ' + t.client + ' / ' + t.model;
  let body = t === enter ? decision() : `<p>${esc(t.body)}</p>`;
  if (t !== enter && [1,3].includes(t.stage)) body = `<h3>第 ${t.rev} 版</h3>` + body;
  if (t.stage === 0 && t === enter) body = '<p>' + t.body + '</p>';
  if (t.stage === 0) body += '<button class="dark" data-act="deliver">模拟 Agent 交付</button>';
  if (t.stage === 2) body += '<button data-act="dependency">查看 WK-42</button>';
  if (version === 'C' && [1,3].includes(t.stage)) body += reviewActions();
  $('detail').innerHTML = `<div class="meta">${t.space} / ${t.id} ${label(t)}</div>
    <h2>${esc(t.title)}</h2><small>${owner}</small>${body}
    ${version === 'C' ? t.log.map(line => `<p class="log">${esc(line)}</p>`).join('') : ''}
    <p><small>本地模拟 · 未连接客户端</small></p>`;
  $('next').disabled = !pending().some(task => task !== t);
  document.querySelector(focus)?.focus();
}
function inspect(t) {
  if (!$('panel').open) {
    returnPoint = point();
    $('panel').showModal();
  }
  current = t;
  report = reports.findIndex(r => outcomes.get(r) !== '已退回' && !r.held);
  if (report < 0) report = 0;
  version = 'C';
  diffOpen = false;
  detail();
  $('detail').scrollTop = 0;
}
function resume() {
  $('panel').close();
  if (!late) $('notice').textContent = '迟到测试已归入 B 版';
  late = true;
  restore(returnPoint);
}
function record(result, note='') {
  const t = current;
  const source = selected();
  t.log.unshift('模拟记录 · ' + target() + ' ' + result + ' ' + note);
  source.held = result === '已暂缓';
  outcomes.set(source,result === '恢复处理' ? '待验收' : result);
  if (t === enter) {
    t.held = reports.every(r => r.held || outcomes.get(r) === '已退回');
    if (reports.every(r => outcomes.get(r) === '已退回')) {
      t.held = false;
      t.stage = 0;
      t.body = '两份报告均退回，等待修订。';
    }
  } else if (result === '已退回' || result === '已提修改意见') {
    t.stage = 0;
    t.body = '按反馈修订第 ' + t.rev + ' 版。';
  }
  if (result === '已采纳') {
    t.stage = 3;
    t.held = false;
    if (t === enter) {
      t.body = 'C 版已采纳「' + source.choice + '」';
      blocked.stage = 0;
      blocked.body = '阻塞已解除，正核对「' + source.choice + '」。';
      t.log[0] += ' · WK-43 已恢复运行';
    }
  }
  $('notice').textContent = t.id + ' · ' + result;
  refreshTask();
}
function refreshTask() {
  // Animate only after a user action, and only for cards that actually moved.
  const previous = new Map([...document.querySelectorAll('.card')].map(el =>
    [el.dataset.task, el.getBoundingClientRect()]));
  render();
  if (!matchMedia('(prefers-reduced-motion: reduce)').matches) {
    for (const el of document.querySelectorAll('.card')) {
      const start = previous.get(el.dataset.task);
      if (!start) continue;
      const end = el.getBoundingClientRect();
      const x = start.left - end.left;
      const y = start.top - end.top;
      if (x || y) el.animate([{transform:'translate('+x+'px,'+y+'px)'},{transform:'none'}],
        {duration:340,easing:'cubic-bezier(.2,.8,.3,1)'});
    }
  }
  document.querySelector('[data-task="'+current.id+'"]')?.classList.add('changed');
  if ($('panel').open) {
    detail();
    $('detail').scrollTop = 0;
  } else {
    $('notice').textContent = current.id + ' 已交付 · 等你验收';
    document.querySelector('[data-task="'+current.id+'"]')?.scrollIntoView({block:'nearest'});
  }
}
function deliver() {
  if (current.stage !== 0) return;
  current.stage = 1;
  if (current === enter) {
    reports.forEach(r => { outcomes.delete(r); r.held = false; });
    current.body = '两份修订报告等待同一决定';
  } else {
    if (outcomes.has(current)) current.rev++;
    outcomes.delete(current);
    current.body = '已提交「' + current.title + '」的模拟结果，等待人工核对。';
  }
  current.log.unshift('模拟交付 · ' + target() + ' · 尚未验收');
  refreshTask();
}

const actions = {
  menu: () => document.body.classList.toggle(mobile.matches ? 'menu' : 'compact'),
  mine: () => { mine = !mine; render(); },
  new:create, send, deliver, back:resume,
  advance: () => {
    current = running();
    if (current) deliver();
  },
  cancel: () => $('create').close(),
  dependency: () => inspect(enter),
  next: () => inspect(pending().find(t => t !== current)),
  diff: () => { diffOpen = !diffOpen; detail('[data-act="diff"]'); },
  accept: () => record('已采纳'),
  edit: () => feedback(true),
  reject: () => feedback(false),
  later: () => record(selected().held ? '恢复处理' : '已暂缓')
};
document.addEventListener('click',event => {
  const btn = event.target.closest('button');
  if (!btn) return;
  const d = btn.dataset;
  if (d.act) actions[d.act]();
  if (d.page !== undefined) navigate(Number(d.page));
  if (d.thread) navigate(0,d.thread);
  if (d.task) inspect(tasks.find(t => t.id === d.task));
  if (d.report !== undefined) {
    report = Number(d.report);
    detail('[data-report="'+report+'"]');
  }
  if (d.version) {
    version = d.version;
    detail('[data-version="'+version+'"]');
  }
});
$('project').onchange = render;
$('panel').oncancel = event => { event.preventDefault(); resume(); };
document.addEventListener('compositionstart', () => composing = true);
document.addEventListener('compositionend', () => composing = false);
document.addEventListener('keydown', event => {
  if (event.isComposing || composing || event.keyCode === 229 || document.querySelector('dialog[open]')) return;
  if (event.key === 'Escape') document.body.classList.remove('menu');
  if (event.key !== 'Enter') return;
  if (event.altKey) {
    event.preventDefault();
    if (pending().length) inspect(pending()[0]);
    else $('notice').textContent = '当前范围没有待验收项';
  } else if ((event.metaKey || event.ctrlKey) && event.target === draft) {
    event.preventDefault();
    send();
  }
});
if (embedded) installDirector();
render();
draft.setSelectionRange(draft.value.length,draft.value.length);
