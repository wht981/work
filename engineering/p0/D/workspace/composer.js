'use strict';
// The combined workspace owns the textarea, session identity and navigation.
// Keep this one editor mounted across focus, route changes and long writing.
(() => {
  const style=document.createElement('link');
  style.rel='stylesheet';style.href='composer.css';
  const host=$('composer'),editor=host.querySelector('.editor'),tools=host.querySelector('.tools');
  const plus=tools.firstElementChild,route=$('route'),sendButton=$('send');
  const glyph=window.listTrial.glyph;
  const here=()=>sess(view.sid);
  const target=s=>s.agent===0?'Director':s.client;
  const mark=name=>name==='Director'?brand:glyph(name);
  const recipient=s=>s.direct?s.client:agents[s.agent];
  const button=(id,title,html)=>'<button type="button" id="'+id+'" aria-label="'+title+'" title="'+title+'">'+html+'</button>';
  const title=(el,name)=>{el.title=name;el.setAttribute('aria-label',name);};
  const expandPath='<svg class="ic" viewBox="0 0 24 24" aria-hidden="true"><path d="M14 4h6v6m0-6-7 7M4 14v6h6m-6 0 7-7"/></svg>';
  const shrinkPath='<svg class="ic" viewBox="0 0 24 24" aria-hidden="true"><path d="M20 10h-6V4m0 6 7-7M10 20v-6H4m6 0-7 7"/></svg>';
  host.classList.add('conversation');
  draft.rows=1;
  draft.setAttribute('aria-label','消息');
  draft.setAttribute('autocomplete','off');
  editor.insertAdjacentHTML('afterbegin','<div id="contextLine" hidden></div>');
  tools.insertAdjacentHTML('afterbegin',button('writeSize','展开长文编辑',expandPath));
  const size=$('writeSize'),context=$('contextLine');
  tools.prepend(plus);
  size.insertAdjacentHTML('afterend','<span id="composeHint">Shift + Enter 换行</span>');
  title(plus,'引用任务或新建任务');
  title(sendButton,'本地模拟发送 · Enter');
  editor.insertAdjacentHTML('beforeend','<div id="composeMenu" role="menu" hidden></div>');
  const menu=$('composeMenu');
  for(const el of [plus,route]){
    delete el.dataset.do;
    el.setAttribute('aria-haspopup','menu');
    el.setAttribute('aria-expanded','false');
    el.setAttribute('aria-controls',menu.id);
    el.onclick=()=>open(el);
  }
  const footer=host.querySelector('footer');
  footer.textContent='本地模拟 · 消息不会外发';
  let anchor=null, editing=false, lastId;
  function close(){
    if(!anchor)return;
    anchor.setAttribute('aria-expanded','false');
    menu.hidden=true;anchor=null;
  }
  function measure(){
    if(!view.sid||!draft.clientWidth)return;
    const s=here(),old=draft.scrollTop;
    const writing=editing||!!s.large||!!draft.value||!!s.quote;
    editor.classList.toggle('writing',writing);
    editor.classList.toggle('large',!!s.large);
    // Measure wrapping at the final width. Only the outer frame animates.
    draft.style.height='0px';
    const limit=Math.max(48,Math.min(168,Math.floor(innerHeight*.23)));
    const height=s.large?Math.max(limit,Math.floor(innerHeight*.48)):
      writing?Math.max(48,Math.min(limit,draft.scrollHeight)):24;
    draft.style.height=height+'px';
    editor.style.setProperty('--writing-height',height+'px');
    draft.scrollTop=old;
  }
  function restore(s){
    if(s.id!==lastId){close();editing=false;lastId=s.id;}
    const name=target(s);
    route.innerHTML=mark(name)+'<span class="recipient">'+esc(name)+'</span>'+
      '<span class="routeInfo">'+esc(s.direct?s.model:s.agent===0?'协调':agents[s.agent])+'</span>'+icon('down');
    title(route,'切换 Agent · '+[recipient(s),s.direct?'':s.client,s.model].filter(Boolean).join(' · '));
    draft.placeholder='想做点什么？';
    context.hidden=!s.quote;
    context.innerHTML=s.quote?'<span>'+icon('link')+short(s.quote)+button('unquote','移除引用',icon('close'))+'</span>':'';
    if(s.quote)$('unquote').onclick=()=>{delete s.quote;restore(s);resume();};
    size.innerHTML=s.large?shrinkPath:expandPath;
    size.setAttribute('aria-pressed',String(!!s.large));
    title(size,s.large?'收回长文编辑 · Esc':'展开长文编辑');
    measure();
  }
  function resume(){
    close();
    restoreDraft();
  }
  function toggleSize(){
    save();here().large=!here().large;
    resume();
  }
  size.onclick=toggleSize;
  const item=(value,body,checked)=>'<button type="button" role="menuitem'+
    (checked===undefined?'"':'radio" aria-checked="'+checked+'"')+' data-choice="'+esc(value)+'">'+body+
    (checked?icon('check'):'')+'</button>';
  function routes(s){
    const name=s.direct||s.agent===0?target(s):null;
    return item('Director',brand+'Director<small>协调任务</small>',name==='Director')+
      '<div class="menuLabel">直接对话</div>'+Object.keys(clients).map(c=>
        item(c,glyph(c)+esc(c)+'<small>'+esc(name===c?s.model:s.routes?.[c]?.model||clients[c][0])+'</small>',c===name)).join('')+
      item('options',icon('tune')+'角色与模型…'+(name?'':'<small>'+esc(agents[s.agent])+'</small>'+icon('check')));
  }
  function references(s){
    const tasks=related(s.id).filter(t=>!t.archived);
    return (tasks.length?'<div class="menuLabel">引用关联任务</div>'+tasks.map(t=>
      item(t.id,icon('link')+short(t.title)+'<small>'+esc(t.id)+'</small>')).join(''):'')+
      item('new',icon('plus')+'从会话新建任务');
  }
  function open(el){
    if(anchor===el){close();return;}
    close();save();
    anchor=el;
    el.setAttribute('aria-expanded','true');
    const choosing=el===route;
    menu.classList.toggle('pickAgent',choosing);
    menu.setAttribute('aria-label',choosing?'切换 Agent':'添加上下文');
    menu.innerHTML=choosing?routes(here()):references(here());
    menu.hidden=false;
    (menu.querySelector('[aria-checked=true]')||menu.querySelector('button')).focus({preventScroll:true});
    const selected=menu.querySelector('[aria-checked=true]');
    menu.scrollTop=selected?Math.max(0,selected.offsetTop+selected.offsetHeight-menu.clientHeight):0;
  }
  menu.onclick=e=>{
    const choice=e.target.closest('[data-choice]')?.dataset.choice;
    if(!choice)return;
    const s=here(),choosing=anchor===route;
    close();
    if(choice==='options'){openPage({kind:'route'});return;}
    if(choice==='new'){run('fromChat');return;}
    if(choosing){
      if(choice!==target(s)||(!s.direct&&s.agent!==0)){
        s.routes??={};
        if(s.direct||!s.agent)s.routes[target(s)]={client:s.client,model:s.model};
        const direct=choice!=='Director',client=direct?choice:'Codex';
        Object.assign(s,{direct,agent:direct?null:0,client,model:clients[client][0]},s.routes[choice]);
        sidebar();
      }
    }else{
      const t=task(choice);
      if(t){
        const version=t.id==='WK-42'?'C 版':'第 '+t.rev+' 版';
        s.quote=t.id+' · '+version+' · '+t.title;
      }
    }
    resume();
  };
  document.addEventListener('pointerdown',e=>{
    if(anchor&&!menu.contains(e.target)&&!anchor.contains(e.target))close();
  },true);
  // Native focusout can run microtasks before the next button receives focus.
  editor.addEventListener('focusout',()=>setTimeout(()=>{
    if(!editor.contains(document.activeElement)){close();editing=false;measure();}
    else if(anchor&&!menu.contains(document.activeElement)&&document.activeElement!==anchor)close();
  }));
  editor.addEventListener('keydown',e=>{
    if(e.isComposing||composition||e.keyCode===229)return;
    if(e.key==='Escape'){
      if(anchor)resume();
      else if(here().large)toggleSize();
      else if(!draft.value&&!here().quote)document.activeElement.blur();
      else return;
    }else if(e.key==='ArrowDown'&&(e.target===route||e.target===plus))open(e.target);
    else if(anchor&&['ArrowDown','ArrowUp','Home','End'].includes(e.key)){
      const entries=[...menu.querySelectorAll('button')],i=entries.indexOf(document.activeElement);
      const next=e.key==='Home'?0:e.key==='End'?entries.length-1:i+(e.key==='ArrowDown'?1:-1);
      entries[(next+entries.length)%entries.length].focus();
    }else return;
    e.preventDefault();e.stopPropagation();
  });
  editor.addEventListener('click',e=>{if(e.target===editor)draft.focus({preventScroll:true});});
  draft.addEventListener('focus',()=>{editing=true;measure();});
  draft.addEventListener('input',measure);
  let lastWidth;
  new ResizeObserver(([entry])=>{
    if(lastWidth===entry.contentRect.width)return;
    lastWidth=entry.contentRect.width;
    measure();
  }).observe(host);
  window.addEventListener('resize',measure);
  style.onload=measure;
  document.head.append(style);
  const author=m=>m.direct?glyph(m.client)+esc(m.client):null;
  function reply(s){
    const reference=s.quote;
    delete s.quote;
    s.large=false;
    return {reference,direct:s.direct,answer:reference?'这条消息已引用「'+reference+'」。任务状态保持不变。':
      '已在本页模拟收到消息。没有调用外部服务。'};
  }
  window.listTrial.composer={restore,author,reply};
  if(view.sid)restore(here());
})();
