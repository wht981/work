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
  // Synthetic profiles illustrate conditional controls, not installed clients.
  const profiles={
    Codex:{voice:true,levels:{'GPT-5':['Low','Medium','High'],'GPT-5 mini':['Low','Medium']},
      extras:[['spark','Skill','审查代码'],['paper','Skill','解释改动']]},
    OpenCode:{voice:false,levels:{'DeepSeek V3':['Low','High']},
      extras:[['link','插件','查找文档'],['search','插件','搜索代码'],['spark','Skill','解释代码']]},
    'Claude Code':{voice:true,levels:{Opus:['Medium','High']},
      extras:[['spark','Skill','梳理思路'],['paper','命令','总结对话']]}
  };
  function settings(s){
    s.harnesses??={};
    return s.harnesses[s.client]??={model:s.model,efforts:{}};
  }
  function effort(s){
    const levels=profiles[s.client].levels[s.model];
    return levels&&(settings(s).efforts[s.model]||levels[Math.floor(levels.length/2)]);
  }
  const micIcon='<svg class="ic" viewBox="0 0 24 24" aria-hidden="true"><rect x="9" y="2" width="6" height="13" rx="3"/><path d="M5 10v2a7 7 0 0 0 14 0v-2M12 19v3"/></svg>';
  const meter=level=>'<span class="meter" aria-hidden="true" data-level="'+level+'"><i></i><i></i><i></i></span>';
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
  route.insertAdjacentHTML('afterend',button('pickModel','选择模型','')+button('pickEffort','推理强度','')+
    button('speak','模拟听写 · 不使用麦克风',micIcon));
  const model=$('pickModel'),power=$('pickEffort'),voice=$('speak');
  title(plus,'添加引用或工具');
  title(sendButton,'本地模拟发送 · Enter');
  editor.insertAdjacentHTML('beforeend','<div id="composeMenu" role="menu" hidden></div>');
  const menu=$('composeMenu');
  for(const el of [plus,route,model,power,voice]){
    delete el.dataset.do;
    el.setAttribute('aria-haspopup','menu');
    el.setAttribute('aria-expanded','false');
    el.setAttribute('aria-controls',menu.id);
    el.onclick=()=>open(el);
  }
  const footer=host.querySelector('footer');
  footer.textContent='本地模拟 · 不调用客户端或麦克风';
  let anchor=null, editing=false, lastId;
  function close(){
    if(!anchor)return;
    anchor.setAttribute('aria-expanded','false');
    menu.hidden=true;anchor=null;
  }
  function measure(){
    if(!view.sid||!draft.clientWidth)return;
    const s=here(),old=draft.scrollTop;
    const writing=editing||!!s.large||!!draft.value||!!s.quote||!!settings(s).tool;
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
    if(s.id!==lastId){close();editing=document.activeElement===draft;lastId=s.id;}
    const name=s.client,prefs=settings(s),profile=profiles[name],level=effort(s);
    route.innerHTML=glyph(name)+'<span class="recipient">'+esc(name)+'</span>'+icon('down');
    title(route,'切换 Harness · '+name);
    title(plus,'添加引用或工具 · '+name);
    model.innerHTML=esc(s.model)+icon('down');
    title(model,'选择模型 · '+s.model);
    power.hidden=!level;
    power.innerHTML=level?meter(level)+'<span>'+level+'</span>'+icon('down'):'';
    title(power,level?'Effort · '+level:'此模型未提供 Effort');
    voice.hidden=!profile.voice;
    const chip=(id,type,value)=>'<span title="'+esc(value)+'">'+icon(type)+short(value)+
      button(id,'移除'+(id==='unquote'?'引用':'工具'),icon('close'))+'</span>';
    context.hidden=!s.quote&&!prefs.tool;
    context.innerHTML=(s.quote?chip('unquote','link',s.quote):'')+(prefs.tool?chip('removeTool','spark',prefs.tool):'');
    if(s.quote)$('unquote').onclick=()=>{delete s.quote;resume();};
    if(prefs.tool)$('removeTool').onclick=()=>{delete prefs.tool;resume();};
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
  const heading=text=>'<div class="menuLabel">'+esc(text)+'</div>';
  const wave='<span class="voiceWave" aria-hidden="true">'+'<i></i>'.repeat(6)+'</span>';
  const sample='请把这两种方案的差异整理成三点。';
  function optionsFor(el,s){
    const profile=profiles[s.client];
    if(el===route)return heading('Harness · 模拟')+Object.keys(profiles).map(name=>
      item(name,glyph(name)+esc(name)+'<small>'+esc(name===s.client?s.model:s.harnesses[name]?.model||clients[name][0])+'</small>',s.client===name)).join('');
    if(el===model)return heading(s.client+' · 模型')+clients[s.client].map(name=>
      item(name,esc(name)+(profile.levels[name]?'<small>Effort</small>':''),s.model===name)).join('');
    if(el===power)return heading('Effort · 推理强度')+profile.levels[s.model].map(level=>
      item(level,meter(level)+level+'<small>'+({Low:'低',Medium:'中',High:'高'})[level]+'</small>',level===effort(s))).join('');
    if(el===voice)return heading('模拟听写 · 麦克风未开启')+
      '<div class="dictation">'+wave+'<span>'+sample+'</span></div>'+
      item('insert',icon('check')+'插入到光标处')+item('cancel',icon('close')+'取消');
    return (s.messages.length?item('quote',icon('bubble')+'引用上一条回复'):'')+
      heading(s.client+' · 可用工具')+profile.extras.map(([symbol,type,label],i)=>
        item(String(i),icon(symbol)+esc(label)+'<small>'+type+'</small>',settings(s).tool===label)).join('');
  }
  function positionMenu(){
    if(!anchor)return;
    const left=anchor.getBoundingClientRect().left-editor.getBoundingClientRect().left;
    menu.style.left=Math.max(0,Math.min(left-6,editor.clientWidth-menu.offsetWidth))+'px';
  }
  function open(el){
    if(anchor===el){close();return;}
    close();save();
    anchor=el;
    el.setAttribute('aria-expanded','true');
    menu.setAttribute('aria-label',el.title);
    menu.innerHTML=optionsFor(el,here());
    menu.hidden=false;
    positionMenu();
    const selected=menu.querySelector('[aria-checked=true]');
    (selected||menu.querySelector('button')).focus({preventScroll:true});
    menu.scrollTop=selected?Math.max(0,selected.offsetTop+selected.offsetHeight-menu.clientHeight):0;
  }
  const reduce=matchMedia('(prefers-reduced-motion: reduce)');
  function animateControls(before){
    if(reduce.matches)return;
    for(const [el,x] of before){
      if(!el.offsetWidth)continue;
      const dx=x===null?0:x-el.offsetLeft;
      if(dx||x===null||el===route)el.animate([
        {transform:'translate('+dx+'px,'+(x===null?4:0)+'px)',opacity:x===null?0:.7},
        {transform:'none',opacity:1}
      ],{duration:190,easing:'cubic-bezier(.2,.72,.2,1)'});
    }
  }
  menu.onclick=e=>{
    const choice=e.target.closest('[data-choice]')?.dataset.choice;
    if(!choice||!anchor)return;
    const s=here(),source=anchor,prefs=settings(s);
    const before=[route,model,power,voice].map(el=>[el,el.offsetWidth?el.offsetLeft:null]);
    close();
    if(source===route&&choice!==s.client){
      s.client=choice;
      s.model=s.harnesses[choice]?.model||clients[choice][0];
      sidebar();
    }else if(source===model){
      s.model=prefs.model=choice;
    }else if(source===power){
      prefs.efforts[s.model]=choice;
    }else if(source===voice&&choice==='insert'){
      resume();
      draft.setRangeText(sample,draft.selectionStart,draft.selectionEnd,'end');
      draft.dispatchEvent(new Event('input',{bubbles:true}));
      return;
    }else if(source===plus){
      if(choice==='quote'){
        const m=s.messages.at(-1);
        const reply=[...$('stream').querySelectorAll('.author')].at(-1)?.nextElementSibling;
        const text=reply?.querySelector('p')?.textContent||m.answer;
        s.quote=(m.direct?m.client:agents[m.agent])+' · '+text;
      }else{
        const tool=profiles[s.client].extras[Number(choice)][2];
        prefs.tool=prefs.tool===tool?null:tool;
      }
    }
    resume();
    if(source===route||source===model)animateControls(before);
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
    }else if(e.key==='ArrowDown'&&e.target.matches('[aria-haspopup=menu]'))open(e.target);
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
    measure();positionMenu();
  }).observe(host);
  window.addEventListener('resize',measure);
  style.onload=measure;
  document.head.append(style);
  const author=m=>m.direct?glyph(m.client)+esc(m.client):null;
  function reply(s){
    const tool=settings(s).tool;
    const reference=[s.quote,tool].filter(Boolean).join(' · ');
    delete s.quote;
    for(const prefs of Object.values(s.harnesses))delete prefs.tool;
    s.large=false;
    return {reference,direct:true,effort:effort(s),answer:tool?'本条消息已选择「'+tool+'」，未执行真实工具。':
      '已在本页模拟收到消息。没有调用外部服务。'};
  }
  window.listTrial.composer={restore,author,reply};
  if(view.sid)restore(here());
})();
