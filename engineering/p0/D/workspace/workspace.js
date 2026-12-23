'use strict';
const $ = id => document.getElementById(id);
const esc = value => String(value).replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('>','&gt;').replaceAll('"','&quot;');
const paths = {
 paper:'M4 4h13v15a2 2 0 0 0 2 2H6a2 2 0 0 1-2-2z M17 8h4v11a2 2 0 0 1-2 2M8 9h5M8 13h5M8 17h3',
 grip:'M5 10h.2M12 10h.2M19 10h.2M5 15h.2M12 15h.2M19 15h.2',
 stretch:'M6 10V5h5M18 14v5h-5M7 6l10 12',
 minus:'M5 12h14', tune:'M3 7h5m4 0h9M3 17h10m4 0h4M8 4h4v6H8zM13 14h4v6h-4z',
 bubble:'M4 5h16v12H9l-5 4zM8 11h8',
 rail:'M3 4h18v16H3z M10 4v16', left:'M15 5l-7 7 7 7', right:'M9 5l7 7-7 7', down:'M5 9l7 7 7-7',
 write:'M13 4H6a3 3 0 0 0-3 3v11a3 3 0 0 0 3 3h11a3 3 0 0 0 3-3v-6M9 15l1-4 9-9 3 3-9 9z',
 search:'M18 10a8 8 0 1 1-16 0 8 8 0 0 1 16 0m-2 6 6 6',
 tasks:'M3 6l2 2 4-5m3 3h9M3 14l2 2 4-5m3 3h9M12 20h9',
 tray:'M5 4h14l3 10v5a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1v-5zM2 14h6l2 3h4l2-3h6',
 folder:'M2 7V5a1 1 0 0 1 1-1h6l3 3h9a1 1 0 0 1 1 1v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2zM2 7v11',
 plus:'M5 12h14M12 5v14', send:'M12 20V4M5 11l7-7 7 7', close:'M5 5l14 14M5 19 19 5',
 help:'M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0M9 9a3 3 0 1 1 5 2.2Q12 12 12 14m0 3v.1',
 board:'M3 4h18v16H3zM9 4v16m6-16v16', list:'M3 5h1m4 0h13M3 12h1m4 0h13M3 19h1m4 0h13',
 chat:'M21 11a9 8.5 0 0 1-9 8.5c-1 0-3-.2-4-.7L3 21l1.3-5.4A9 8.5 0 1 1 21 11Z',
 arrow:'M5 19 19 5M7 5h12v12', check:'M4 12l5 5L20 6', clock:'M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0M12 6v6l4 2',
 link:'M10 14l4-4M8 11l-2 2a4 4 0 1 0 5 5l2-2m-2-8 2-2a4 4 0 1 1 5 5l-2 2',
 pause:'M8 5v14M16 5v14', pencil:'M3 21l2-6L17 3l4 4L9 19zM14 6l4 4',
 filter:'M3 6h18M6 12h12M9 18h6', more:'M4 12h.3m7.5 0h.3m7.6 0h.3',
 spark:'M12 2c1 6 4 9 10 10-6 1-9 4-10 10-1-6-4-9-10-10 6-1 9-4 10-10Z'
};
const icon = n => `<svg class="ic" viewBox="0 0 24 24" aria-hidden="true"><path d="${paths[n]}"/></svg>`;
const act = (name,id,inner,cls='',label='') => `<button type="button" class="${cls}" data-do="${name}" data-id="${id}" ${label?`title="${esc(label)}" aria-label="${esc(label)}"`:''}>${inner}</button>`;
const option = (v,t,is=false)=>`<option value="${v}" ${is?'selected':''}>${esc(t)}</option>`;
const byId = (items,id)=>items.find(i=>i.id===id);
const sess = id=>byId(sessions,Number(id));
const task = id=>byId(jobs,id);
const projectName = id=>byId(projects,id)?.name || '未归入项目';
const related = id=>jobs.filter(t=>t.links.includes(id));
const waiting = t=>t.status===2&&!t.held;
const mobile = matchMedia('(max-width: 780px)');
const rail = $('rail'), modal = $('modal'), draft = $('draft');
const expanded = new Set([1]);
let view = {sid:1};
let past = [], future = [], stack = [];
let mode = 'list', composition = false, lastProject = 1, newId = 100;
let toastTimer, origin, keyboardPreview, late = false;
const statusText = t=>t.held?'已暂缓':t.id==='WK-44'&&t.status===3?'结果未知':states[t.status];
const symbol = n=>`<i aria-hidden="true" class="state s${n}">${n===4?icon('check'):n===2?'•':n===3?'!':''}</i>`;
const avatar = n=>`<span class="avatar a${n}">${agents[n][0]}</span>`;
const short = title=>`<span class="clip">${esc(title)}</span>`;
const brand = '<i class="face" aria-hidden="true"></i>';
const buttons = document.querySelectorAll('[data-icon]');
for (const b of buttons) b.insertAdjacentHTML('afterbegin',icon(b.dataset.icon));
if (!/Mac/.test(navigator.platform)) document.querySelector('kbd').textContent='Ctrl K';

function toast(text) {
  $('toast').textContent=text;
  $('toast').classList.add('on');
  clearTimeout(toastTimer);
  toastTimer=setTimeout(()=>$('toast').classList.remove('on'),2600);
}
function sidebar() {
  $('count').textContent=jobs.filter(waiting).length || '';
  $('review').classList.toggle('selected',!!view.mine);
  $('tasks').classList.toggle('selected',!view.sid&&!view.brief&&!view.mine);
  if(window.listTrial){
    window.listTrial.sidebar();
    window.listDock?.updateSessions();
    return;
  }
  const rows = id=>sessions.filter(s=>s.project===id).sort((a,b)=>(b.order||0)-(a.order||0)).map(s=>{
    const tasks=related(s.id);
    const pending=tasks.some(waiting), running=tasks.some(t=>t.status===1);
    const unknown=tasks.some(t=>t.id==='WK-44'&&t.status===3);
    const mark = s.draft ? icon('pencil') : pending ? '<b class="signal review"></b>' : running ? '<b class="signal running"></b>' : unknown ? '<b class="signal lost"></b>' : s.time;
    const hint = s.draft?'有草稿':pending?'待验收':running?'进行中':unknown?'结果未知':s.time;
    return act('session',s.id,short(s.title)+`<small title="${hint}">${mark}</small>`,'session'+(s.id===view.sid?' selected':''),s.title+' · '+hint);
  }).join('');
  const old=$('tree').scrollTop;
  $('tree').innerHTML=`<div class="caption">项目${act('newProject','',icon('plus'),'tiny','新建项目')}</div>`+
    projects.map(p=>`<section class="group">
    <div class="folder">
      <button data-do="fold" data-id="${p.id}" aria-expanded="${expanded.has(p.id)}">${icon('right')}${icon('folder')}${short(p.name)}</button>
      <span>${act('scoped',p.id,icon('tasks'),'tiny',p.name+' 的任务')}${act('newChat',p.id,icon('plus'),'tiny','在 '+p.name+' 新建会话')}</span>
    </div>
    ${expanded.has(p.id)?`<div class="children">${rows(p.id)||act('newChat',p.id,'＋ 新建会话','session muted')}</div>`:''}</section>`).join('')+
    `<div class="caption">其他会话</div>${rows(0)}`;
  $('tree').scrollTop=old;
  window.listDock?.updateSessions();
}
function menu(open) {
  document.body.classList.toggle('drawer',open);
  rail.inert=mobile.matches&&!open&&(!document.body.dataset.shape||document.body.dataset.shape==='dock');
  document.querySelector('main').inert=open;
  if(open) rail.querySelector('button').focus();
}
mobile.onchange=()=>menu(false);
function save() {
  if(view.sid) {
    const s=sess(view.sid);
    s.draft=draft.value;
    s.range=[draft.selectionStart,draft.selectionEnd,draft.selectionDirection];
    s.scroll=draft.scrollTop;
    view.y=$('log').scrollTop;
  } else {
    if(view.brief){view.y=$('brief').scrollTop;return;}
    view.y=$('collection').scrollTop;
    view.x=$('collection').scrollLeft;
  }
}
function canSendDraft(){
  return !!draft.value.trim()&&(!window.listTrial||!!window.listTrial.composer?.available(sess(view.sid)));
}
function restoreDraft(focus=true) {
  const s=sess(view.sid);
  if(draft.value!==s.draft) draft.value=s.draft;
  window.listTrial?.composer?.restore(s);
  if(focus) draft.focus({preventScroll:true});
  draft.setSelectionRange(...s.range);
  draft.scrollTop=s.scroll;
  $('send').disabled=!canSendDraft();
}
function go(to,history=true) {
  save();
  window.queuePanel?.navigate(to);
  if(history){past.push({...view}); future=[];}
  view=to;
  menu(false);
  if(view.sid) {
    window.listTrial?.revealSession(view.sid);
    lastProject=sess(view.sid).project;
    expanded.add(lastProject);
  } else if(view.project) lastProject=view.project;
  render();
  window.listDock?.navigated();
  if(view.sid) {
    restoreDraft();
    rail.querySelector('.session.selected')?.scrollIntoView({block:'nearest'});
  } else if(view.brief)$('brief').focus({preventScroll:true});
  else document.querySelector('#modes button.active').focus({preventScroll:true});
}
function travel(back=true) {
  const from=back?past:future;
  if(!from.length) return;
  const to=from.pop();
  (back?future:past).push(view);
  go(to,false);
}
function render() {
  sidebar();
  $('back').disabled=!past.length;
  $('forward').disabled=!future.length;
  $('chat').hidden=!view.sid;
  $('desk').hidden=!!view.sid||!!view.brief;
  $('brief').hidden=!view.brief;
  if(view.sid) chatView();
  else if(view.brief)window.bulletin.paint();
  else taskView();
  window.queuePanel?.refresh();
  window.listDock?.refresh();
}
function jobRow(t) {
  return act('detail',t.id,`${symbol(t.status)}${short(t.title)}<span class="meta">${t.id}</span><span class="status">${statusText(t)}</span>${icon('right')}`,'jobrow');
}
function chatView() {
  const s=sess(view.sid), group=related(s.id);
  $('title').innerHTML=`<span class="crumb">${esc(projectName(s.project))}<em>/</em></span>${short(s.title)}`;
  $('actions').innerHTML=act('links','',icon('link')+'关联任务 <span>'+group.length+'</span>','soft')+
    act('rename','',icon('more'),'tiny','重命名会话');
  const history=s.messages.map((m,i)=>{
    const coordination=s.id===1&&i===0&&window.listTrial?.coordination();
    const inline = i===0&&group.length;
    const author=window.listTrial?.composer?.author(m)??((m.agent===0?brand:avatar(m.agent))+agents[m.agent]);
    return `<div class="ask">${m.reference?'<small class="quoted">'+esc(m.reference)+'</small>':''}${esc(m.question)}</div>
      <div class="author">${author}<small>${m.time}</small></div>
      ${coordination||`<p>${esc(m.answer)}</p>${inline?`<div class="linked">${group.map(jobRow).join('')}</div>`:''}
      ${s.id===1&&i===0?`<p class="follow">${task('WK-42').status===4?'快捷键说明已解除阻塞。':'两份回车建议都针对 C 版。'} 输入法调查失联，${act('detail','WK-44','查看最后进展'+icon('arrow'),'text')}</p>`:''}
      `}<small class="source">${esc(m.client)} · ${esc(m.model)}${m.effort?' · '+esc(m.effort):''} · 模拟回复</small>`;
  }).join('');
  $('stream').innerHTML=history||`<div class="empty">${brand}<h2>${esc(s.title)}</h2>${group.length?group.map(jobRow).join(''):'从这里开始一段对话。'}</div>`;
  if(!window.listTrial?.composer){
    $('route').innerHTML=(s.direct?'直接对话':agents[s.agent])+'<span>·</span>'+s.client+icon('down');
    $('route').title=s.client+' / '+s.model;
  }
  restoreDraft(false);
  $('log').scrollTop=view.y??$('log').scrollHeight;
}
function send() {
  if(!canSendDraft()||composition) return;
  const s=sess(view.sid), text=draft.value.trim();
  if(window.listTrial&&!window.listTrial.composer.submit(s,text))return;
  const group=related(s.id);
  const reply=window.listTrial?.composer?.reply(s);
  const answer=reply?.answer??(group.length ? group.map(t=>t.id+' '+t.title+' · '+statusText(t)).join('。')+'。' :
    '已在本会话记录这条消息。需要持续跟进时，可以用输入框左下角的加号创建任务。');
  s.messages.push({...reply,question:text,answer,time:'刚刚',client:s.client,agent:s.agent,model:s.model});
  if(s.fresh){s.title=text.slice(0,24);s.fresh=false;}
  s.time='刚刚';s.order=Date.now();
  s.draft=''; s.range=[0,0,'none']; s.scroll=0;
  delete view.y;
  render();restoreDraft();
}

function projectChoices(current,all=false) {
  return (all?option(-1,'全部项目',current===-1):'')+
    projects.map(p=>option(p.id,p.name,current===p.id)).join('')+option(0,'未归入项目',current===0);
}
function taskView(){
  $('title').textContent=view.mine?'待我处理':'任务';
  $('actions').replaceChildren();
  $('filters').innerHTML=`<div id="modes">${act('list','',icon('list')+'列表',mode==='list'?'active':'')}${act('board','',icon('board')+'看板',mode==='board'?'active':'')}</div>
    <div class="right"><label>${icon('folder')}<select id="scope" aria-label="任务项目">${projectChoices(view.project,true)}</select></label>
    ${view.mine?'':`<label>${icon('filter')}<select id="state" aria-label="任务状态">${option(-1,'全部状态',view.state===-1)}${states.map((x,i)=>option(i,x,view.state===i)).join('')}</select></label>`}</div>`;
  const collection=$('collection');
  const filtered=jobs.filter(t=>(view.project===-1||t.project===view.project)&&
    (view.mine?waiting(t):view.state===-1||t.status===view.state));
  const board=mode==='board';
  collection.className=mode;
  const order=board?[0,1,2,3,4]:[2,1,3,0,4];
  collection.innerHTML=order.map(n=>{
    const arr=filtered.filter(t=>t.status===n);
    if(!arr.length&&(!board||view.state!==-1||view.mine&&n!==2))return '';
    return `<section class="lane"><h3>${symbol(n)}${states[n]}<small>${arr.length}</small></h3>
       ${arr.map(t=>act('detail',t.id,`<span class="code">${t.id}</span>
       <strong>${esc(t.title)}</strong>
       ${t.held||t.id==='WK-44'||(t.id==='WK-42'&&t.status===2)?`<small class="flag">${t.held?'已暂缓':t.id==='WK-44'?'结果未知':'意见分歧'}</small>`:''}
       <span class="project">${esc(projectName(t.project))}</span>
       <span class="assoc">${icon('chat')}${t.links.length}</span>
       <span class="owner">${avatar(t.owner)}<span>${agents[t.owner]}</span></span>`,'ticket')).join('')||'<div class="noitems">暂无任务</div>'}</section>`;
  }).join('');
  if(!filtered.length) collection.innerHTML=`<div class="empty">${icon('tasks')}<h2>${view.mine?'这里没有待处理项':'未找到符合条件的任务'}</h2>${act('tasks','','查看全部任务','soft')}</div>`;
  collection.scrollLeft=view.x||0;collection.scrollTop=view.y||0;
}
const openDesk=(project=-1,mine=false)=>go({project,mine,state:-1});
function openPage(item) {
  if(!modal.open) {
    save();
    origin=document.activeElement;
    keyboardPreview=origin.matches('#rail[data-preview] #arrivals .tinyRow:focus-visible');
    stack=[];
  }
  stack.push(item);
  showPage();
}
function closeModal(restore=true) {
  modal.close();
  stack=[];
  if(!restore)return;
  if(window.queuePanel?.resume()){
    if(window.listTrial&&mobile.matches&&document.body.classList.contains('drawer'))menu(false);
    if(window.listTrial&&view.sid&&window.listTrial.fromDraft)restoreDraft();
    return;
  }
  window.queuePanel?.refresh();
  if(view.sid)restoreDraft();
  else if(keyboardPreview&&window.listDock?.resumePreview(origin))return;
  else if(view.brief&&(!origin?.isConnected||origin.closest('[inert]')))$('brief').focus({preventScroll:true});
  else if(origin?.isConnected)origin.focus({preventScroll:true});
  else document.querySelector('#modes .active')?.focus({preventScroll:true});
}
function pop() {
  if(stack.length<=1)return closeModal();
  stack.pop();showPage();
}
const note = txt=>`<p class="hint">${esc(txt)}</p>`;
function sessionRow(s) {
  return act('session',s.id,`${icon('chat')}<span>${short(s.title)}<small>${esc(projectName(s.project))} · ${s.direct?'直接对话':agents[s.agent]} · ${s.client}</small></span>${icon('arrow')}`,'jump');
}
function showPage() {
  const page=stack.at(-1);
  const {kind,id}=page, s=sess(view.sid);
  let title='',body='',foot='';
  const actions=label=>act('pop','','取消')+`<button class="primary" type="submit">${label}</button>`;
  const field=(label,placeholder,value='')=>`<label>${label}<input id="field" required maxlength="68" value="${esc(value)}" placeholder="${placeholder}" autofocus></label>`;
  const pick=project=>`<label>项目<select id="chooseProject">${projectChoices(project)}</select></label>`;
  const custom=window.listTrial?.dialog(page);
  if(custom)({title,body,foot=''}=custom);
  else if(kind==='search'){
    title='搜索';
    body='<input id="query" aria-label="搜索" placeholder="搜索项目、会话或任务…" autofocus><div id="results"></div>';
  }else if(kind==='help'){
    title='试用说明';
    if(!view.brief)foot=act('homeBrief','',icon('paper')+'返回每日研究简报','soft');
    body=`<p>悬停在机器人脸上打开列表，移开后收回。拖动脸或列表上的点阵可换边，靠边松手会吸附。用顶部按钮固定、切换长短或调整页签数量。任务页签里可以新建任务。阅读时点「模拟多项交付」，在短提示上悬停查看新任务，点击「全部待验收」展开完整列表。也可以点按提示或按 Enter 展开，按 Esc 收回。简报与交付均为本地模拟，刷新重置。</p><p>悬停折叠的页签查看名称，点击切换会话列表和任务列表。⌥ / Alt + J 或页签上的左右键可切换列表。点「模拟交付」观察 Director 如何安排验收。队列里可把某项移到最前。</p><p>展开项目，选择会话。点击会话里的任务，再从「关联会话」跳到另一段讨论。左上角的后退箭头可回到刚才的位置。</p><p>任务列表里的「全部任务」可切换列表和看板。用「待我处理」集中验收，点输入框的 ＋ 可以从会话创建任务。</p><p>Enter 预览消息，Shift + Enter 换行，Esc 逐层返回。用 ⌘ / Ctrl + K 搜索。</p>${note('本地交互原型。所有项目、对话与任务均为合成样例，不读取文件或接入客户端。刷新后重置。')}`;
  }else if(kind==='newProject'||kind==='rename'){
    title=kind==='newProject'?'新建项目':'重命名会话';
    body=field('名称','输入名称',kind==='rename'?s.title:'');
    foot=actions(kind==='rename'?'保存':'创建项目');
  }else if(kind==='newChat'){
    title='新建会话';
    body=pick(Number(id))+(window.listTrial?.routeOptions()||'')+field('会话标题（可选）','留空时使用第一条消息').replace('required','')+
      note(window.listTrial?.composer?.limited?'仅在本页起草，刷新后清空。暂不能发送。':'可以随时切换执行环境。普通对话不会自动创建任务。');
    foot=actions('开始对话');
  }else if(kind==='route'){
    title='会话路由';
    body=`<label>Agent<select id="agent">${window.listTrial?option('direct','直接对话',s.direct):''}${agents.map((a,i)=>option(i,a,!s.direct&&s.agent===i)).join('')}</select></label>
      <label>执行环境<select id="client">${Object.keys(clients).map(x=>option(x,x,s.client===x)).join('')}</select></label>
      <label>模型<select id="model">${clients[s.client].map(x=>option(x,x,x===s.model)).join('')}</select></label>${note('仅模拟当前会话的路由。历史消息保留原来的来源。')}`;
    foot=actions('应用');
  }else if(kind==='preview'){
    title='本次消息';
    body=`<p>${agents[s.agent]} · ${s.client} · ${s.model}</p><blockquote>${esc(s.draft)}</blockquote>${note('仅在本页模拟这条消息。不附带文件，也不会新建任务。')}`;
    foot=actions('模拟发送');
  }else if(kind==='links'){
    title='关联任务';
    const arr=related(s.id);
    body=note(s.title)+ (arr.map(jobRow).join('')||note('这段会话还没有关联任务。'))+
      act('fromChat','',icon('plus')+'新建关联任务','text');
    if(window.listTrial)body+=act('editTasks',s.id,'管理关联','soft');
    foot=act('scoped',s.project,'查看项目任务'+icon('arrow'),'soft');
  }else if(kind==='newJob'){
    title='新建任务';
    body=field('任务名称','需要完成什么？')+pick(page.project)+(window.listTrial?.conditionField||'')+
      '<div class="caption">关联会话 · 可多选</div><div id="chooseLinks"></div>'+
      `<label>负责人<select id="owner">${agents.map((a,i)=>option(i,a,s?.agent===i)).join('')}</select></label>`+
      note('只在本页记录任务。关联会话不会附带消息或草稿。');
    foot=actions('创建任务');
  }else if(kind==='detail'){
    const t=task(id);
    title=t.issueDay?'研究简报　12 月 '+t.issueDay+' 日 · v'+t.rev:id+'　'+projectName(t.project);
    body=detail(t,page);
    foot=taskActions(t,page);
  }else if(kind==='feedback'){
    title='退回修改';
    body=note(page.target)+`<label>修改意见<textarea id="comment" required autofocus rows="4" placeholder="还需要调整什么？"></textarea></label>`;
    foot=actions('确认退回');
  }
  modal.className=kind==='detail'||kind==='links'?'sheet':'';
  modal.innerHTML=`<form><div class="bar">${stack.length>1?act('pop','',icon('left'),'tiny','返回上一层'):''}<h2 id="dialogTitle">${esc(title)}</h2>${act('close','',icon('close'),'tiny','关闭')}</div>
    <div class="body">${body}</div>${foot?`<div class="foot">${foot}</div>`:''}</form>`;
  if(kind==='newJob') pickLinks(page.sid);
  if(kind==='search') results('');
  if(!modal.open)modal.showModal();
  (modal.querySelector('[autofocus]')||modal.querySelector('.bar button')).focus({preventScroll:true});
}
function pickLinks(sid) {
  const members=sessions.filter(s=>s.project===Number($('chooseProject').value));
  $('chooseLinks').innerHTML=members.map(s=>`<label class="choice"><input type="checkbox" name="links" value="${s.id}" ${s.id===sid?'checked':''}>${esc(s.title)}</label>`).join('')||note('这个项目还没有会话，可以先建任务。');
  $('chooseLinks').querySelector(':checked')?.scrollIntoView({block:'nearest'});
}
function results(q) {
  const matches=str=>str.toLowerCase().includes(q.trim().toLowerCase());
  const grouped=[
    ['项目',projects.filter(p=>matches(p.name)).map(p=>act('findProject',p.id,icon('folder')+short(p.name),'jump'))],
    ['会话',sessions.filter(s=>matches(s.title+' '+(s.direct?s.client:agents[s.agent])+' '+projectName(s.project))).map(sessionRow)],
    ['任务',jobs.filter(t=>matches(t.id+' '+t.title+' '+projectName(t.project))).map(jobRow)]
  ];
  $('results').innerHTML=grouped.map(([name,items])=>items.length?`<div class="caption">${name}</div>${items.join('')}`:'').join('')||note('没有匹配结果。');
}
function detail(t,page) {
  const conflict=t.id==='WK-42',old=conflict&&page.version==='B';
  const r=reports[page.which||0];
  return `<h2>${esc(t.title)}</h2><div class="byline">${symbol(t.status)}${statusText(t)}<span>·</span>${avatar(t.owner)}${agents[t.owner]}</div>
    <p>${esc(t.body)}</p>
    ${t.issueDay?note('此操作仅针对 12 月 '+t.issueDay+' 日第 '+t.rev+' 版，不影响其他期次。'):''}
    ${conflict?`<div class="versions">${['C','B'].map(v=>act('version',v,v+' 版',v===(page.version||'C')?'active':'')).join('')}</div>
    ${old?note('历史版本 · B 版测试通过，不能作为 C 版的验收依据。'):`
    <p class="warn">C 版自动测试待核实。${late?'刚到的通过报告仅属于 B 版。':''}</p>
    ${reports.map((item,i)=>act('report',i,`<strong>${item.choice}</strong><small>${agents[item.author]} · ${i?'OpenCode':'Codex'}${item.returned?' · 已退回':i===t.chosen?' · 已采纳':''}</small>`,'report'+(r===item?' active':''))).join('')}
    <p>${r.proof}</p><details><summary>查看差异</summary><del>原设计　回车行为未区分</del><ins>${r.diff}</ins></details>`}`:''}
    ${t.id==='WK-43'&&t.status===3?jobRow(task('WK-42')):''}
    ${window.listTrial?.taskTools(t)||''}
    <div class="caption">关联会话 · ${t.links.length}</div>
    ${t.links.map(id=>sessionRow(sess(id))).join('')||note('尚未关联会话。')}
    ${t.history.length?'<div class="caption">处理记录 · 本地模拟</div>'+t.history.map(note).join(''):''}`;
}
function taskActions(t,page) {
  if(t.id==='WK-42'&&page.version==='B')return act('version','C','返回当前 C 版','primary');
  if(t.status===2){
    const can=t.id!=='WK-42'||!reports[page.which||0].returned;
    return act('later','',t.held?'恢复处理':'暂缓')+(can?act('reject','','退回修改','soft')+act('accept','',t.id==='WK-42'?'采纳此建议':'采纳','primary'):'');
  }
  return ({0:act('start','','开始任务','primary'),1:act('deliver','','模拟交付','primary'),3:t.id==='WK-43'?act('detail','WK-42','查看阻塞项','soft'):act('close','','关闭','soft'),4:act('reopen','','重新打开','soft')})[t.status];
}

function applyAction(t,action,comment='',page={which:0}) {
  const conflict=t.id==='WK-42',r=reports[page.which||0];
  const target=conflict?'C 版 · '+r.choice:t.title+' · 第 '+t.rev+' 版';
  let log='';
  if(action==='later'){
    t.held=!t.held;
    log=t.held?'已暂缓':'已恢复处理';
  }else if(action==='accept'){
    t.status=4;t.held=false;
    log='已采纳 '+target;
    if(conflict){
      t.chosen=page.which;
      const blocked=task('WK-43');
      blocked.status=1;
      blocked.body='正在按「'+r.choice+'」更新说明。';
      t.body='已采纳「'+r.choice+'」。WK-43 已解除阻塞。';
    }
  }else if(action==='reject'){
    log='退回 '+target+' · '+comment;
    t.held=false;
    if(conflict){
      r.returned=true;
      t.body='已退回「'+r.choice+'」，等待补充意见。';
      if(reports.every(x=>x.returned)){t.status=1;t.body='两份报告均已退回，等待重新交付。';}
      else page.which=page.which?0:1;
    }else t.status=1;
  }else if(action==='deliver'){
    t.status=2;t.rev++;
    if(t.issueDay)t.body='已补入修订说明，请核对本期第 '+t.rev+' 版。';
    if(!window.listTrial&&t.id==='WK-46')t.body='已验证 320 和 390 宽度下的任务列表，窄窗看板可以横向滚动。';
    if(t.id==='WK-43')t.body='已根据选定的回车行为更新快捷键说明，请核对。';
    if(conflict){
      reports.forEach(x=>x.returned=false);
      t.body='两份意见已重新提交，请再次确认。';
    }
    log='已模拟交付，等待验收';
  }else{
    t.status=1;
    log=action==='reopen'?'已重新打开':'已开始';
    if(conflict){
      delete t.chosen;
      task('WK-43').status=3;
      task('WK-43').body='等待重新确定回车行为。';
      t.body='回车行为需要重新确认。';
    }
  }
  if(action==='deliver')window.listTrial?.delivered(t);
  t.history.unshift(log);
  return log;
}
function updateTask(action,comment='') {
  const page=stack.at(-1),t=task(page.id);
  const log=applyAction(t,action,comment,page);
  render();showPage();
  toast(log);
}
function openDetail(id){
  if(task(id)?.issueDay&&!modal.open){window.bulletin.visit(task(id).issueDay);return;}
  if(id==='WK-42'&&stack.some(p=>p.kind==='detail'&&p.id===id))return;
  openPage({kind:'detail',id,which:task(id).chosen??(reports[0].returned?1:0)});
}
function navigateSession(id){
  if(modal.open)closeModal(false);
  if(view.sid===Number(id)){
    if(window.listTrial){save();window.listTrial.revealSession(view.sid);sidebar();}
    window.queuePanel.select(0);menu(false);restoreDraft();return;
  }
  go({sid:Number(id)});
}
function leave(){
  if(stack.some(p=>p.id==='WK-42')&&!late){late=true;toast('迟到的测试报告仅适用于 B 版');}
  closeModal();
}
function run(action,id){
  if(window.listTrial?.run(action,id))return;
  if(action==='toggle'){
    if(document.body.dataset.shape!=='dock'&&window.listDock){window.listDock.setShape('dock');if(mobile.matches)menu(true);return;}
    if(mobile.matches)menu(!document.body.classList.contains('drawer'));
    else {
      const hidden=document.body.classList.toggle('collapsed');
      (hidden?$('showRail'):rail.querySelector('button')).focus();
    }
  }else if(action==='homeBrief'){closeModal(false);bulletin.visit();}
  else if(action==='fold'||action==='findProject'){
    const pid=Number(id);
    if(action==='findProject'){
      closeModal(false);
      window.listDock?.expand();window.queuePanel.select(0);
      if(mobile.matches)menu(true);
      document.body.classList.remove('collapsed');
    }
    window.listTrial?.projectMode();
    if(action==='fold'&&expanded.has(pid))expanded.delete(pid);
    else expanded.add(pid);
    sidebar();
    const folder=rail.querySelector(`[data-do=fold][data-id="${pid}"]`);
    folder.closest('.group').querySelector('.children')?.classList.add('opening');
    folder.focus({preventScroll:action==='fold'});
  }else if(action==='session')navigateSession(id);
  else if(action==='tasks'||action==='review'||action==='scoped'){
    if(modal.open)closeModal(false);
    openDesk(action==='scoped'?Number(id):-1,action==='review');
  }else if(action==='list'||action==='board'){
    mode=action;view.x=view.y=0;taskView();document.querySelector('#modes .active').focus();
  }else if(action==='back'||action==='forward')travel(action==='back');
  else if(action==='detail')openDetail(id);
  else if(action==='close')leave();
  else if(action==='pop')pop();
  else if(action==='newChat')openPage({kind:action,id:id||lastProject});
  else if(action==='newJob'||action==='fromChat'){
    openPage({kind:'newJob',project:view.sid?sess(view.sid).project:view.project===-1?lastProject:view.project,sid:view.sid});
  }else if(action==='send'){
    if(window.listTrial)send();
    else if(draft.value.trim()&&!composition)openPage({kind:'preview'});
  }else if(action==='version'||action==='report'){
    stack.at(-1)[action==='version'?'version':'which']=action==='version'?id:Number(id);
    showPage();
    modal.querySelector(`[data-do="${action}"][data-id="${id}"]`).focus({preventScroll:true});
  }else if(action==='reject'){
    const page=stack.at(-1);
    openPage({kind:'feedback',target:page.id==='WK-42'?'C 版 · '+reports[page.which].choice:task(page.id).title});
  }else if(['later','accept','deliver','start','reopen'].includes(action))updateTask(action);
  else if(['newProject','search','links','rename','route','help'].includes(action))openPage({kind:action});
}
document.addEventListener('click',e=>{
  const b=e.target.closest('[data-do]');
  if(b)run(b.dataset.do,b.dataset.id);
});
document.addEventListener('input',e=>{
  if(e.target===draft){
    const change=!!sess(view.sid).draft!==!!draft.value;
    save();$('send').disabled=!canSendDraft();
    if(change){
      if(window.listTrial)window.listTrial.updateDraft(sess(view.sid));
      else sidebar();
    }
  }
  if(e.target.id==='query'&&!composition) results(e.target.value);
  e.target.setCustomValidity?.('');
});
document.addEventListener('change',e=>{
  const {id,value}=e.target;
  if(id==='scope'||id==='state'){
    view[id==='scope'?'project':'state']=Number(value);
    view.x=view.y=0;taskView();$(id).focus();
  }
  if(id==='chooseProject'&&$('chooseLinks'))pickLinks();
  if(id==='client')$('model').innerHTML=clients[value].map(m=>option(m,m)).join('');
});
modal.addEventListener('submit',e=>{
  e.preventDefault();
  if(composition)return;
  if(window.listTrial&&stack.at(-1).kind==='search'){ $('results').querySelector('button')?.click();return; }
  const {kind}=stack.at(-1),input=$('field')||$('comment'),value=input?.value.trim();
  if(input?.required&&!value){input.setCustomValidity('请填写内容');input.reportValidity();return;}
  const pid=Number($('chooseProject')?.value);
  if(window.listTrial?.submit(stack.at(-1)))return;
  if(kind==='newProject'){
    if(projects.some(p=>p.name===value)){input.setCustomValidity('已有同名项目');input.reportValidity();return;}
    const p={id:projects.length+1,name:value};
    window.listDock?.expand();window.queuePanel.select(0);
    window.listTrial?.projectMode();
    projects.push(p);lastProject=p.id;expanded.add(p.id);closeModal(false);sidebar();
    if(mobile.matches)menu(true);
    document.body.classList.remove('collapsed');
    rail.querySelector(`[data-do=fold][data-id="${p.id}"]`).focus();
    toast('项目已创建，可以开始新会话');
  }else if(kind==='newChat'){
    const route=$('newRoute')?.value;
    const s=route?session(pid,value||'新会话',null,route):session(pid,value||'新会话');
    if(window.listTrial){s.direct=true;s.agent=null;}
    s.order=Date.now();s.fresh=!value;navigateSession(s.id);
  }else if(kind==='newJob'){
    const ids=[...modal.querySelectorAll('input:checked')].map(b=>Number(b.value));
    const t=job('T-'+newId++,pid,value,0,ids,Number($('owner').value),'已创建，等待开始。');
    if($('condition'))t.condition=$('condition').value.trim();
    closeModal(false);
    if(!view.sid&&!view.brief&&(view.mine||view.state>0||view.project!==-1&&view.project!==pid))openDesk(pid);
    else render();
    openDetail(t.id);toast('已创建 '+t.id);
  }else if(kind==='route'){
    const direct=$('agent').value==='direct';
    Object.assign(sess(view.sid),{client:$('client').value,model:$('model').value,direct,agent:direct?null:Number($('agent').value)});
    if(window.listTrial)sidebar();
    chatView();closeModal();
  }else if(kind==='rename'){
    const s=sess(view.sid);s.title=value;s.fresh=false;render();closeModal();
  }else if(kind==='preview'){closeModal();send();}
  else if(kind==='feedback'){stack.pop();updateTask('reject',value);}
});
modal.addEventListener('cancel',e=>{
  e.preventDefault();
  if(!composition) stack.length>1?pop():leave();
});
modal.addEventListener('click',e=>{
  if(e.target===modal)leave();
});
document.addEventListener('compositionstart',()=>composition=true);
document.addEventListener('compositionend',e=>{
  composition=false;
  if(e.target.id==='query')results(e.target.value);
});
document.addEventListener('keydown',e=>{
  if(e.isComposing||composition||e.keyCode===229)return;
  if(modal.open||e.defaultPrevented)return;
  if(e.key==='Escape'){
    if(document.body.classList.contains('drawer')){menu(false);$('showRail').focus();}
    else if(!view.sid&&!view.brief)travel();
  }
  if((e.metaKey||e.ctrlKey)&&e.key.toLowerCase()==='k'){
    e.preventDefault();openPage({kind:'search'});
  }
  if(e.key==='Enter'&&e.target===draft&&!e.shiftKey){
    if(window.listTrial&&!window.listTrial.composer?.available(sess(view.sid)))return;
    e.preventDefault();
    if(!e.repeat)run('send');
  }
});
menu(false);render();
