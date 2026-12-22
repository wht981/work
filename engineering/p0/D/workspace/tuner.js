'use strict';
// Temporary, local trial controls. Values are inherited by both sibling row components.
(() => {
  const groups=[
    ['sessions','会话',[['project','项目名'],['selected','选中会话'],['chat','普通会话']]],
    ['tasks','任务',[['current','选中任务'],['task','普通任务']]],
    ['shared','通用',[['nav','列表操作'],['muted','分区标题'],['faint','时间与数量']]],
    ['preview','浮窗',[['strong','浮窗标题'],['text','浮窗摘要'],['status','项目与状态'],['link','浮窗操作'],['ref','GitHub 编号']]],
    ['spacing','间距',[]]
  ];
  const colors=groups.flatMap(([, ,roles])=>roles);
  const spacing=[
    ['pad','左侧留白',12,26,1],['gap','图文间距',4,14,1],['section','分区留白',0,12,1],
    ['project-height','项目行高',28,42,1],['chat-height','会话行高',28,42,1],['project-gap','展开组尾间距',0,16,1],
    ['task-height','任务行高',28,42,1],['nav-height','操作行高',28,42,1]
  ];
  const sizes=[...colors.flatMap(([id,title])=>[
    [id+'-size',title+'字号',10,18,0.5],[id+'-weight',title+'字重',300,800,10]
  ]),...spacing];
  const body=document.body,key='work.d23.list-trial.appearance';
  const property=id=>'--list-'+id;
  const number=(id,value)=>typeof value==='number'&&!id.endsWith('-weight')?value+'px':value;
  const isColor=v=>typeof v==='string'&&/^#[0-9a-f]{6}$/i.test(v);
  const defaults={}, fields=[...colors,...sizes];
  const css=getComputedStyle(body);
  for(const [id] of colors)defaults[id]=css.getPropertyValue(property(id)).trim().toUpperCase();
  for(const [id] of sizes)defaults[id]=parseFloat(css.getPropertyValue(property(id)));
  let values={...defaults}, undo=null, comparing=false, exporting=false;
  try{
    const saved=JSON.parse(sessionStorage.getItem(key)||'{}');
    for(const [id] of colors)if(isColor(saved[id]))values[id]=saved[id].toUpperCase();
    for(const [id,,lo,hi,step] of sizes){
      const v=saved[id];
      if(Number.isFinite(v)&&v>=lo&&v<=hi&&Number.isInteger((v-lo)/step))values[id]=v;
    }
  }catch{ /* File previews may isolate storage. Edits still work in memory. */ }

  const toggle=document.createElement('button');
  toggle.id='tuneStyle';toggle.textContent='调样式';
  toggle.setAttribute('aria-expanded','false');toggle.setAttribute('aria-controls','stylePanel');
  $('layout').before(toggle);
  const panel=document.createElement('aside');
  panel.id='stylePanel';panel.hidden=true;panel.setAttribute('aria-label','列表样式试调');
  body.append(panel);
  const swatch=([id,title])=>`<div class="colorLine" data-field="${id}">
    <input type="color" aria-label="${title}取色" title="选择${title}颜色">
    <label for="hex-${id}">${title}</label>
    <input type="range" min="0" max="255" step="1" aria-label="${title}明暗" title="左右拖动调整明暗">
    <input type="text" id="hex-${id}" maxlength="7" spellcheck="false" autocomplete="off" aria-label="${title}色号">
    </div>`;
  const metric=([id,title,lo,hi,step])=>`<div class="sizeLine" data-field="${id}">
    <label for="size-${id}">${id.endsWith('-weight')?'字重':id.endsWith('-size')?'字号':title}</label>
    <input type="range" aria-label="${title}" min="${lo}" max="${hi}" step="${step}" id="size-${id}">
    <output for="size-${id}"></output></div>`;
  const examples={project:'Work、Atlas 等文件夹',selected:'跟随当前打开的会话',chat:'项目和最近里的其他会话',
    current:'跟随当前选中的任务',task:'其余任务，包括其他分区',
    nav:'新建、搜索和看板',muted:'项目、最近、归档和任务分区',faint:'会话和浮窗时间、分区数量、快捷键',
    status:'所属项目、状态和来源标签',ref:'原色号缺一位，暂用 #41658D'};
  const role=([id,title])=>`<section class="roleBlock">
    ${swatch([id,title])}
    ${sizes.filter(([field])=>field===id+'-size'||field===id+'-weight').map(metric).join('')}
    ${examples[id]?'<small class="roleHint">'+examples[id]+'</small>':''}
  </section>`;
  const sample=`<div class="styleSample" aria-label="浮窗配色预览">
    <div><strong>打磨任务列表</strong><time>10:32</time></div>
    <p>行距和图标已调整，等你验收。</p>
    <div><span>待验收</span><span>#136</span><span>查看任务 ${icon('arrow')}</span></div>
  </div>`;
  const gaps=`<h3>共用对齐与分区<small>像素</small></h3>${spacing.slice(0,3).map(metric).join('')}
    <small class="roleHint">项目和会话标题共用左对齐线。分区上下各留一份。</small>
    <h3>项目与会话</h3>${spacing.slice(3,6).map(metric).join('')}
    <h3>任务与操作</h3>${spacing.slice(6).map(metric).join('')}
    <small class="roleHint">行高为最小值，文字较大时会自动撑开。</small>`;
  panel.innerHTML=`<div class="tuneHead"><strong>调样式</strong><button id="compareStyles" aria-pressed="false">对比默认</button>
    <button id="hideStyles" aria-label="收起调样式">${icon('close')}</button></div>
    <div id="styleGroups" role="group" aria-label="调整区域">${groups.map(([id,title])=>
      `<button data-group="${id}" aria-controls="tune-${id}" aria-pressed="false">${title}</button>`).join('')}</div>
    <div class="tuneScroll">
      <div id="styleInputs">${groups.map(([id,title,roles])=>`<div id="tune-${id}" hidden>
        ${id==='preview'?sample:''}${id==='spacing'?gaps:roles.map(role).join('')}</div>`).join('')}</div>
      <div id="styleOutput" hidden><h3>当前参数</h3>
        <textarea id="styleText" readonly aria-label="当前样式参数" spellcheck="false"></textarea>
        <a id="downloadStyle" download="work-list-style.json">下载 JSON ${icon('arrow')}</a></div>
    </div>
    <div class="tuneFoot"><button id="resetStyles">全部重置</button><small id="styleNote" role="status">仅当前标签页</small>
    <button id="exportStyles">导出参数</button></div>`;
  const tabs=[...panel.querySelectorAll('[data-group]')];
  const scroll=panel.querySelector('.tuneScroll');
  const offsets=new Map();
  let group;
  function choose(id){
    if(group===id)return;
    if(group)offsets.set(group,scroll.scrollTop);
    group=id;
    for(const tab of tabs){
      const selected=tab.dataset.group===id;
      tab.setAttribute('aria-pressed',String(selected));
      $(tab.getAttribute('aria-controls')).hidden=!selected;
    }
    scroll.scrollTop=offsets.get(id)||0;
  }
  const listGroup=()=>queuePanel.active===1?'tasks':'sessions';
  for(const tab of tabs)tab.onclick=()=>{
    const id=tab.dataset.group;
    choose(id);
    if(['sessions','tasks'].includes(id))queuePanel.select(id==='sessions'?0:1);
  };
  // When comparing session and task text, follow the actual list even for keyboard switches.
  new MutationObserver(()=>{
    if(!panel.hidden&&!exporting&&['sessions','tasks'].includes(group))choose(listGroup());
  }).observe($('sessionTab'),{attributes:true,attributeFilter:['aria-selected']});
  const row=id=>panel.querySelector('[data-field="'+id+'"]');
  const rgb=hex=>hex.slice(1).match(/../g).map(n=>parseInt(n,16));
  const level=hex=>Math.round(rgb(hex).reduce((a,b)=>a+b,0)/3);
  // Keep the original hue as a slider returns from black or white.
  const bases={};
  function tint(hex,target){
    const origin=level(hex);
    if(target===origin)return hex;
    const end=target>origin?255:0;
    const amount=(target-origin)/(end-origin);
    return '#'+rgb(hex).map(c=>Math.round(c+(end-c)*amount).toString(16).padStart(2,'0')).join('').toUpperCase();
  }
  function paint(data){
    for(const [id] of fields)body.style.setProperty(property(id),number(id,data[id]));
  }
  function syncColor(id,source){
    const line=row(id),hex=values[id];
    const picker=line.querySelector('[type=color]'),slider=line.querySelector('[type=range]'),text=$('hex-'+id);
    picker.value=hex;
    if(source!==slider){bases[id]=hex;slider.value=level(hex);}
    slider.setAttribute('aria-valuetext',hex);
    if(source!==text)text.value=hex;
    text.removeAttribute('aria-invalid');
  }
  function syncSize(id){
    const line=row(id);
    line.querySelector('input').value=values[id];
    line.querySelector('output').textContent=number(id,values[id]);
  }
  function sync(){
    for(const [id] of colors)syncColor(id);
    for(const [id] of sizes)syncSize(id);
    paint(values);
  }
  function persist(){
    try{sessionStorage.setItem(key,JSON.stringify(values));}
    catch{$('styleNote').textContent='刷新前请导出';}
  }
  $('styleInputs').addEventListener('input',e=>{
    const input=e.target,id=input.closest('[data-field]').dataset.field;
    if(input.type==='text'||input.type==='color'){
      const hex='#'+input.value.trim().replace(/^#/,'').toUpperCase();
      if(!isColor(hex)){input.setAttribute('aria-invalid','true');return;}
      values[id]=hex;syncColor(id,input);
    }else if(id in bases){
      values[id]=tint(bases[id],Number(input.value));syncColor(id,input);
    }else{
      values[id]=Number(input.value);syncSize(id);
    }
    undo=null;$('resetStyles').textContent='全部重置';
    body.style.setProperty(property(id),number(id,values[id]));persist();
  });
  for(const [id] of colors){
    const input=$('hex-'+id);
    input.addEventListener('focus',()=>input.select());
    input.addEventListener('blur',()=>syncColor(id));
    input.addEventListener('keydown',e=>{if(e.key==='Enter'&&!e.isComposing)input.blur();});
  }
  function compare(on){
    comparing=on;
    paint(on?defaults:values);
    $('compareStyles').setAttribute('aria-pressed',String(on));
    $('compareStyles').textContent=on?'返回试调':'对比默认';
    $('styleInputs').inert=on;
    $('resetStyles').disabled=on;$('exportStyles').disabled=on;
  }
  function showOutput(on){
    if(exporting===on)return;
    if(on)offsets.set(group,scroll.scrollTop);
    exporting=on;
    $('styleGroups').hidden=on;
    $('styleInputs').hidden=on;$('styleOutput').hidden=!on;
    $('compareStyles').hidden=on;$('resetStyles').hidden=on;
    $('exportStyles').textContent=on?'继续调整':'导出参数';
    if(!on){
      scroll.scrollTop=offsets.get(group)||0;
      if(['tasks','sessions'].includes(group))choose(listGroup());
      $('exportStyles').focus({preventScroll:true});
      return;
    }
    const data={};
    for(const [id,label] of colors){
      data[label+'颜色']=values[id];
      data[label+'字号']=number(id+'-size',values[id+'-size']);
      data[label+'字重']=values[id+'-weight'];
    }
    for(const [id,label] of spacing)data[label]=number(id,values[id]);
    $('styleText').value=Object.entries(data).map(([label,v])=>label+'  '+v).join('\n');
    $('downloadStyle').href='data:application/json;charset=utf-8,'+encodeURIComponent(JSON.stringify(data,null,2)+'\n');
    scroll.scrollTop=0;
    $('styleText').focus();$('styleText').select();
  }
  function open(on){
    if(!on){compare(false);showOutput(false);}
    if(on&&(!group||['tasks','sessions'].includes(group)))choose(listGroup());
    panel.hidden=!on;body.classList.toggle('tuning',on);
    toggle.setAttribute('aria-expanded',String(on));
    if(!on&&toggle.offsetHeight)toggle.focus({preventScroll:true});
  }
  toggle.onclick=()=>open(panel.hidden);
  $('hideStyles').onclick=()=>open(false);
  $('compareStyles').onclick=()=>compare(!comparing);
  $('exportStyles').onclick=()=>showOutput(!exporting);
  $('resetStyles').onclick=()=>{
    if(undo){values=undo;undo=null;}
    else{undo={...values};values={...defaults};}
    $('resetStyles').textContent=undo?'撤销重置':'全部重置';
    sync();persist();
  };
  panel.addEventListener('keydown',e=>{
    if(e.isComposing||e.keyCode===229)return;
    e.stopPropagation();
    if(e.key==='Escape'){
      e.preventDefault();
      if(exporting)showOutput(false);
      else if(comparing)compare(false);
      else open(false);
    }
  });
  sync();
  if(location.hash==='#tune'){
    queuePanel.select(0);
    if(mobile.matches)menu(true);
    open(true);
  }
})();
