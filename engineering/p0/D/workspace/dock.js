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
    syncSide();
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
  let usingKeys=false,attached=true;
  let side='left', edgeTimer, hideTimer, closing, opening;
  const floating=()=>shape==='float'||shape==='mini';
  const nearSide=x=>attached&&(side==='left'?x<10:x>innerWidth-10);
  const sideLabel=()=>side==='left'?'左侧':'右侧';
  function syncSide(){
    body.dataset.side=side;
    const pin='停靠'+sideLabel();
    const dockOption=options.querySelector('[data-shape=dock]');
    dockOption.childNodes[1].nodeValue=pin;
    $('pinRail').title=shape==='dock'?'取消停靠':pin;
    $('pinRail').setAttribute('aria-label',$('pinRail').title);
  }
  function keepPanel(){
    clearTimeout(hideTimer);hideTimer=null;
    closing?.();closing=null;
  }
  function closePanel(){
    if(!floating())return;
    keepPanel();
    const finish=()=>{
      if(rail.contains(document.activeElement)){
        if(view.sid)restoreDraft();
        else (view.brief?$('brief'):$('modes').querySelector('.active')).focus({preventScroll:true});
      }
      setShape('face',false);
    };
    if(reduce.matches)return finish();
    closing=morph(false,finish);
  }
  function maybeHide(){
    clearTimeout(hideTimer);hideTimer=null;
    if(!floating()||drag||closing)return;
    hideTimer=setTimeout(()=>{
      hideTimer=null;
      if(!floating()||drag||options.matches(':popover-open')||modal.open||body.classList.contains('tuning')||
          rail.matches(':hover')||(usingKeys&&rail.contains(document.activeElement)))return;
      closePanel();
    },210);
  }
  function showAtEdge(keyboard=false){
    clearTimeout(edgeTimer);edgeTimer=null;
    if(modal.open||options.matches(':popover-open')||drag)return;
    if(!small())return;
    setShape('float',false);
    keepPanel(); // The focused preview row may have just been replaced.
    if(!reduce.matches)opening=morph(true);
    if(keyboard)tabs[queuePanel.active].focus({preventScroll:true});
  }

  document.addEventListener('keydown',()=>{usingKeys=true;},true);
  document.addEventListener('pointermove',e=>{
    if(e.pointerType==='touch'||e.buttons||drag||modal.open||options.matches(':popover-open'))return;
    usingKeys=false;
    const near=nearSide(e.clientX);
    if(!near){clearTimeout(edgeTimer);edgeTimer=null;}
    if(small()&&near&&!edgeTimer&&!previewing()&&!arrived.length){
      edgeTimer=setTimeout(()=>showAtEdge(),150);
    }
    if(!floating())return;
    const r=rail.getBoundingClientRect();
    // Keep the short path from the edge to the floating sheet traversable.
    if(near||rail.contains(e.target)||
      (attached&&e.clientY>=r.top&&e.clientY<=r.bottom&&(side==='left'?e.clientX<r.left:e.clientX>r.right))){
      keepPanel();
    }else if(!hideTimer&&!closing)maybeHide();
  });
  rail.addEventListener('pointerenter',keepPanel);
  // Use real pointer movement to dismiss. Resizing the panel also generates
  // pointerleave, even if the user is still holding the mouse still.
  rail.addEventListener('focusout',e=>{if(!rail.contains(e.relatedTarget))maybeHide();});
  document.addEventListener('pointerout',e=>{
    if(e.relatedTarget)return;
    clearTimeout(edgeTimer);edgeTimer=null;
    maybeHide();
  });
  modal.addEventListener('close',maybeHide);
  options.addEventListener('beforetoggle',e=>{
    if(e.newState!=='open')return;
    keepPanel();
    const r=$('layout').getBoundingClientRect();
    options.style.left=Math.max(8,Math.min(innerWidth-234,r.right-180))+'px';
    options.style.top=Math.max(8,Math.min(innerHeight-334,r.bottom+5))+'px';
  });
  options.addEventListener('toggle',()=>{if(!options.matches(':popover-open'))keepPanel();});
  window.addEventListener('keydown',e=>{
    if(e.key!=='Escape'||body.classList.contains('tuning')||window.listTrial?.previewOpen?.()||$('projectOptions')?.matches(':popover-open')||!floating()||modal.open||e.isComposing||options.matches(':popover-open'))return;
    e.preventDefault();e.stopPropagation();
    closePanel();
  },true);
  // One face position drives both the folded bubble and the open sheet.
  // A free face keeps its coordinates. A snapped face follows its edge on resize.
  function anchor(){
    const right=side==='right';
    const x=attached?(right?innerWidth-58:10):pos.x;
    const y=pos?.y??(innerWidth<1040?innerHeight-70:86);
    return {x:Math.max(8,Math.min(innerWidth-56,x)),y:Math.max(8,Math.min(innerHeight-56,y))};
  }
  function remember(x,y,snap=false){
    side=x+24>innerWidth/2?'right':'left';
    attached=snap||x<=36||x+48>=innerWidth-36;
    pos={x,y};
    syncSide();
  }
  function releasePanel(){
    const r=rail.getBoundingClientRect();
    const right=r.left+r.width/2>innerWidth/2;
    remember(right?r.right-48:r.left,rail.classList.contains('fromBottom')?r.bottom-48:r.top,true);
    place();
    if(!reduce.matches){
      const dx=r.left-rail.getBoundingClientRect().left;
      if(dx)rail.animate([{transform:'translateX('+dx+'px)'},{transform:'none'}],
        {duration:235,easing:'cubic-bezier(.22,.76,.22,1)'});
    }
  }
  function move(x,y){
    const limitX=innerWidth-rail.offsetWidth-8,limitY=innerHeight-rail.offsetHeight-8;
    rail.style.left=Math.max(8,Math.min(limitX,x))+'px';
    rail.style.top=Math.max(8,Math.min(limitY,y))+'px';
  }
  function place(){
    if(small()){geometry();return;}
    if(shape==='dock'){
      rail.classList.remove('fromBottom');
      rail.classList.toggle('fromRight',side==='right');
      rail.style.left='';rail.style.top='';return;
    }
    if(drag?.panel){move(drag.panel.x,drag.panel.y);return;}
    const {x,y}=anchor(),above=y+24>innerHeight/2,right=side==='right';
    rail.classList.toggle('fromRight',right);
    rail.classList.toggle('fromBottom',above);
    const room=above?y+40:innerHeight-y-8;
    rail.style.setProperty('--room',Math.max(430,room)+'px');
    move(right?x+48-rail.offsetWidth:x,above?y+48-rail.offsetHeight:y);
  }
  // Reveal the list around the original face without scaling the type.
  function morph(open,finish){
    const r=rail.getBoundingClientRect(),{x,y}=anchor();
    const startX=x-r.left,startY=y-r.top;
    const folded='inset('+[startY,r.width-startX-48,r.height-startY-48,startX].map(n=>n+'px').join(' ')+' round 24px)';
    const expanded='inset(-40px -40px -40px -40px round 20px)';
    const opts={duration:open?315:215,easing:open?'cubic-bezier(.2,.72,.23,1)':'cubic-bezier(.45,0,.66,1)',fill:'both'};
    const frames=(a,b)=>open?[a,b]:[b,a];
    const head=$('whisper'),p=head.getBoundingClientRect();
    const shift='translate('+(x+1-p.left)+'px,'+(y+1-p.top)+'px)';
    const animations=[
      rail.animate({clipPath:frames(folded,expanded)},opts),
      head.animate({transform:frames(shift,'none')},opts),
      ...[$('handles'),$('switcher'),$('sheets'),$('arrivals'),rail.querySelector('.help')].map(el=>
        el.animate({opacity:frames(0,1)},opts))
    ];
    const stop=()=>{for(const a of animations)a.cancel();};
    animations[0].onfinish=()=>{stop();if(finish)finish();};
    return stop;
  }
  function setShape(next,animate=true){
    const old=rail.getBoundingClientRect();
    const wasSmall=small();
    opening?.();opening=null;
    keepPanel();
    clearTimeout(edgeTimer);edgeTimer=null;
    resetPreview();
    shape=next;
    body.dataset.shape=next;
    body.classList.remove('collapsed');
    menu(false);

    removeTip();syncOptions();refresh();
    if(shape==='dock'&&mobile.matches&&animate)menu(true);
    if(!animate&&small())for(const a of rail.getAnimations())a.finish();
    if(animate&&!reduce.matches&&!drag&&shape!=='dock'&&!(small()&&wasSmall)){
      const now=rail.getBoundingClientRect();
      rail.getAnimations().forEach(a=>a.cancel());
      const dx=Math.max(-160,Math.min(160,old.left-now.left)),dy=Math.max(-120,Math.min(120,old.top-now.top));
      rail.animate([{opacity:.42,transform:`translate(${dx}px,${dy}px) scale(.88)`},{opacity:1,transform:'none'}],{duration:265,easing:'cubic-bezier(.18,.74,.2,1)'});
    }
  }
  function expand(){if(shape!=='dock')setShape('dock');}
  function navigated(){
    if(!view.brief&&['float','mini'].includes(shape))setShape('face');
    else if(small()&&previewing())withdraw(true);
    place();
  }
  function reading(){
    if(shape==='dock'&&mobile.matches)menu(false);
    if(innerWidth<1040&&['float','mini'].includes(shape))setShape('face');
  }
  function compare(review){
    keepPanel();
    arrived=[];
    filter='waiting';
    if(small()||mobile.matches&&!floating())setShape('mini');

    refresh();
    keepPanel();
    if(review)$('trayRows').scrollTop=0;
  }
  function deliver(items){
    arrived=items.map(t=>t.id);
    filter='waiting';
    queuePanel.select(1);
    if(small()){refresh();announce();return;}
    if(mobile.matches)setShape('mini');
    refresh();
  }
  function dragStart(e){
    if(e.button!==0)return;
    opening?.();opening=null;
    const face=e.currentTarget===awake;
    const rect=face?awake.querySelector('.face').getBoundingClientRect():rail.getBoundingClientRect();
    clearTimeout(edgeTimer);edgeTimer=null;
    keepPanel();
    if(small())cancelTimers();
    drag={face,x:e.clientX,y:e.clientY,dx:e.clientX-rect.left+(face?8:0),dy:e.clientY-rect.top+(face?8:0),id:e.pointerId,moved:false};
    e.currentTarget.setPointerCapture(e.pointerId);
  }
  for(const el of [$('grip'),$('awake')]){
    el.onpointerdown=dragStart;
    el.onpointermove=e=>{
      if(!drag||drag.id!==e.pointerId)return;
      if(!drag.moved&&Math.hypot(e.clientX-drag.x,e.clientY-drag.y)<5)return;
      rail.classList.add('moving');
      if(!drag.moved&&drag.face&&shape!=='face')setShape('face',false);
      drag.moved=true;
      if(shape==='dock')setShape('float',false);
      const next={x:e.clientX-drag.dx,y:e.clientY-drag.dy};
      if(drag.face){attached=false;pos=next;}else drag.panel=next;
      place();
    };
    el.onlostpointercapture=()=>{
      if(drag?.moved){el.dataset.moved='yes';setTimeout(()=>delete el.dataset.moved,50);}
      const moved=drag?.moved;
      drag=null;
      if(moved&&floating())releasePanel();
      else if(moved&&small()){remember(pos.x,pos.y);place();}
      rail.classList.remove('moving');
      if(small()&&transient)linger();
    };
    el.onkeydown=e=>{
      const vector={ArrowLeft:[-1,0],ArrowRight:[1,0],ArrowUp:[0,-1],ArrowDown:[0,1]}[e.key];
      if(!vector)return;
      e.preventDefault();if(shape==='dock')setShape('float',false);
      const {x,y}=anchor();
      if(small())remember(x+vector[0]*16,y+vector[1]*16);
      else remember(vector[0]?vector[0]<0?10:innerWidth-58:x,y+vector[1]*16,true);
      place();
    };
  }
  function choices(key,current,items){
    return `<div class="filters">${items.map(([id,title])=>`<button data-${key}="${id}" aria-pressed="${current===id}">${title}</button>`).join('')}</div>`;
  }
  const tinyJob=t=>act('detail',t.id,symbol(t.status)+short(t.title)+`<small>${t.issueDay?'v'+t.rev:agents[t.owner]}</small>`,'tinyRow',t.title+' · '+statusText(t));
  const tinySession=s=>act('session',s.id,icon(s.draft?'pencil':'chat')+short(s.title)+'<small>'+esc(s.time)+'</small>','tinyRow',s.title);
  function updateSessions(){
    const pid=view.sid?sess(view.sid).project:view.project>=0?view.project:lastProject;
    const recent=sessions.filter(s=>!s.archived).sort((a,b)=>Number(b.id===view.sid)-Number(a.id===view.sid)||(b.order||0)-(a.order||0));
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
    awake.querySelector('span').textContent=arrived.length?arrived.length+' 项新交付':hits.length?hits.length+' 项交付等你验收':'暂无待验收事项';
    rail.classList.toggle('notify',hits.length>0);
    syncPreview();
    arrivals.hidden=!arrived.length||(!small()&&queuePanel.active!==1);
    $('arrivals').innerHTML=arrived.length?`<div><strong>${arrived.length} 项新交付</strong><button id="clearArrivals">收起</button></div>${arrived.map(id=>tinyJob(task(id))).join('')}<button id="viewQueue">全部待验收 · ${hits.length} ${icon('arrow')}</button>`:'';
    rail.classList.toggle('hasBatch',arrived.length>0&&queuePanel.active===1);
    fit();place();
  }
  rail.addEventListener('click',e=>{
    const b=e.target.closest('button');if(!b)return;
    if(b.dataset.scope){scope=b.dataset.scope;refresh();}
    if(b.dataset.filter){filter=b.dataset.filter;arrived=[];refresh();}
    if(b.hasAttribute('data-full'))setShape('float');
    if(b.dataset.project){window.listTrial?.projectMode(true);scope='project';lastProject=Number(b.dataset.project);expand();queuePanel.select(0);
      const folder=treeButton(b.dataset.project);
      if(folder.getAttribute('aria-expanded')==='false')folder.click();
      treeButton(b.dataset.project).focus();
    }
    if(b.id==='clearArrivals'||b.id==='viewQueue'){
      arrived=[];
      if(small()){queuePanel.select(1);showAtEdge();}
      else refresh();
    }
  });
  const treeButton=id=>$('tree').querySelector('[data-do=fold][data-id="'+id+'"]');
  options.onclick=e=>{
    const b=e.target.closest('button');if(!b)return;
    if(b.dataset.shape)setShape(b.dataset.shape);
    if(b.dataset.count)setCount(Number(b.dataset.count));
    options.hidePopover();
  };
  $('brief').addEventListener('pointerdown',e=>{
    if(innerWidth<1040&&['float','mini'].includes(shape)&&!e.target.closest('button'))setShape('face');
  });
  $('grip').onclick=e=>{if(!e.currentTarget.dataset.moved)setShape(shape==='dock'?'float':'dock');};
  $('pinRail').onclick=()=>setShape(shape==='dock'?'float':'dock');
  $('sizeRail').onclick=()=>setShape(shape==='mini'?'float':'mini');
  $('minRail').onclick=()=>floating()?closePanel():setShape('face');
  $('silence').onclick=()=>setShape('face');
  // The compact header and the arrivals list share one animated rail.
  const awake=$('awake'), arrivals=$('arrivals'), silence=$('silence');
  const small=()=>shape==='line'||shape==='face';
  const previewing=()=>rail.hasAttribute('data-preview');
  let openTimer, closeTimer, restTimer, transient=false;
  function cancelTimers(){
    clearTimeout(openTimer);clearTimeout(closeTimer);clearTimeout(restTimer);
  }
  function resetPreview(){
    cancelTimers();
    transient=false;
    rail.removeAttribute('data-preview');
  }
  function geometry(){
    const {x,y}=anchor();
    const right=x+24>innerWidth/2,above=y+24>innerHeight/2;
    const line=shape==='line', open=previewing();
    const w=Math.min(innerWidth-16,open?280:line?awake.querySelector('span').offsetWidth+94:48);
    const h=Math.min(innerHeight-16,open?94+arrived.length*40:48);
    rail.classList.toggle('fromRight',right);
    rail.classList.toggle('fromBottom',above);
    rail.style.setProperty('--bubble-w',w+'px');
    rail.style.setProperty('--bubble-h',h+'px');
    rail.style.left=Math.max(8,Math.min(innerWidth-w-8,right?x+48-w:x))+'px';
    rail.style.top=Math.max(8,Math.min(innerHeight-h-8,above?y+48-h:y))+'px';
  }
  function syncPreview(){
    if(!arrived.length&&(transient||previewing())){
      resetPreview();
      body.dataset.shape=shape='face';
      syncOptions();
    }
    const enabled=small()&&arrived.length>0;
    arrivals.inert=small()&&!previewing();
    silence.inert=shape==='face';
    awake.setAttribute('aria-expanded',String(!small()||previewing()));
    awake.setAttribute('aria-label',!small()?'收回列表，拖动换边':enabled?
      awake.querySelector('span').textContent+'，查看任务':'展开列表，拖动换边');
  }
  function showBubble(next,open=false){
    body.dataset.shape=shape=next;
    rail.toggleAttribute('data-preview',open);
    syncOptions();
    syncPreview();
    geometry();
  }
  function restAfter(ms){
    clearTimeout(restTimer);
    restTimer=setTimeout(()=>{
      if(!drag&&transient&&!previewing())showBubble('face');
    },ms);
  }
  function reveal(){
    cancelTimers();
    if(!small()||!arrived.length||drag)return;
    if(shape==='face')transient=true;
    showBubble('line',true);
  }
  function withdraw(immediate=false){
    cancelTimers();
    if(!small())return;
    if(immediate){showBubble('face');return;}
    if(previewing())showBubble('line');
    if(transient)restAfter(1350);
  }
  function linger(){
    cancelTimers();
    if(shape==='face')return;
    closeTimer=setTimeout(()=>{
      if(!drag&&!rail.matches(':hover')&&!rail.querySelector(':focus-visible'))withdraw();
    },210);
  }
  function announce(){
    cancelTimers();
    transient=shape==='face'||transient;
    showBubble('line');
    if(transient)restAfter(5400);
  }
  rail.addEventListener('pointerenter',e=>{
    if(e.pointerType==='touch'||!small()||drag||modal.open)return;
    if(!arrived.length){
      cancelTimers();
      openTimer=setTimeout(()=>{if(rail.matches(':hover'))showAtEdge();},165);
      return;
    }
    cancelTimers();
    if(previewing())return;
    // Passing over the resting face or starting a drag must not wake it.
    if(shape==='face'){
      openTimer=setTimeout(()=>{
        if(drag||modal.open||shape!=='face'||!arrived.length||!rail.matches(':hover'))return;
        transient=true;
        showBubble('line');
        openTimer=setTimeout(reveal,245);
      },150);
    }else openTimer=setTimeout(reveal,125);
  });
  rail.addEventListener('pointerleave',e=>{
    if(small())clearTimeout(openTimer);
    if(e.pointerType!=='touch'&&small()&&arrived.length&&!drag)linger();
  });
  rail.addEventListener('focusout',e=>{
    if(small()&&arrived.length&&!rail.contains(e.relatedTarget))linger();
  });
  window.addEventListener('keydown',e=>{
    if(!small()||!arrived.length||e.isComposing||modal.open||options.matches(':popover-open'))return;
    if(e.key==='Escape'&&(previewing()||rail.contains(e.target))){
      e.preventDefault();
      e.stopPropagation();
      const inside=rail.contains(e.target);
      withdraw(true);
      if(inside)awake.focus({preventScroll:true});
    }else if(e.target===awake&&e.key==='Enter'){
      e.preventDefault();
      reveal();
      arrivals.querySelector('.tinyRow')?.focus({preventScroll:true});
    }
  },true);
  document.addEventListener('pointerdown',e=>{
    if(!small()||!arrived.length||rail.contains(e.target)||modal.open)return;
    if(previewing()||transient)withdraw(true);
  });
  awake.onclick=e=>{
    if(e.currentTarget.dataset.moved)return;
    if(!small()){
      if(floating())closePanel();else setShape('face');
      return;
    }
    if(!arrived.length){showAtEdge(e.detail===0);return;}
    if(!previewing())reveal();
    else if(e.detail!==0)showAtEdge();
    else if(e.detail===0)arrivals.querySelector('.tinyRow')?.focus({preventScroll:true});
  };

  function resumePreview(row){
    if(!small()||!row.isConnected||!arrived.includes(row.dataset.id))return false;
    reveal();
    row.focus({preventScroll:true});
    return document.activeElement===row;
  }

  const observer=new ResizeObserver(()=>{fit();place();});
  observer.observe(rail);
  probes.forEach(p=>observer.observe(p));
  document.fonts.ready.then(fit);
  document.fonts.addEventListener('loadingdone',fit);
  window.addEventListener('resize',()=>{fit();place();});
  return {fit,refresh,resumePreview,updateSessions,expand,setShape,reading,compare,deliver,navigated,reconcileArrivals};
})();
if(location.hash==='#chat'||(['#tune','#compose','#scenarios'].includes(location.hash)&&location.search==='?trial=Lists'))listDock.setShape('dock',false);
else {
  go({brief:22,project:3},false);
  queuePanel.select(1);
  listDock.setShape('face',false);
}
