'use strict';
// A view over the same local tasks and sessions as the main workspace.
window.queuePanel = (() => {
  const rows=$('trayRows'), tree=$('tree'), sheets=$('sheets');
  const tabs=[...$('switcher').children], simulate=$('simulate');
  const panels=tabs.map(tab=>$(tab.getAttribute('aria-controls')));
  const reduce=matchMedia('(prefers-reduced-motion: reduce)');
  let active=0, treeScroll=0, taskScroll=0, returnId, returnScroll;
  let queue=[], notice='', pending=null, readyToDeliver=false;
  const currentProject=()=>view.sid?sess(view.sid).project:view.project;
  const linkCount=t=>Number(t.id==='WK-42'&&task('WK-43').status===3);
  const handover=()=>window.listTrial?window.listTrial.handover():
    jobs.find(t=>t.status===1&&t.id==='WK-46')||jobs.find(t=>t.status===1);
  const orderByContext=(a,b)=>Number(b.project===currentProject())-Number(a.project===currentProject());

  function reconcile() {
    // Keep manual choices. New reports for one decision share a single entry.
    const ready=jobs.filter(waiting).sort((a,b)=>linkCount(b)-linkCount(a)||orderByContext(a,b));

    queue=queue.filter(id=>task(id)&&waiting(task(id)));
    for(const t of ready) if(!queue.includes(t.id))queue.push(t.id);
    $('taskTab').classList.toggle('lit',ready.length>0);
  }
  function reason(t) {
    if(t.issueDay)return '简报 · 第 '+t.rev+' 版 · '+statusText(t);
    if(t.held)return '已暂缓 · 可恢复处理';
    if(t.id==='WK-42'&&t.status===2) {
      const n=reports.filter(r=>!r.returned).length;
      return n===2?'两份建议 · 一次验收':'一份建议已退回 · 另一份仍可查看';
    }
    if(t.status===1)return agents[t.owner]+' · '+(pending===t?'正在整理交付内容':t.id==='WK-46'?'已检查布局，正在验证滚动':'进行中');
    return projectName(t.project)+' · '+agents[t.owner]+' · v'+t.rev;
  }
  function entry(id,title,meta,mark,classes='',button='') {
    return `<div class="entry ${classes}" data-key="${id}">
      <button class="openEntry" aria-label="${esc(title+'，'+meta)}">${mark}
        <span class="lines"><strong>${esc(title)}</strong><small>${esc(meta)}</small></span>
      </button>${button}</div>`;
  }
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
      group('后台进行',underway)+group('已暂缓',later);
  }
  function footer() {
    const available=handover();
    $('handoff').querySelector('span').textContent=(window.listTrial&&!pending?'':notice)||
      (available?available.title:'暂无进行中的工作');
    $('handoff').querySelector('span').classList.toggle('busy',!!pending);
    simulate.title=available?'模拟交付「'+available.title+'」':'';
    simulate.disabled=!!pending||!available;
    simulate.textContent=pending?'交付中…':'模拟交付';
    simulate.hidden=!available&&!pending;
  }
  function paint(animate=true) {
    clearPeek();
    const before=new Map();
    if(animate&&!reduce.matches)for(const el of rows.querySelectorAll('.entry')){
      before.set(el.dataset.key,el.getBoundingClientRect().top);
    }
    rows.innerHTML=window.listTrial?.tasks()??taskRows();
    window.taskRowTrial?.mount();
    window.listDock?.reconcileArrivals();
    footer();
    rows.scrollTop=taskScroll;
    if(reduce.matches||!before.size)return;
    const opts={duration:260,easing:'cubic-bezier(.2,.75,.25,1)'};
    for(const el of rows.querySelectorAll('.entry')) {
      const old=before.get(el.dataset.key);
      const dy=old-el.getBoundingClientRect().top;
      if(old===undefined)el.animate([{opacity:0},{opacity:1}],opts);
      else if(dy)el.animate([{transform:`translateY(${dy}px)`},{transform:'none'}],opts);
    }
  }
  // Show clipped text without moving any neighbouring targets.
  let peekTimer;
  function clearPeek(){
    clearTimeout(peekTimer);
    sheets.querySelector('.peek')?.remove();
  }
  function peek(e){
    const entry=e.target.closest('.openEntry,.session');
    if(!entry||entry.contains(e.relatedTarget)||entry.closest('.chatLine'))return;
    clearPeek();
    const text=[...entry.querySelectorAll('.lines>*,.clip')].filter(el=>el.scrollWidth>el.clientWidth+1);
    if(!text.length)return;
    peekTimer=setTimeout(()=>{
      if(!entry.isConnected||modal.open)return;
      const label=document.createElement('div');
      label.className='peek';
      label.setAttribute('aria-hidden','true');
      label.textContent=text.map(el=>el.textContent).join(' · ');
      sheets.append(label);
      const rect=entry.getBoundingClientRect(), box=sheets.getBoundingClientRect();
      const below=rect.bottom-box.top+3;
      label.style.top=(below+label.offsetHeight<box.height?below:Math.max(4,rect.top-box.top-label.offsetHeight-3))+'px';
    },270);
  }
  for(const name of ['pointerover','focusin'])sheets.addEventListener(name,peek);
  sheets.addEventListener('pointerout',e=>{
    if(!e.target.closest('.openEntry,.session')?.contains(e.relatedTarget))clearPeek();
  });
  for(const name of ['focusout','scroll','click'])sheets.addEventListener(name,clearPeek,true);

  function settle(){
    if(!readyToDeliver||modal.open)return;
    if(window.listTrial?.browsing()||active===1&&(rows.matches(':hover')||rows.contains(document.activeElement))){
      notice='交付已到 · 移出列表后更新';
      footer();
      return;
    }
    readyToDeliver=false;
    const t=pending;
    pending=null;
    if(t.status!==1||t.rev!==deliveryRev){
      notice='任务状态已变，未重复交付';
      if(window.listTrial)toast('交付条件或状态已变，旧结果未计入');
      return refresh();
    }
    // Keep the item already being considered at the head of the queue.
    applyAction(t,'deliver');
    queue.splice(Math.min(queue.length,1),0,t.id);
    notice=window.listTrial?'已交付 · '+t.title:queue.length>1?'已交付 · 排在第二位':'已交付 · 等你验收';
    taskScroll=window.listTrial?rows.scrollTop:0;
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
    taskScroll=rows.scrollTop;paint();
    setTimeout(()=>{readyToDeliver=true;settle();},1400);
  };
  rows.addEventListener('pointerleave',()=>setTimeout(settle,0));
  rows.addEventListener('focusout',()=>setTimeout(settle,0));
  modal.addEventListener('close',()=>setTimeout(settle,0));
  function refresh({focusEditions=false}={}){
    reconcile();
    // Only the explicit policy comparison brings the editions to the front.
    if(focusEditions){
      queue.sort((a,b)=>Number(!!task(b).issueDay)-Number(!!task(a).issueDay));
      taskScroll=0;
    }
    if(active===1&&(!modal.open||window.listTrial))paint();
  }
  function select(i,focus=false) {
    if(focus)save();
    if(i!==active){
      clearPeek();
      if(active===0)treeScroll=tree.scrollTop;
      if(active===1)taskScroll=rows.scrollTop;
      active=i;
      tabs.forEach((tab,k)=>{
        tab.setAttribute('aria-selected',String(i===k));
        tab.tabIndex=i===k?0:-1;
        panels[k].hidden=k!==i;
      });
      if(i===1)paint(false);
      else {tree.scrollTop=treeScroll;setTimeout(settle,0);}
      window.listDock?.refresh();
      const page=panels[i];
      page.getAnimations().forEach(a=>a.cancel());
      if(!reduce.matches)page.animate([
        {opacity:.4,transform:'translateX('+(i?8:-8)+'px)'},
        {opacity:1,transform:'none'}
      ],{duration:195,easing:'cubic-bezier(.2,.8,.22,1)'});
    }
    if(focus)tabs[i].focus({preventScroll:true});
  }
  function navigate(to){
    returnId=null;
    if(!to.brief)select(to.sid?0:1);
  }
  function resume() {
    if(!returnId||active!==1)return false;
    const t=task(returnId);
    notice=t.status===4?(t.id==='WK-42'?'已采纳 · 快捷键说明已继续':'已采纳，队列已更新'):
      t.held?'已暂缓，其他工作照常继续':t.status===1?'已交回后台继续处理':'';
    taskScroll=returnScroll;
    paint();
    const target=[...rows.querySelectorAll('.entry')].find(el=>el.dataset.key===returnId);
    (target?.querySelector('.rowHost,button')||tabs[active]).focus({preventScroll:true});
    returnId=null;
    return true;
  }
  function prioritize(t){
    queue=[t.id,...queue.filter(id=>id!==t.id)];
    taskScroll=0;
    notice='已把「'+t.title+'」移到最前';
    paint();
    rows.querySelector('.rowHost,button').focus({preventScroll:true});
  }
  rows.addEventListener('scroll',()=>{if(window.listTrial&&active===1)taskScroll=rows.scrollTop;});
  rows.addEventListener('click',e=>{
    const el=e.target.closest('.entry');
    if(!el)return;
    const id=el.dataset.key;
    const action=e.target.closest('[data-action]')?.dataset.action;
    const t=task(id);
    if(action==='first')return prioritize(t);
    if(action){
      notice=action==='hold'?'已暂缓，其他工作照常继续':'已回到验收队列';
      applyAction(t,'later');
      taskScroll=0;
      render();
      tabs[1].focus({preventScroll:true});
      return;
    }
    if(t.issueDay){window.bulletin.visit(t.issueDay);return;}
    returnId=id;returnScroll=rows.scrollTop;
    openDetail(id);
  });
  tabs.forEach((tab,i)=>{
    tab.onclick=()=>select(i,true);
    tab.onkeydown=e=>{
      if(!['ArrowLeft','ArrowRight','Home','End'].includes(e.key))return;
      e.preventDefault();
      const n=tabs.filter(t=>!t.hidden).length;
      select(e.key==='Home'?0:e.key==='End'?n-1:(i+(e.key==='ArrowLeft'?-1:1)+n)%n,true);
    };
  });
  document.addEventListener('keydown',e=>{
    if(modal.open||e.isComposing||composition)return;
    if(e.altKey&&e.code==='KeyJ'){
      e.preventDefault();
      document.body.classList.remove('collapsed');
      window.listDock?.expand();
      if(mobile.matches&&document.body.dataset.shape==='dock')menu(true);
      select(active===0?1:0,true);
    }else if(e.key==='Escape'&&rail.contains(document.activeElement)){
      e.preventDefault();
      if(mobile.matches)menu(false);
      if(view.sid){save();restoreDraft();}
      else if(view.brief)$('brief').focus({preventScroll:true});
      else document.querySelector('#modes .active')?.focus({preventScroll:true});
    }
  },true);
  reconcile();
  return {select,navigate,refresh,resume,settle,get active(){return active;},get queue(){return queue.map(task);},get pending(){return pending;}};
})();

// The original entry never loads D1's working copy.
if(location.search==='?trial=Lists'){
  document.addEventListener('DOMContentLoaded',()=>{
    const lists=document.createElement('script');
    lists.src='lists.js';
    document.head.append(lists);
  });
}else if(location.search==='?trial=TaskRow'){
  const trial=document.createElement('script');
  trial.src='trial.js';
  document.head.append(trial);
}
