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
  const samples=window.listTrial.composerSamples;
  const profiles=samples?.profiles||{};
  const {chatExamples,composerDemo,scenarioPicker}=window.listTrial;
  const demo=samples&&chatExamples&&composerDemo&&scenarioPicker?composerDemo(chatExamples):null;
  let limited=!demo;
  const available=s=>!limited&&demo.canSend(s)&&!!profiles[s.client]?.models[s.model];
  const config=s=>profiles[s.client]?.models[s.model];
  function settings(s){
    s.harnesses??={};
    return s.harnesses[s.client]??={model:s.model,efforts:{}};
  }
  function effort(s){
    const item=config(s);
    if(!item?.options.length)return null;
    const previous=settings(s).efforts[s.model];
    return item.options.includes(previous)?previous:item.initial||'默认';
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
  footer.innerHTML='<button type="button" id="chooseScene" aria-haspopup="dialog"></button>'+
    '<span role="status"></span><button type="button" id="compareIPC"></button>';
  editor.insertAdjacentHTML('beforebegin','<div id="trialNote" role="status" hidden><span></span><button type="button"></button></div>');
  const compare=$('compareIPC'),choose=$('chooseScene'),notice=$('trialNote'),action=notice.querySelector('button');
  const pick=demo&&scenarioPicker({
    title:'输入框情景演练',description:'切换当前会话的模拟条件，保留草稿。所有操作仅在本页演示。',
    examples:chatExamples,choose:id=>{demo.reset(here(),id);resume();},back:resume
  });
  choose.onclick=()=>{
    if(limited||composition)return;
    close();save();
    const trial=demo.state(here());
    const trace=trial.attempt?'上次演练 · '+trial.attempt.client+' / '+trial.attempt.model+
      ' · 发送 '+trial.sent.length+' 次 · 核对 '+trial.reads.length+' 次。选择情景将重置本次演练。':'';
    pick(trial.item.id,trace);
  };
  function presentTrial(s,ready){
    choose.hidden=limited;
    compare.hidden=!demo;
    const status=footer.querySelector('span');
    notice.hidden=true;
    status.classList.toggle('sceneHint',!limited);
    if(limited){
      status.textContent=demo?'Work v1 · 仅本页编辑':'样例未加载 · 仅本页编辑';
      return;
    }
    const {item,result,reads}=demo.state(s);
    choose.innerHTML='模拟情景 · '+esc(item.name)+icon('down');
    status.textContent=ready?'消息不外发':'仅本页编辑';
    if(item.fixture==='reply'&&ready)return;
    notice.hidden=false;
    notice.dataset.result=result;
    let label=item.name,detail=item.hint,button='恢复正常';
    if(result==='ready'&&ready){
      label='试发一条消息';detail=item.hint;button='退出演练';
    }else if(result==='ready'||result==='reply'){
      label='未取得模型能力';detail='已保留草稿，暂不能发送。';
    }else if(result==='not-sent'){
      label='确定未发出';detail='可继续编辑。再次发送需要重新授权。';button='重置演练';
    }else if(result==='unknown'){
      label='结果未知';
      detail=demo.canRead(s)?(reads.length?'仍未查到回执。未重发。':'连接中断，只查原消息，不重发。'):
        (item.fixture==='expired'?'读取许可已过期':'读取许可已撤销')+'，未查询或重发。';
      button=demo.canRead(s)?(reads.length?'再次核对':'核对回执'):'重置演练';
    }else if(result==='accepted'){
      label='已受理';detail='对方已接手，尚无完成结果。';button='重置演练';
    }
    notice.firstElementChild.innerHTML='<strong>'+esc(label)+'</strong>'+esc(detail);
    action.textContent=button;
  }
  action.onclick=()=>{
    if(limited||composition)return;
    save();
    const s=here();
    if(demo.canRead(s))demo.lookup(s);
    else demo.reset(s);
    resume();
  };
  function submit(s,text){
    if(!available(s))return false;
    if(demo.submit(s,text))return true;
    save();resume();
    return false;
  }
  compare.onclick=()=>{
    close();save();limited=!limited;resume();
  };
  let anchor=null, editing=false, lastId;
  function close(){
    if(!anchor)return;
    anchor.setAttribute('aria-expanded','false');
    menu.hidden=true;anchor=null;
  }
  function measure(){
    if(!view.sid||!draft.clientWidth)return;
    const s=here(),old=draft.scrollTop;
    const writing=editing||!!s.large||!!draft.value||(available(s)&&(!!s.quote||!!settings(s).tool));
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
    const name=s.client,prefs=settings(s),level=effort(s),ready=available(s);
    editor.classList.toggle('offline',!ready);
    for(const el of [plus,route,model])el.hidden=!ready;
    presentTrial(s,ready);
    compare.textContent=limited?'返回模拟':'对照 Work v1';
    title(compare,limited?'恢复交互样例':'按 #13 接口范围预览，普通会话未接入');
    title(sendButton,ready?'本地模拟发送 · Enter':limited?'普通会话尚无发送接口':'当前模拟情景暂不能发送');
    draft.placeholder=ready?'想做点什么？':'可在本页起草，暂不能发送';
    const variant=config(s)?.label==='变体';
    route.innerHTML=glyph(name)+'<span class="recipient">'+esc(name)+'</span>'+icon('down');
    title(route,'切换 Harness · '+name);
    title(plus,'添加引用或工具 · '+name);
    model.innerHTML=esc(s.model)+icon('down');
    title(model,'选择模型 · '+s.model);
    power.hidden=!ready||!level;
    power.innerHTML=level?(variant?icon('tune'):meter(level))+'<span>'+esc(level)+'</span>'+icon('down'):'';
    title(power,level?config(s).label+' · '+level:'无配置项');
    voice.hidden=!ready||!samples.dictation;
    const chip=(id,type,value)=>'<span title="'+esc(value)+'">'+icon(type)+short(value)+
      button(id,'移除'+(id==='unquote'?'引用':'工具'),icon('close'))+'</span>';
    context.hidden=!ready||(!s.quote&&!prefs.tool);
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
    if(el===model)return heading(s.client+' · 模型')+Object.entries(profile.models).map(([name,option])=>
      item(name,esc(name)+(option.options.length?'<small>'+option.label+'</small>':''),s.model===name)).join('');
    if(el===power){
      const {label,options,initial}=config(s),variant=label==='变体';
      const entries=initial?options:['默认',...options];
      return heading(variant?'模型变体':'Effort · 推理强度')+entries.map(level=>
        item(level,(variant?icon('tune'):meter(level))+esc(level),level===effort(s))).join('');
    }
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
    if(!available(here()))return;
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
      if(choice==='默认')delete prefs.efforts[s.model];
      else prefs.efforts[s.model]=choice;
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
    const level=effort(s);
    const selection=level&&level!=='默认'?config(s).label+' · '+level:null;
    return {reference,direct:true,effort:selection,answer:tool?'本条消息已选择「'+tool+'」，未执行真实工具。':
      '已在本页模拟收到消息。没有调用外部服务。'};
  }
  window.listTrial.composer={restore,author,reply,available,submit,get limited(){return limited;}};
  if(view.sid){save();restoreDraft(false);}
  if(location.hash==='#scenarios'&&demo&&view.sid)choose.click();
})();
