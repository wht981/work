'use strict';
(() => {
  const rows=$('trayRows'), header=document.querySelector('#tray .trayTop');
  const version=header.querySelector('span');
  if(!window.listTrial)document.title='试验版 · D1 任务行 · Work';
  const css=document.createElement('link');
  css.rel='stylesheet';
  css.href='trial.css';
  document.head.append(css);
  version.id='trialVersion';
  version.textContent='连接 D1…';
  const density=document.createElement('select');
  density.id='trialDensity';
  density.setAttribute('aria-label','任务行信息密度');
  for(const [value,label] of [['compact','仅标题'],['peek','按需显示'],['always','常显工单']]){
    density.add(new Option(label,value));
  }
  header.append(density);

  // Project and client identity come from this workspace, never from D1's demo DOM.
  const issues={'WK-42':'128','WK-46':'136','AT-18':'37'};
  // The currently inspected task and the queue's first item are independent.
  let current='WK-42';
  rows.addEventListener('click',event=>{
    const host=event.target.closest('.rowHost');
    if(host&&!event.composedPath().some(n=>n.classList?.contains('archive')))current=host.parentElement.dataset.key;
  },true);
  function props(el){
    const t=task(el.dataset.key);
    const clients=[...new Set(t.links.map(id=>sess(id)?.client).filter(Boolean))];
    const hint=t.held?'已暂缓，可恢复':t.issueDay?'查看第 '+t.rev+' 版':
      t.id==='WK-42'?'发送还是换行？':t.id==='WK-46'?
      (waiting(t)?'320 px 按钮可见吗？':'正检查滚动和按钮'):
      waiting(t)?'查看第 '+t.rev+' 版':agents[t.owner]+' · '+statusText(t);
    return {id:t.id,title:t.title,project:t.project?projectName(t.project):'',clients,
      issue:issues[t.id]||'',hint:window.listTrial?.taskHint(t)||hint,status:window.listTrial&&t.id==='WK-44'&&t.status===3?'未知':statusText(t),lead:t.id===current,density:density.value};
  }

  let active=null, deferred=null, loading=false, lastCheck=0;
  const busy=()=>modal.open||window.listTrial?.previewOpen?.()||rows.matches(':hover')||rows.contains(document.activeElement);
  function label(warning=''){
    version.toggleAttribute('data-warning',!!warning);
    version.textContent=warning||(active?'试验 · '+active.api.revision:'稳定行');
    version.title=warning?warning+'。稍后自动重试。':'D1 本地工作副本，可能含未提交调整';
    density.hidden=!active||!!window.listTrial;
  }
  function prepare(api){
    if(api?.api!==1||typeof api.create!=='function'||typeof api.css!=='string'||!api.css.trim()||
       typeof api.revision!=='string'||!api.revision.trim())throw Error('不兼容的 TaskRow');
    const sheet=new CSSStyleSheet();
    sheet.replaceSync(api.css+(window.listTrial?`
      .entry {min-height:var(--list-task-height);padding:2px 8px}
      .entry strong {color:var(--list-task);font-size:var(--list-task-size);font-weight:var(--list-task-weight)}
      .entry[aria-current] {background:var(--list-chosen)}
      .entry[aria-current] strong {color:var(--list-current);font-size:var(--list-current-size);font-weight:var(--list-current-weight)}
      .entry .change {display:none!important}
      .task-line {position:relative}
      .row-tools {top:50%;transform:translateY(-50%)}
      .task-line:focus-within .row-tools {opacity:1;pointer-events:auto}
      .task-line:focus-within .signal {visibility:hidden}
    `:''));
    if(!sheet.cssRules.length)throw Error('缺少任务行样式');
    return {api,sheet};
  }
  function build(component){
    const entries=[...rows.querySelectorAll('.entry[data-key]')];
    if(!window.listTrial&&!entries.some(el=>el.dataset.key===current))current=entries[0]?.dataset.key;
    return entries.map(el=>{
      const data=props(el);
      const button=component.api.create(data);
      if(!(button instanceof HTMLButtonElement)||button.disabled)throw Error('任务行不可操作');
      // The combined workspace provides one interactive card for both row types.
      if(window.listTrial)button.querySelector('.change')?.removeAttribute('popover');
      const host=document.createElement('div');
      host.className='rowHost';
      const root=host.attachShadow({mode:'open',delegatesFocus:true});
      root.adoptedStyleSheets=[component.sheet];
      if(window.listTrial&&component.api.actions){
        const line=document.createElement('div');
        line.className='task-line';
        line.append(button,component.api.actions(button,{onArchive:()=>window.listTrial.archiveTask(data.id)}));
        line.querySelector('.archive').addEventListener('click',e=>e.stopPropagation());
        root.append(line);
      }else root.append(button);
      return {previous:el.firstElementChild,host,button};
    });
  }
  // Prepare the whole batch off-screen. Keep the last working buttons on failure.
  function mount(component=active,checkOnlyChanges=false){
    if(!component)return;
    try {
      const next=build(component);
      const same=checkOnlyChanges&&active&&active.api.revision===component.api.revision&&
        active.api.css===component.api.css&&String(active.api.create)===String(component.api.create)&&
        next.every(({previous,button})=>previous.shadowRoot?.querySelector('button.entry')?.isEqualNode(button));
      if(same){deferred=null;label();return;}
      if(checkOnlyChanges&&busy()){
        deferred=component;
        label('离开后更新');
        return;
      }
      const scroll=rows.scrollTop;
      for(const {previous,host} of next)previous.replaceWith(host);
      rows.scrollTop=scroll;
      active=component;
      deferred=null;
      label();
    } catch {
      deferred=null;
      if(checkOnlyChanges)label(active?'保留 '+active.api.revision:'回退 · 稳定行');
      else {active=null;label('回退 · 稳定行');}
    }
  }
  window.taskRowTrial={mount:()=>mount(),setCurrent:id=>{current=id;},issueFor:t=>issues[t.id]};
  density.onchange=()=>mount();
  function settle(){
    if(deferred&&!busy())mount(deferred,true);
  }
  for(const event of ['pointerleave','focusout'])rows.addEventListener(event,()=>setTimeout(settle,0));
  modal.addEventListener('close',()=>setTimeout(settle,0));

  // Only load the known sibling checkout. No server, remote URLs or user-supplied paths.
  function reload(){
    if(loading||document.hidden||Date.now()-lastCheck<900)return;
    if(location.protocol!=='file:'||!location.pathname.endsWith('/p0-d-experience/work/engineering/p0/D/workspace/index.html')){
      label('回退 · 稳定行');return;
    }
    lastCheck=Date.now();
    loading=true;
    const script=document.createElement('script');
    script.src='../../../../../../d-task/work/prototypes/task/task-row.js?v='+lastCheck;
    delete window.WorkTaskRow;
    script.onload=script.onerror=()=>{
      loading=false;
      script.remove();
      const api=window.WorkTaskRow;
      delete window.WorkTaskRow;
      try {mount(prepare(api),true);}
      catch {deferred=null;label(active?'保留 '+active.api.revision:'回退 · 稳定行');}
    };
    document.head.append(script);
  }
  window.addEventListener('focus',reload);
  document.addEventListener('visibilitychange',reload);
  $('awake').addEventListener('pointerenter',reload);
  $('awake').addEventListener('click',reload);
  $('taskTab').addEventListener('click',reload);
  setInterval(()=>{
    if(!['face','line','mini'].includes(document.body.dataset.shape)&&!$('tray').hidden)reload();
  },4500);
  if(window.listTrial)window.listTrial.ready(version,density);
  label('连接 D1…');
  reload();
})();
