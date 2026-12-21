'use strict';
// A view over the same local tasks and sessions as the main workspace.
window.queuePanel = (() => {
  const dock=$('director'), panel=$('tray'), rows=$('trayRows'), eye=$('eye');
  const tabs=[$('taskTab'),$('sessionTab')], simulate=$('simulate');
  const reduce=matchMedia('(prefers-reduced-motion: reduce)');
  const positions=[0,0];
  let shown=false, index=0, previousFocus, returnId, returnScroll;
  let queue=[], notice='', pending=null, readyToDeliver=false;
  const currentProject=()=>view.sid?sess(view.sid).project:view.project;
  const linkCount=t=>Number(t.id==='WK-42'&&task('WK-43').status===3);
  const handover=()=>jobs.find(t=>t.status===1&&t.id==='WK-46')||jobs.find(t=>t.status===1);
  const orderByContext=(a,b)=>Number(b.project===currentProject())-Number(a.project===currentProject());

  function reconcile() {
    // Keep manual choices. New reports for one decision share a single entry.
    const ready=jobs.filter(waiting).sort((a,b)=>linkCount(b)-linkCount(a)||orderByContext(a,b));

    queue=queue.filter(id=>waiting(task(id)));
    for(const t of ready) if(!queue.includes(t.id))queue.push(t.id);
    $('taskTab').classList.toggle('lit',ready.length>0);
  }
  function reason(t) {
    if(t.held)return '已暂缓 · 可恢复处理';
    if(t.id==='WK-42'&&t.status===2) {
      const n=reports.filter(r=>!r.returned).length;
      return n===2?'两份建议 · 选定后可继续更新说明':'一份建议已退回 · 另一份仍可查看';
    }
    if(t.status===1)return agents[t.owner]+' · '+(pending===t?'正在整理交付内容':t.id==='WK-46'?'已检查布局，正在验证滚动':'进行中');
    return projectName(t.project)+' · '+agents[t.owner]+' 提交了第 '+t.rev+' 版';
  }
  function entry(id,title,meta,mark,classes='',button='') {
    return `<div class="entry ${classes}" data-key="${id}">
      <button class="openEntry" aria-label="${esc(title+'，'+meta)}">${mark}
        <span class="lines"><strong>${esc(title)}</strong><small>${esc(meta)}</small></span>
      </button>${button}</div>`;
  }
  const arrow=icon('arrow');
  function taskRows() {
    const underway=jobs.filter(t=>t.status===1).sort(orderByContext);
    const later=jobs.filter(t=>t.held);
    const action=(key,text,svg)=>`<button class="queueAction" data-action="${key}" aria-label="${text}" title="${text}">${svg}</button>`;
    const ready=queue.map((id,i)=>{
      const t=task(id);
      return entry(id,t.title,reason(t),symbol(2),i?'queued':'lead',
        i?action('first','移到最前',icon('send')):action('hold','暂缓',icon('clock')));
    }).join('');
    const group=(name,items)=>items.length?`<h3>${name}<small>${items.length}</small></h3>`+items.map(t=>
      entry(t.id,t.title,reason(t),t.held?icon('clock'):'<i class="signal running"></i>',t===pending?'arriving':'',
        t.held?action('restore','恢复处理',icon('left')):'')).join(''):'';
    return (ready||'<p class="free">没有需要你验收的结果</p>')+
      group('后台进行',underway)+group('已暂缓',later)+
      '<button class="allTasks">全部任务'+arrow+'</button>';
  }
  function sessionRows() {
    const recent=sessions.slice().sort((a,b)=>Number(b.id===view.sid)-Number(a.id===view.sid)||
      orderByContext(a,b)||(b.order||0)-(a.order||0));
    return recent.map(s=>{
      const info=[projectName(s.project),agents[s.agent],s.draft?'草稿':s.time].join(' · ');
      return entry(s.id,s.title,info,s.draft?icon('pencil'):icon('chat'),s.id===view.sid?'here':'');
    }).join('');
  }
  function footer() {
    const available=handover();
    $('handoff').hidden=index===1;
    $('handoff').querySelector('span').textContent=notice||
      (available?'模拟 · '+available.title:'暂无进行中的工作');
    $('handoff').querySelector('span').classList.toggle('busy',!!pending);
    simulate.title=available?'模拟交付「'+available.title+'」':'';
    simulate.disabled=!!pending||!available;
    simulate.textContent=pending?'交付中…':'模拟交付';
    simulate.hidden=!available&&!pending;
  }
  function paint(change=0) {
    clearPeek();
    const before=new Map();
    if(!change&&!reduce.matches)for(const el of rows.querySelectorAll('.entry')){
      before.set(el.dataset.key,el.getBoundingClientRect().top);
    }
    panel.querySelector('strong').textContent=index?'Session List':'Task List';
    panel.querySelector('small').textContent=index?sessions.length:queue.length+' 待验收';
    rows.innerHTML=index?sessionRows():taskRows();
    footer();
    rows.scrollTop=positions[index];
    if(reduce.matches)return;
    const opts={duration:260,easing:'cubic-bezier(.2,.75,.25,1)'};
    if(change) {
      rows.getAnimations().forEach(a=>a.cancel());
      rows.animate([{opacity:.25,transform:`translateY(${change*9}px)`},{opacity:1,transform:'none'}],opts);
    } else if(before.size) {
      for(const el of rows.querySelectorAll('.entry')) {
        const old=before.get(el.dataset.key);
        const dy=old-el.getBoundingClientRect().top;
        if(old===undefined)el.animate([{opacity:0},{opacity:1}],opts);
        else if(dy)el.animate([{transform:`translateY(${dy}px)`},{transform:'none'}],opts);
      }
    }
  }
  // Show clipped text without moving any neighbouring targets.
  let peekTimer;
  function clearPeek(){
    clearTimeout(peekTimer);
    panel.querySelector('.peek')?.remove();
  }
  function peek(e){
    const entry=e.target.closest('.openEntry');
    if(!entry||entry.contains(e.relatedTarget))return;
    clearPeek();
    const text=[...entry.querySelectorAll('.lines>*')].filter(el=>el.scrollWidth>el.clientWidth+1);
    if(!text.length)return;
    peekTimer=setTimeout(()=>{
      if(!shown||!entry.isConnected||modal.open)return;
      const label=document.createElement('div');
      label.className='peek';
      label.setAttribute('aria-hidden','true');
      label.textContent=text.map(el=>el.textContent).join(' · ');
      panel.append(label);
      const rect=entry.getBoundingClientRect(), box=panel.getBoundingClientRect();
      const below=rect.bottom-box.top+3;
      label.style.top=(below+label.offsetHeight<box.height?below:Math.max(4,rect.top-box.top-label.offsetHeight-3))+'px';
    },270);
  }
  for(const name of ['pointerover','focusin'])rows.addEventListener(name,peek);
  rows.addEventListener('pointerout',e=>{
    if(!e.target.closest('.openEntry')?.contains(e.relatedTarget))clearPeek();
  });
  for(const name of ['focusout','scroll','click'])rows.addEventListener(name,clearPeek);

  function settle(){
    if(!readyToDeliver||modal.open)return;
    if(shown&&!index&&(rows.matches(':hover')||rows.contains(document.activeElement))){
      notice='交付已到 · 移出列表后更新';
      footer();
      return;
    }
    readyToDeliver=false;
    const t=pending;
    pending=null;
    if(t.status!==1||t.rev!==deliveryRev){
      notice='任务状态已变，未重复交付';
      return refresh();
    }
    // Keep the item already being considered at the head of the queue.
    applyAction(t,'deliver');
    queue.splice(Math.min(queue.length,1),0,t.id);
    notice=queue.length>1?'已交付 · 排在第二位':'已交付 · 等你验收';
    positions[0]=0;
    save();
    render();
  }
  let deliveryRev;
  simulate.onclick=()=>{
    if(pending)return;
    pending=handover();
    if(!pending)return;
    deliveryRev=pending.rev;
    notice='正在交付「'+pending.title+'」';
    paint();
    setTimeout(()=>{readyToDeliver=true;settle();},1400);
  };
  rows.addEventListener('pointerleave',()=>setTimeout(settle,0));
  rows.addEventListener('focusout',()=>setTimeout(settle,0));
  modal.addEventListener('close',()=>setTimeout(settle,0));
  function refresh(){
    reconcile();
    if(shown&&!modal.open&&!index)paint();
  }
  function open(i,keyboard=false) {
    const change=shown?i-index:0;
    if(!shown) {
      previousFocus=view.sid?draft:document.activeElement;
      save();
      reconcile();
    }else positions[index]=rows.scrollTop;
    index=i;shown=true;
    dock.classList.add('expanded');
    panel.inert=false;
    eye.setAttribute('aria-expanded','true');
    panel.setAttribute('aria-labelledby',tabs[i].id);
    tabs.forEach((tab,k)=>{
      tab.setAttribute('aria-selected',String(i===k));
      tab.tabIndex=i===k?0:-1;
    });
    paint(change);
    if(i)setTimeout(settle,0);
    if(keyboard)tabs[i].focus({preventScroll:true});
  }
  function hide(focus=false) {
    if(!shown)return;
    clearPeek();
    positions[index]=rows.scrollTop;
    shown=false;returnId=null;
    setTimeout(settle,0);
    panel.inert=true;
    dock.classList.remove('expanded');
    eye.setAttribute('aria-expanded','false');
    tabs.forEach(tab=>{tab.tabIndex=0;tab.setAttribute('aria-selected','false');});
    if(focus){
      if(view.sid)restoreDraft();
      else (previousFocus?.isConnected?previousFocus:eye).focus({preventScroll:true});
    }
  }
  function resume() {
    if(!shown||!returnId)return false;
    const t=task(returnId);
    notice=t.status===4?(t.id==='WK-42'?'已采纳 · 快捷键说明已继续':'已采纳，队列已更新'):
      t.held?'已暂缓，其他工作照常继续':t.status===1?'已交回后台继续处理':'';
    positions[index]=returnScroll;
    paint();
    const target=[...rows.querySelectorAll('.entry')].find(el=>el.dataset.key===returnId);
    (target?.querySelector('button')||tabs[index]).focus({preventScroll:true});
    returnId=null;
    return true;
  }
  function prioritize(t){
    queue=[t.id,...queue.filter(id=>id!==t.id)];
    positions[0]=0;
    notice='已把「'+t.title+'」移到最前';
    paint();
    rows.querySelector('button').focus({preventScroll:true});
  }
  rows.addEventListener('click',e=>{
    const el=e.target.closest('.entry');
    if(e.target.closest('.allTasks'))return openDesk();
    if(!el)return;
    const id=el.dataset.key;
    if(index){
      hide();
      navigateSession(id);
      return;
    }
    const action=e.target.closest('[data-action]')?.dataset.action;
    const t=task(id);
    if(action==='first')return prioritize(t);
    if(action){
      notice=action==='hold'?'已暂缓，其他工作照常继续':'已回到验收队列';
      applyAction(t,'later');
      positions[0]=0;
      render();
      tabs[0].focus({preventScroll:true});
      return;
    }
    returnId=id;returnScroll=rows.scrollTop;
    openDetail(id);
  });
  eye.onclick=()=>shown?hide(true):open(index);
  $('dismiss').onclick=()=>hide(true);
  tabs.forEach((tab,i)=>{
    tab.onpointerleave=()=>tab.classList.remove('pressed');
    tab.onclick=e=>{
      tab.classList.toggle('pressed',!!e.detail);
      if(shown&&i===index)hide(true);
      else open(i);
    };
    tab.onkeydown=e=>{
      if(['ArrowUp','ArrowDown','ArrowLeft','ArrowRight','Home','End'].includes(e.key)){
        e.preventDefault();
        open(e.key==='Home'?0:e.key==='End'?1:1-i,true);
      }
    };
  });
  document.addEventListener('keydown',e=>{
    if(modal.open||e.isComposing||composition)return;
    if(shown&&e.key==='Escape'){e.preventDefault();hide(true);}
    if(e.altKey&&e.code==='KeyJ'){
      e.preventDefault();shown?hide(true):open(index,true);
    }
  },true);
  document.addEventListener('pointerdown',e=>{
    if(!modal.open&&shown&&!dock.contains(e.target))hide();
  },true);
  document.addEventListener('focusin',e=>{
    if(shown&&!modal.open&&!returnId&&!dock.contains(e.target))hide();
  });
  const orient=()=>$('switcher').setAttribute('aria-orientation',mobile.matches?'horizontal':'vertical');
  mobile.addEventListener('change',orient);
  orient();
  reconcile();
  return {hide,refresh,resume};
})();
