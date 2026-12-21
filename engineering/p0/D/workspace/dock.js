'use strict';

window.listDock=(()=>{
  const tabs=[...$('switcher').children], options=$('options'), body=document.body;
  const forms=[['dock','停靠左侧','rail'],['float','浮动长列表','stretch'],['mini','精简列表','list'],['line','一句话','bubble'],['face','机器人脸','spark']];
  const reduce=matchMedia('(prefers-reduced-motion: reduce)');
  let shape='dock', count=2, pos=null, drag=null, scope='recent', filter='waiting', arrived=[];
  const labelOf=t=>t.querySelector('span').textContent;
  for(const tab of tabs)tab.setAttribute('aria-label',labelOf(tab));
  $('shapes').innerHTML=forms.map(([id,name,glyph])=>`<button data-shape="${id}">${icon(glyph)}${name}${icon('check')}</button>`).join('');
  $('quantity').innerHTML=[2,3,5].map(n=>`<button data-count="${n}">${n}</button>`).join('');
  function syncOptions(){
    for(const btn of options.querySelectorAll('[data-shape]'))btn.setAttribute('aria-pressed',String(shape===btn.dataset.shape));
    for(const btn of options.querySelectorAll('[data-count]'))btn.setAttribute('aria-pressed',String(count===Number(btn.dataset.count)));
    $('pinRail').title=shape==='dock'?'浮动长列表':'停靠左侧';
    $('pinRail').setAttribute('aria-label',$('pinRail').title);
    $('pinRail').innerHTML=icon(shape==='dock'?'arrow':'rail');
    $('sizeRail').title=shape==='mini'?'浮动长列表':'精简列表';
    $('sizeRail').setAttribute('aria-label',$('sizeRail').title);
    $('sizeRail').innerHTML=icon(shape==='mini'?'stretch':'list');
  }
  // Intrinsic labels track font substitutions, text scaling and zoom, including folded tabs.
  const probes=tabs.map(tab=>{
    const probe=document.createElement('i');
    probe.className='probe';probe.setAttribute('aria-hidden','true');
    probe.textContent=labelOf(tab);tab.append(probe);
    return probe;
  });
  function fit(){
    const strip=$('switcher'),w=strip.clientWidth;
    if(!w)return;
    const visible=tabs.slice(0,count),gap=parseFloat(getComputedStyle(strip).columnGap);
    const space=w-gap*(count-1);
    const widths=visible.map((t,i)=>{
      return Math.ceil(probes[i].getBoundingClientRect().width+t.querySelector('svg').getBoundingClientRect().width+24);
    });
    const equal=count===2&&Math.max(...widths)<=space/2;
    const main=queuePanel.active;
    const side=Math.min((space-widths[main])/(count-1),space/(count+0.8));
    const secondary=Math.max(Math.min(31,space/count),Math.floor(side));
    const showOthers=widths.every((n,i)=>i===main||n<=secondary);
    visible.forEach((tab,i)=>{
      const size=equal?space/2:i===main?space-secondary*(count-1):secondary;
      tab.style.flexBasis=size+'px';
      tab.classList.toggle('hasText',equal||i===main||showOthers);
      tab.classList.toggle('needsTip',!equal&&((i!==main&&!showOthers)||widths[i]>size));
    });
    strip.dataset.fit=equal?'equal':'primary';
  }
  const tooltip=document.createElement('div');
  tooltip.id='tabName';tooltip.setAttribute('aria-hidden','true');rail.append(tooltip);
  const removeTip=()=>tooltip.classList.remove('on');
  tabs.forEach(tab=>{
    const reveal=()=>{
      if(!tab.classList.contains('needsTip'))return;
      tooltip.textContent=labelOf(tab);
      tooltip.style.top=(tab.offsetTop+tab.offsetHeight+4)+'px';
      tooltip.style.left=Math.max(4,Math.min(rail.clientWidth-tooltip.offsetWidth-4,tab.offsetLeft+(tab.offsetWidth-tooltip.offsetWidth)/2))+'px';
      tooltip.classList.add('on');
    };
    tab.addEventListener('pointerenter',reveal);
    tab.addEventListener('focus',()=>{if(tab.matches(':focus-visible'))reveal();});
    for(const name of ['blur','pointerleave','click'])tab.addEventListener(name,removeTip);
  });
  function setCount(n){
    count=n;
    if(queuePanel.active>=n)queuePanel.select(view.sid?0:1);
    tabs.forEach((t,i)=>t.hidden=i>=n);
    if(['line','face'].includes(shape))setShape('mini');
    if(shape==='dock'&&mobile.matches)menu(true);
    fit();syncOptions();
  }
  function move(x,y){
    const limitX=Math.max(0,innerWidth-rail.offsetWidth-8);
    const limitY=Math.max(0,innerHeight-rail.offsetHeight-8);
    rail.style.left=Math.min(limitX,Math.max(8,x))+'px';
    rail.style.top=Math.min(limitY,Math.max(8,y))+'px';
  }
  function place(){
    if(shape==='dock'){rail.style.left='';rail.style.top='';return;}
    const mobileOrSmall=innerWidth<1040||!view.brief;
    const x=mobileOrSmall?innerWidth-rail.offsetWidth-15:20;
    const y=mobileOrSmall?innerHeight-rail.offsetHeight-22:86;
    move(pos?.x??x,pos?.y??y);
  }
  function setShape(next,animate=true){
    const old=rail.getBoundingClientRect();
    shape=next;
    body.dataset.shape=next;
    body.classList.remove('collapsed');
    menu(false);
    if(shape==='dock')pos=null;
    removeTip();syncOptions();refresh();
    if(shape==='dock'&&mobile.matches&&animate)menu(true);
    if(animate&&!reduce.matches&&!drag&&shape!=='dock'){
      const now=rail.getBoundingClientRect();
      rail.getAnimations().forEach(a=>a.cancel());
      const dx=Math.max(-160,Math.min(160,old.left-now.left)),dy=Math.max(-120,Math.min(120,old.top-now.top));
      rail.animate([{opacity:.42,transform:`translate(${dx}px,${dy}px) scale(.88)`},{opacity:1,transform:'none'}],{duration:265,easing:'cubic-bezier(.18,.74,.2,1)'});
    }
  }
  function expand(){if(shape!=='dock')setShape('dock');}
  function navigated(){
    if(!view.brief&&['float','mini'].includes(shape))setShape('face');
    else if(view.brief&&shape==='face'&&innerWidth>=1040&&pos===null)setShape('mini');
    place();
  }
  function reading(){
    if(shape==='dock'&&mobile.matches)menu(false);
    if(innerWidth<1040&&['float','mini'].includes(shape))setShape('face');
  }
  function compare(review){
    arrived=[];
    filter='waiting';
    if(['line','face'].includes(shape)||mobile.matches)setShape('mini');
    refresh();
    if(review)$('trayRows').scrollTop=0;
  }
  function deliver(items){
    arrived=items.map(t=>t.id);
    filter='waiting';
    queuePanel.select(1);
    if(['line','face'].includes(shape)||mobile.matches)setShape('mini');
    refresh();
  }
  function dragStart(e){
    if(e.button!==0)return;
    const rect=rail.getBoundingClientRect();
    drag={x:e.clientX,y:e.clientY,dx:e.clientX-rect.left,dy:e.clientY-rect.top,id:e.pointerId,moved:false};
    e.currentTarget.setPointerCapture(e.pointerId);
  }
  for(const el of [$('grip'),$('awake')]){
    el.onpointerdown=dragStart;
    el.onpointermove=e=>{
      if(!drag||drag.id!==e.pointerId)return;
      if(!drag.moved&&Math.hypot(e.clientX-drag.x,e.clientY-drag.y)<5)return;
      drag.moved=true;
      if(shape==='dock')setShape('float',false);
      pos={x:e.clientX-drag.dx,y:e.clientY-drag.dy};move(pos.x,pos.y);
    };
    el.onlostpointercapture=()=>{
      if(drag?.moved){el.dataset.moved='yes';setTimeout(()=>delete el.dataset.moved,50);}
      drag=null;
    };
    el.onkeydown=e=>{
      const vector={ArrowLeft:[-1,0],ArrowRight:[1,0],ArrowUp:[0,-1],ArrowDown:[0,1]}[e.key];
      if(!vector)return;
      e.preventDefault();if(shape==='dock')setShape('float',false);
      pos={x:rail.offsetLeft+vector[0]*16,y:rail.offsetTop+vector[1]*16};move(pos.x,pos.y);
    };
  }
  function choices(key,current,items){
    return `<div class="filters">${items.map(([id,title])=>`<button data-${key}="${id}" aria-pressed="${current===id}">${title}</button>`).join('')}</div>`;
  }
  const tinyJob=t=>act('detail',t.id,symbol(t.status)+short(t.title)+`<small>${t.issueDay?'v'+t.rev:agents[t.owner]}</small>`,'tinyRow',t.title+' · '+statusText(t));
  const tinySession=s=>act('session',s.id,icon(s.draft?'pencil':'chat')+short(s.title)+'<small>'+esc(s.time)+'</small>','tinyRow',s.title);
  function updateSessions(){
    const pid=view.sid?sess(view.sid).project:view.project>=0?view.project:lastProject;
    const recent=sessions.slice().sort((a,b)=>Number(b.id===view.sid)-Number(a.id===view.sid)||(b.order||0)-(a.order||0));
    const visible=scope==='recent'?recent.slice(0,3):recent.filter(s=>s.project===pid);
    $('shortSessions').innerHTML=choices('scope',scope,[['recent','最近 3 个'],['project','当前项目']])+
      (scope==='project'?'<p>'+esc(projectName(pid))+'</p>':'')+visible.map(tinySession).join('')+
      '<button class="seeAll" data-full>完整会话列表 '+icon('arrow')+'</button>';
  }
  function reconcileArrivals(){
    for(const el of $('trayRows').querySelectorAll('[data-key]')){
      el.hidden=arrived.includes(el.dataset.key)&&waiting(task(el.dataset.key));
    }
  }
  function refresh(){
    updateSessions();
    arrived=arrived.filter(id=>task(id)&&waiting(task(id)));
    reconcileArrivals();
    const hits=queuePanel.queue;
    const pending=hits.filter(t=>t.issueDay);
    const current=filter==='waiting'?hits:jobs.filter(t=>t.status===1);
    $('shortTasks').innerHTML=choices('filter',filter,[['waiting','待验收 '+hits.length],['running','进行中 '+jobs.filter(t=>t.status===1).length]])+
      (filter==='waiting'&&view.brief?`<p>研究简报 · ${bulletin.review?pending.length+' 期待验收':'仅供阅读，无需验收'}</p>`:'')+
      (current.filter(t=>!arrived.includes(t.id)).map(tinyJob).join('')||(!arrived.length?'<p>这里暂时没有任务</p>':''))+
      '<button class="seeAll" data-do="tasks">全部任务 '+icon('arrow')+'</button>';
    $('dailySheet').innerHTML=bulletin.list();
    $('projectsSheet').innerHTML=projects.map(p=>`<button class="tinyRow" data-project="${p.id}">${icon('folder')}${short(p.name)}<small>${sessions.filter(s=>s.project===p.id).length}</small></button>`).join('');
    $('doneSheet').innerHTML=jobs.filter(t=>t.status===4).map(tinyJob).join('')||'<p>暂无已完成任务</p>';
    $('awake').querySelector('span').textContent=hits.length?hits.length+' 项交付等你验收':'暂无待验收事项';
    rail.classList.toggle('notify',hits.length>0);
    $('awake').title=$('awake').querySelector('span').textContent;
    $('arrivals').hidden=!arrived.length||queuePanel.active!==1;
    $('arrivals').innerHTML=arrived.length?`<div>${brand}<strong>${arrived.length} 项新交付</strong><button id="clearArrivals">收起</button></div>${arrived.map(id=>tinyJob(task(id))).join('')}`:'';
    rail.classList.toggle('hasBatch',arrived.length>0&&queuePanel.active===1);
    fit();place();
  }
  rail.addEventListener('click',e=>{
    const b=e.target.closest('button');if(!b)return;
    if(b.dataset.scope){scope=b.dataset.scope;refresh();}
    if(b.dataset.filter){filter=b.dataset.filter;arrived=[];refresh();}
    if(b.hasAttribute('data-full'))setShape('float');
    if(b.dataset.project){scope='project';lastProject=Number(b.dataset.project);expand();queuePanel.select(0);
      const folder=treeButton(b.dataset.project);
      if(folder.getAttribute('aria-expanded')==='false')folder.click();
      treeButton(b.dataset.project).focus();
    }
    if(b.id==='clearArrivals'){arrived=[];refresh();}
  });
  const treeButton=id=>$('tree').querySelector('[data-do=fold][data-id="'+id+'"]');
  options.onclick=e=>{
    const b=e.target.closest('button');if(!b)return;
    if(b.dataset.shape)setShape(b.dataset.shape);
    if(b.dataset.count)setCount(Number(b.dataset.count));
    options.hidePopover();
    if(b.id==='homeBrief')bulletin.visit();
  };
  $('brief').addEventListener('pointerdown',e=>{
    if(innerWidth<1040&&['float','mini'].includes(shape)&&!e.target.closest('button'))setShape('face');
  });
  $('grip').onclick=e=>{if(!e.currentTarget.dataset.moved)setShape(shape==='dock'?'float':'dock');};
  $('pinRail').onclick=()=>setShape(shape==='dock'?'float':'dock');
  $('sizeRail').onclick=()=>setShape(shape==='mini'?'float':'mini');
  $('minRail').onclick=()=>setShape('line');
  $('silence').onclick=()=>setShape('face');
  $('awake').onclick=e=>{if(!e.currentTarget.dataset.moved)setShape('mini');};
  $('toBrief').onclick=()=>bulletin.visit();
  const observer=new ResizeObserver(()=>{fit();place();});
  observer.observe(rail);
  probes.forEach(p=>observer.observe(p));
  document.fonts.ready.then(fit);
  document.fonts.addEventListener('loadingdone',fit);
  window.addEventListener('resize',()=>{fit();place();});
  return {refresh,updateSessions,expand,setShape,reading,compare,deliver,navigated,reconcileArrivals};
})();
if(location.hash==='#chat')listDock.setShape('dock',false);
else {
  go({brief:22,project:3},false);
  queuePanel.select(1);
  listDock.setShape(innerWidth<1040?'face':'mini',false);
}
