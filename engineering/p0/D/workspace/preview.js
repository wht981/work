'use strict';
// The same floating surface belongs to both lists. It stays inside the rail's
// interaction boundary, while the popover layer escapes the scrolling panels.
(() => {
  const card=document.createElement('section');
  card.id='rowPreview';
  card.popover='manual';
  card.setAttribute('role','dialog');
  card.setAttribute('aria-labelledby','previewTitle');
  rail.append(card);
  const selector='.chatLine,#trayRows > .listSection .entry[data-key]';
  const marks={
    Codex:'<path d="M5 18a5 5 0 0 1-.3-9.6A7.2 7.2 0 0 1 18 7a5.6 5.6 0 0 1 1 11H5Z"/><path d="m7 10 2.6 2.5L7 15m5 0h4"/>',
    OpenCode:'<path fill="currentColor" stroke="none" fill-rule="evenodd" d="M3 2h18v20H3zm4 4v12h10V6z"/><path stroke="none" fill="currentColor" opacity=".45" d="M7 10h7v8H7z"/>',
    Claude:'<path d="M12 2v20M2 12h20M5 5l14 14M5 19 19 5M8 3l8 18M3 8l18 8M3 16l18-8M8 21l8-18"/>',
    Qwen:'<g stroke="#7867be" stroke-width="1.9" stroke-linejoin="round">'+[0,120,240].map(deg=>
      '<path transform="rotate('+deg+' 12 12)" d="m12 2 5 8-3 5-5-8-2 3h-4l4-7h4"/>').join('')+'</g>',
    GPT:'<g stroke-width="1.6">'+[0,60,120,180,240,300].map(deg=>
      '<path transform="rotate('+deg+' 12 12)" d="M9 10.3V5.5a5 5 0 0 1 9 1L12 10"/>').join('')+'</g>',
    fallback:'<path d="M4 5h16v14H4zM8 9l3 3-3 3m5 0h3"/>'
  };
  function glyph(name){
    const key=Object.keys(marks).find(prefix=>name.startsWith(prefix))||'fallback';
    return '<span class="clientMark" role="img" aria-label="'+esc(name)+'" title="'+esc(name)+'">'+
      '<svg aria-hidden="true" class="ic" viewBox="0 0 24 24">'+marks[key]+'</svg></span>';
  }
  window.listTrial.glyph=glyph;
  function context(sessions){
    const pairs=new Map(sessions.map(s=>[s.client+' / '+s.model,s]));
    return [...pairs.values()].map(s=>'<span class="pair">'+glyph(s.client)+glyph(s.model)+'</span>').join('');
  }
  // Synthetic update times for seeded tasks only. No clock or remote activity feed.
  const timeByTask={
    'WK-42':'10:24','WK-46':'10:32','WK-45':'09:56','WK-43':'昨天','WK-44':'昨天','WK-47':'昨天','WK-41':'周一',
    'AT-18':'10:05','AT-19':'昨天','RD-06':'昨天','RD-05':'周一','BL-02':'周一',
    'SG-01':'刚刚','SG-02':'刚刚','DC-01':'12 分钟前','DC-02':'昨天','ML-01':'12 分钟前','ML-02':'周一'
  };
  function content(line){
    const chat=!!line.dataset.chat;
    const item=chat?sess(line.dataset.chat):task(line.dataset.key);
    const tasks=chat?related(item.id):[item];
    const chats=chat?[item]:item.links.map(sess).filter(Boolean);
    const detail=chat?item.messages.at(-1)?.question||'还没有消息':item.condition||item.body;
    const time=chat?item.time:item.history.length||item.id.startsWith('T-')?'刚刚':timeByTask[item.id];
    const state=chat?(item.draft?'有草稿':''):statusText(item);
    const references=tasks.filter(t=>window.taskRowTrial?.issueFor(t));
    const github=references.length?'<div class="references"><span>GitHub</span>'+references.map(t=>
      act('issuePreview',t.id,'#'+window.taskRowTrial.issueFor(t),'ref','查看模拟工单 · '+t.title)).join('')+'</div>':'';
    const actions=chat?act('chatLinks',item.id,icon('link')+'关联任务 '+tasks.length,'relatedLink')+
      act('session',item.id,'进入会话'+icon('arrow'),'jumpLink'):
      act('taskLinks',item.id,icon('link')+'关联会话 '+chats.length,'relatedLink')+
      act('detail',item.id,'查看任务'+icon('arrow'),'jumpLink');
    return '<div class="previewMain"><div><strong id="previewTitle">'+esc(item.title)+'</strong>'+
      '<p>'+esc(detail)+'</p>'+(state?'<small>'+esc(state)+'</small>':'')+'</div>'+
      '<div class="previewInfo">'+(time?'<time>'+esc(time)+'</time>':'')+
      '<span class="previewProject">'+icon('folder')+esc(projectName(item.project))+'</span>'+context(chats)+'</div></div>'+
      github+'<div class="previewActions">'+actions+'</div>';
  }

  let source,anchor,closeTimer,changeTimer,returning=false;
  let pendingLine;
  function cancel(){clearTimeout(closeTimer);clearTimeout(changeTimer);pendingLine=null;}
  function hide(restore=false){
    cancel();
    if(!source)return;
    const button=anchor;
    source=null;anchor=null;
    button?.removeAttribute('aria-controls');
    if(card.matches(':popover-open'))card.hidePopover();
    if(restore&&button?.isConnected){
      returning=true;button.focus({preventScroll:true});returning=false;
    }
    setTimeout(queuePanel.settle,0);
  }
  function place(){
    const row=source.getBoundingClientRect(),edge=rail.getBoundingClientRect();
    const {width,height}=card.getBoundingClientRect();
    let x=edge.right+5,y=row.top-8;
    if(x+width>innerWidth-8){
      x=edge.left-width-5;
      if(x<8){
        x=Math.max(8,Math.min(row.left,innerWidth-width-8));
        const above=row.top-13,below=innerHeight-row.bottom-13;
        card.style.maxHeight=Math.max(above,below)+'px';
        y=above>below?row.top-Math.min(height,above)-5:row.bottom+5;
      }
    }
    card.style.left=x+'px';
    card.style.top=Math.max(8,Math.min(y,innerHeight-card.offsetHeight-8))+'px';
  }
  function show(line){
    cancel();
    if(!line?.isConnected||modal.open||$('projectOptions').matches(':popover-open')||!line.offsetHeight)return;
    if(line===source)return;
    hide();
    source=line;
    anchor=line.querySelector('.rowHost')?.shadowRoot?.querySelector('button.entry')||line.querySelector('button');
    anchor?.setAttribute('aria-controls',card.id);
    card.innerHTML=content(line);
    card.style.maxHeight='calc(100dvh - 16px)';
    card.showPopover();place();
  }
  function leave(){
    cancel();
    closeTimer=setTimeout(()=>{
      if(!card.matches(':hover,:focus-within')&&!source?.matches(':hover'))hide();
    },210);
  }
  // Follow a diagonal path into a card without activating the rows crossed on the way.
  // A brief pause selects the row at rest. Traveling into the card gets more time.
  let lastPoint;
  function aim(e){
    if(!source||!lastPoint)return false;
    const box=card.getBoundingClientRect(),start=source.getBoundingClientRect();
    const dx=e.clientX-lastPoint.x,dy=e.clientY-lastPoint.y;
    if(box.left>=start.right||box.right<=start.left){
      const toRight=box.left>=start.right;
      return (toRight?dx>0:dx<0)&&Math.abs(dy)<=Math.abs(dx)*3&&
        e.clientY>=Math.min(box.top,start.top)-8&&e.clientY<=Math.max(box.bottom,start.bottom)+8;
    }
    return box.top>=start.bottom?dy>0:dy<0;
  }
  function track(e){
    if(e.pointerType==='touch'||card.contains(e.target)||card.matches(':focus-within'))return;
    const line=e.target.closest(selector);
    const toward=source!==line&&aim(e);
    lastPoint={x:e.clientX,y:e.clientY};
    if(!line){
      // Keep tracking the pointer across the gutter between a row and the card.
      if(toward)leave();
      return;
    }
    if(line===source){cancel();return;}
    cancel();
    if(!source)show(line);
    else {pendingLine=line;changeTimer=setTimeout(()=>show(line),toward?225:95);}
  }
  // A dialog closing under a stationary pointer must not open the next card.
  rail.addEventListener('pointermove',track);
  window.addEventListener('pointermove',e=>{
    if(!source||rail.contains(e.target)||e.pointerType==='touch')return;
    if(aim(e))leave();
    lastPoint={x:e.clientX,y:e.clientY};
  });
  rail.addEventListener('pointerout',e=>{
    const line=e.target.closest(selector);
    if(line&&!line.contains(e.relatedTarget))leave();
  });
  card.addEventListener('pointerenter',cancel);
  card.addEventListener('pointerleave',leave);
  rail.addEventListener('focusin',e=>{
    if(returning||card.contains(e.target))return;
    const first=e.composedPath()[0];
    const line=e.target.closest(selector);
    if(line&&first.matches('.session:focus-visible,.entry:focus-visible,.openFallback:focus-visible'))show(line);
    else hide();
  });
  rail.addEventListener('focusout',e=>{
    if(source&&!card.contains(e.relatedTarget)&&!source.contains(e.relatedTarget))leave();
  });
  window.addEventListener('keydown',e=>{
    if(e.isComposing||composition||modal.open)return;
    if($('projectOptions').matches(':popover-open')&&e.key==='Escape'){
      e.preventDefault();e.stopPropagation();$('projectOptions').hidePopover();
      treeButton()?.focus({preventScroll:true});return;
    }
    if(!source)return;
    if(e.key==='Escape'||e.key==='ArrowLeft'&&card.contains(e.target)){
      e.preventDefault();e.stopPropagation();hide(card.contains(e.target));return;
    }
    if(e.key==='ArrowRight'&&source.contains(e.target)){
      e.preventDefault();e.stopPropagation();card.querySelector('button')?.focus();return;
    }
    if(e.key==='Tab'&&card.contains(e.target)){
      const actions=card.querySelectorAll('button');
      if(e.target===(e.shiftKey?actions[0]:actions[actions.length-1])){
        e.preventDefault();hide(true);
      }
    }
  },true);
  function treeButton(){return $('tree').querySelector('[data-do=projectOptions]');}
  card.addEventListener('click',e=>{
    const btn=e.target.closest('button');
    if(!btn)return;
    e.stopPropagation();
    const {do:action,id}=btn.dataset;
    hide();
    if(action==='detail')window.taskRowTrial?.setCurrent(id);
    run(action,id);
  });
  window.addEventListener('pointerdown',e=>{if(!card.contains(e.target))hide();},true);
  window.addEventListener('click',e=>{if(!card.contains(e.target))hide();},true);
  window.addEventListener('scroll',e=>{
    // Reflow or restoring the draft can scroll the chat while the pointer enters
    // this preview. Only a scroll along the source's ancestor chain can move it.
    if(!source||card.contains(e.target)||!e.target.contains?.(source))return;
    // Browser focus or scrollIntoView can finish after the row receives the pointer.
    if(pendingLine?.matches(':hover'))show(pendingLine);
    else if(source.matches(':hover,:focus-within')&&source.offsetHeight)place();
    else hide();
  },true);
  window.addEventListener('resize',()=>hide());
  window.addEventListener('blur',()=>hide());
  window.listTrial.hidePreview=hide;
  window.listTrial.previewOpen=()=>!!source;
})();
