'use strict';
// Temporary, local trial controls. Values are inherited by both sibling row components.
(() => {
  const colors=[
    ['text','普通行与摘要'],['strong','标题与选中行'],['muted','分区与状态'],
    ['faint','时间与数量'],['link','浮窗操作'],['ref','GitHub 编号']
  ];
  const sizes=[
    ['font','正文大小',12,16,0.5],['meta','辅助文字',10,14,0.5],
    ['height','单行高度',28,42,1],['section','分区间距',0,12,1],
    ['pad','左侧留白',12,26,1],['gap','图文间距',4,14,1]
  ];
  const body=document.body, key='work.d22.list-trial.appearance';
  const property=id=>'--list-'+id;
  const number=(id,value)=>value+ (sizes.some(([name])=>name===id)?'px':'');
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
    <label for="size-${id}">${title}</label>
    <input type="range" min="${lo}" max="${hi}" step="${step}" id="size-${id}">
    <output for="size-${id}"></output></div>`;
  panel.innerHTML=`<div class="tuneHead"><strong>调样式</strong><button id="compareStyles" aria-pressed="false">对比默认</button>
    <button id="hideStyles" aria-label="收起调样式">${icon('close')}</button></div>
    <div class="tuneScroll">
      <div class="styleSample" aria-label="浮窗配色预览">
        <div><strong>打磨任务列表</strong><time>10:32</time></div>
        <p>行距和图标已调整，等你验收。</p>
        <div><span>待验收</span><span>#136</span><span>查看任务 ${icon('arrow')}</span></div>
      </div>
      <div id="styleInputs"><h3>文字颜色<small>拖动调明暗，也可输入色号</small></h3>
      ${colors.map(swatch).join('')}
      <h3>字号与间距<small>像素</small></h3>${sizes.map(metric).join('')}</div>
      <div id="styleOutput" hidden><h3>当前参数</h3>
        <textarea id="styleText" readonly aria-label="当前样式参数" spellcheck="false"></textarea>
        <a id="downloadStyle" download="work-list-style.json">下载 JSON ${icon('arrow')}</a></div>
    </div>
    <div class="tuneFoot"><button id="resetStyles">恢复默认</button><small id="styleNote" role="status">仅当前标签页</small>
    <button id="exportStyles">导出参数</button></div>`;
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
    line.querySelector('output').textContent=values[id];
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
    undo=null;$('resetStyles').textContent='恢复默认';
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
    exporting=on;
    $('styleInputs').hidden=on;$('styleOutput').hidden=!on;
    $('compareStyles').hidden=on;$('resetStyles').hidden=on;
    $('exportStyles').textContent=on?'继续调整':'导出参数';
    if(!on)return;
    const data=Object.fromEntries(fields.map(([id,label])=>[label,number(id,values[id])]));
    $('styleText').value=Object.entries(data).map(([label,v])=>label+'  '+v).join('\n');
    $('downloadStyle').href='data:application/json;charset=utf-8,'+encodeURIComponent(JSON.stringify(data,null,2)+'\n');
    $('styleText').focus();$('styleText').select();
  }
  function open(on){
    if(!on){compare(false);showOutput(false);}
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
    $('resetStyles').textContent=undo?'撤销重置':'恢复默认';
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
