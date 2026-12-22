'use strict';
(()=>{
  const {basics,layout,parts,roles,attributes,ranges,heights,field,heightKey,format,fresh,resolve,restore,report,validColor}=window.listStyleRules;
  const key='work.d24.list-trial.appearance';
  let state=fresh(),undo=null,comparing=false,exporting=false,view='home',target,origin;
  const load=k=>{try{return JSON.parse(sessionStorage.getItem(k));}catch{return null;}};
  state=restore(load(key));
  const regular=resolve(fresh()).values;
  // Offer previous edits explicitly. Importing all 47 resolved values would freeze inheritance.
  const previous=load('work.d23.list-trial.appearance');
  const previousDefaults={...regular,'selected-weight':530,'current-weight':530,
    'strong-weight':550,'nav-weight':450,'muted-weight':480};
  const oldEdits=restore({local:previous,shared:Object.fromEntries(Object.keys(layout).map(k=>[k,previous?.[k]]))});
  for(const group of [oldEdits.local,oldEdits.shared])for(const k of Object.keys(group)){
    if(group[k]===previousDefaults[k])delete group[k];
  }
  const hasPrevious=Object.keys(oldEdits.shared).length+Object.keys(oldEdits.local).length>0;
  const sections={
    text:['文字层级','list',['main','heading','active','sectionName','secondary']],
    spacing:['布局与间距','rail',[]],
    actions:['状态与操作','link',['controls','status','action','reference']],
    custom:['单独调整组件','tune',Object.keys(parts)]
  };
  const sample=`<div class="styleSample" aria-label="浮窗配色预览">
    <div><strong>打磨任务列表</strong><time>10:32</time></div>
    <p>行距和图标已调整，等你验收。</p>
    <div><span>待验收</span><span>#136</span><span>查看任务 ${icon('arrow')}</span></div>
  </div>`;
  const toggle=document.createElement('button');
  toggle.id='tuneStyle';toggle.textContent='调样式';
  toggle.setAttribute('aria-expanded','false');toggle.setAttribute('aria-controls','stylePanel');
  $('layout').before(toggle);
  const panel=document.createElement('aside');
  panel.id='stylePanel';panel.hidden=true;panel.setAttribute('aria-label','列表样式试调');
  document.body.append(panel);
  panel.innerHTML=`<div class="tuneHead">
    <button id="tuneBack" aria-label="返回共用样式" hidden>${icon('left')}</button>
    <strong id="tuneHeading">调样式</strong><button id="compareStyles" aria-pressed="false">对比默认</button>
    <button id="hideStyles" aria-label="收起调样式">${icon('close')}</button></div>
    <div class="tuneScroll">
      <div id="styleInputs"></div>
      <div id="styleOutput" hidden><h3>基础与调整记录</h3>
        <textarea id="styleText" readonly aria-label="当前样式参数" spellcheck="false"></textarea>
        <a id="downloadStyle" download="work-list-style.json">下载完整 JSON ${icon('arrow')}</a></div>
    </div>
    <div class="tuneFoot"><button id="resetStyles">全部重置</button><small id="styleNote" role="status">仅当前标签页</small>
    <button id="exportStyles">导出参数</button></div>`;
  const inputs=$('styleInputs'),scroll=panel.querySelector('.tuneScroll');
  const level=()=>view==='home'?'base':view==='custom'?'local':'shared';
  const row=k=>inputs.querySelector('[data-field="'+k+'"]');
  const undoButton=(k,label)=>`<button type="button" data-clear="${k}" aria-label="恢复${label}${view==='custom'?'继承':'默认'}" title="${view==='custom'?'恢复继承':'恢复默认'}">
    <svg class="ic" viewBox="0 0 24 24" aria-hidden="true"><path d="M4 5v6h6M4 11a8 8 0 1 1 2 7"/></svg></button>`;
  function metric(id,[label,min,max,step]){
    return `<div class="sizeLine" data-field="${id}"><label for="size-${id}">${label}</label>
      <input type="range" min="${min}" max="${max}" step="${step}" id="size-${id}">
      <output for="size-${id}"></output>${undoButton(id,label)}</div>`;
  }
  const swatch=id=>`<div class="colorLine" data-field="${id}">
    <input type="color" aria-label="取色" title="选择颜色">
    <label for="hex-${id}">颜色</label>
    <input type="range" min="0" max="255" step="1" aria-label="颜色明暗" title="调整明暗">
    <input type="text" id="hex-${id}" maxlength="7" spellcheck="false" autocomplete="off" aria-label="色号">
    ${undoButton(id,'颜色')}</div>`;
  const entries=Object.entries;
  const nav=id=>`<button class="tuneNav" data-view="${id}">${icon(sections[id][1])}
    ${sections[id][0]}<small id="count-${id}"></small>${icon('right')}</button>`;
  const home=()=>`<h3>共用样式<small>会话与任务列表</small></h3>
    ${entries(basics).map(([id,spec])=>metric(id,spec)).join('')}
    <div class="navBlock">${nav('text')}${nav('spacing')}${nav('actions')}</div>
    <div class="navBlock"><h3>高级</h3>${nav('custom')}</div>`;
  const layoutPage=()=>`<h3>共用对齐</h3>${metric('pad',layout.pad)}${metric('gap',layout.gap)}
    <p class="roleHint">项目名、会话标题和上方操作保持左对齐。</p>
    <h3>分组</h3>${metric('section',layout.section)}${metric('project-gap',layout['project-gap'])}
    <p class="roleHint">分区上下各留一份。组尾间距只在项目展开时生效。</p>`;
  function editPage(){
    const local=view==='custom',table=local?parts:roles;
    const role=local?parts[target][1]:target;
    const picker=sections[view][2].map(id=>`<option value="${id}" ${target===id?'selected':''}>${table[id][0]}</option>`).join('');
    const where=entries(parts).filter(([,v])=>v[1]===role).map(([,v])=>v[0]).join('、');
    const height=local&&heightKey(target);
    const preview=['strong','text','status','link','ref'].includes(target)||(!local&&['action','status','reference'].includes(role));
    return `<select id="styleTarget" aria-label="${local?'选择组件':'选择共用样式'}">${picker}</select>
      <p class="roleHint">${local?'继承自「'+roles[role][0]+'」':'用于'+where}${target==='text'||target==='main'?'，摘要字号小 1 px':''}</p>
      ${swatch(target)}${metric(target+'-size',ranges.size)}${metric(target+'-weight',ranges.weight)}
      ${height?metric(height,[heights[parts[target][3]],28,42,1]):''}
      ${height&&['chat','task'].includes(parts[target][3])?'<p class="roleHint">选中行和普通行共用行高，切换时位置不变。</p>':''}
      <div class="inherit"><small id="inheritNote"></small><button id="inheritAll">${local?'恢复继承':'恢复默认'}</button></div>
      ${preview?sample:''}
      <div id="overrides"></div>
      ${local&&hasPrevious?'<button id="restorePrevious">载入上版微调</button>':''}`;
  }
  function render(){
    $('tuneHeading').textContent=view==='home'?'调样式':sections[view][0];
    $('tuneBack').hidden=view==='home';
    inputs.innerHTML=view==='home'?home():view==='spacing'?layoutPage():editPage();
    scroll.scrollTop=0;
    sync();
  }
  function selectPart(id){
    target=id;
    if(view==='custom'&&Number.isInteger(parts[id][2]))queuePanel.select(parts[id][2]);
    render();
    $('styleTarget').focus({preventScroll:true});
  }
  function navigate(id){
    const previous=view;view=id;
    if(view==='home'){
      render();
      inputs.querySelector('[data-view="'+previous+'"]')?.focus({preventScroll:true});
    }else if(view==='spacing'){
      render();$('tuneBack').focus({preventScroll:true});
    }else selectPart(view==='custom'&&queuePanel.active===1?'task':sections[view][2][0]);
  }
  const rgb=hex=>hex.slice(1).match(/../g).map(n=>parseInt(n,16));
  const light=hex=>Math.round(rgb(hex).reduce((a,b)=>a+b,0)/3);
  function tint(hex,v){
    const start=light(hex);
    if(v===start)return hex;
    const end=v>start?255:0;
    return '#'+rgb(hex).map(c=>Math.round(c+(end-c)*(v-start)/(end-start)).toString(16).padStart(2,'0')).join('').toUpperCase();
  }
  const names=()=>[...inputs.querySelectorAll('[data-field]')].map(line=>line.dataset.field);
  function customKeys(id){
    return [...Object.keys(attributes).map(attr=>field(id,attr)),heightKey(id)].filter(k=>k&&Object.hasOwn(state.local,k));
  }
  function badges(){
    if(view==='home'){
      for(const [id,[,,ids]] of entries(sections)){
        const count=id==='custom'?Object.keys(state.local).length:Object.keys(state.shared).filter(k=>
          id==='spacing'?Object.hasOwn(layout,k):ids.includes(k.split('-')[0])).length;
        $('count-'+id).textContent=count?count+' 项':'';
      }
    }else if(view!=='spacing'){
      const changed=names().filter(k=>Object.hasOwn(state[level()],k));
      $('inheritNote').textContent=changed.length?changed.length+' 项已调整':view==='custom'?'全部跟随共用样式':'跟随基础设置';
      $('inheritAll').disabled=!changed.length;
      for(const option of $('styleTarget').options){
        const id=option.value,custom=view==='custom';
        const edited=custom?customKeys(id).length:Object.keys(attributes).some(a=>Object.hasOwn(state.shared,field(id,a)));
        const caption=(custom?parts:roles)[id][0]+(edited?' · 已调整':'');
        if(option.text!==caption)option.text=caption;
      }
      if(view==='custom'){
        const other=Object.keys(parts).filter(id=>id!==target&&customKeys(id).some(k=>!changed.includes(k)));
        const html=other.length?'<h3>其他微调</h3>'+other.map(id=>`<button data-part="${id}">${parts[id][0]} ${icon('right')}</button>`).join(''):'';
        if($('overrides').innerHTML!==html)$('overrides').innerHTML=html;
      }
    }
  }
  function sync(source){
    const {common,values}=resolve(state),layer=level();
    for(const [id,value] of entries(comparing?regular:values))document.body.style.setProperty('--list-'+id,format(id,value));
    const shown=layer==='base'?state.base:layer==='local'?values:common;
    for(const k of names()){
      const line=row(k),v=shown[k],range=line.querySelector('[type=range]');
      const changed=layer==='base'?v!==basics[k][4]:Object.hasOwn(state[layer],k);
      line.querySelector('button').disabled=!changed;
      if(typeof v==='string'){
        const text=$('hex-'+k);
        if(text!==source)text.value=v;
        text.removeAttribute('aria-invalid');
        if(range!==source){origin=v;range.value=light(v);}
        line.querySelector('[type=color]').value=v;
        range.setAttribute('aria-valuetext',v);
      }else{
        range.value=v;
        line.querySelector('output').textContent=format(k,v);
      }
    }
    $('resetStyles').textContent=undo?(undo.fromPrevious?'撤销载入':'撤销重置'):'全部重置';
    badges();
  }
  function save(source){
    try{sessionStorage.setItem(key,JSON.stringify(state));}catch{$('styleNote').textContent='刷新前请导出';}
    sync(source);
  }
  function clear(keys){
    for(const k of keys){
      if(level()==='base')state.base[k]=basics[k][4];
      else delete state[level()][k];
    }
    undo=null;save();
  }
  inputs.addEventListener('click',e=>{
    const b=e.target.closest('button');
    if(!b)return;
    if(b.dataset.view)navigate(b.dataset.view);
    else if(b.dataset.part)selectPart(b.dataset.part);
    else if(b.dataset.clear){clear([b.dataset.clear]);row(b.dataset.clear).querySelector('[type=range]').focus({preventScroll:true});}
    else if(b.id==='restorePrevious'){
      undo={before:state,fromPrevious:true};
      state={base:{...state.base},shared:{...state.shared,...oldEdits.shared},local:{...state.local,...oldEdits.local}};
      save();
    }
    else if(b.id==='inheritAll'){clear(names());$('styleTarget').focus({preventScroll:true});}
  });
  inputs.addEventListener('change',e=>{if(e.target.id==='styleTarget')selectPart(e.target.value);});
  inputs.addEventListener('input',e=>{
    const input=e.target,line=input.closest('[data-field]');
    if(!line)return;
    const k=line.dataset.field;
    let value=Number(input.value);
    if(input.type==='text'||input.type==='color'){
      value='#'+input.value.trim().replace(/^#/,'').toUpperCase();
      if(!validColor(value)){input.setAttribute('aria-invalid','true');return;}
    }else if(line.classList.contains('colorLine'))value=tint(origin,value);
    state[level()][k]=value;
    undo=null;save(input);
  });
  inputs.addEventListener('focusin',e=>{if(e.target.type==='text')e.target.select();});
  // Escape may already have changed the view while the old field is losing focus.
  inputs.addEventListener('focusout',e=>{
    if(e.target.type!=='text')return;
    e.target.value=e.target.closest('.colorLine').querySelector('[type=color]').value.toUpperCase();
    e.target.removeAttribute('aria-invalid');
  });
  function compare(on){
    comparing=on;
    $('compareStyles').setAttribute('aria-pressed',String(on));
    $('compareStyles').textContent=on?'返回试调':'对比默认';
    inputs.inert=on;
    for(const id of ['tuneBack','resetStyles','exportStyles'])$(id).disabled=on;
    sync();
  }
  let lastTop;
  function showOutput(on){
    if(exporting===on)return;
    exporting=on;
    if(on)lastTop=scroll.scrollTop;
    inputs.hidden=on;$('styleOutput').hidden=!on;
    $('compareStyles').hidden=on;$('resetStyles').hidden=on;$('tuneBack').hidden=on||view==='home';
    $('exportStyles').textContent=on?'继续调整':'导出参数';
    if(!on){scroll.scrollTop=lastTop;$('exportStyles').focus({preventScroll:true});return;}
    const data=report(state);
    $('styleText').value=entries(data).slice(0,3).filter(([,v])=>Object.keys(v).length).map(([title,v])=>
      '【'+title+'】\n'+entries(v).map(([label,value])=>label+'  '+value).join('\n')).join('\n\n');
    $('downloadStyle').href='data:application/json;charset=utf-8,'+encodeURIComponent(JSON.stringify(data,null,2)+'\n');
    scroll.scrollTop=0;$('styleText').focus();$('styleText').select();
  }
  function open(on){
    if(!on){compare(false);showOutput(false);}
    panel.hidden=!on;document.body.classList.toggle('tuning',on);
    toggle.setAttribute('aria-expanded',String(on));
    if(on){view='home';render();}
    else if(toggle.offsetHeight)toggle.focus({preventScroll:true});
  }
  toggle.onclick=()=>open(panel.hidden);
  $('hideStyles').onclick=()=>open(false);
  $('tuneBack').onclick=()=>navigate('home');
  $('compareStyles').onclick=()=>compare(!comparing);
  $('exportStyles').onclick=()=>showOutput(!exporting);
  $('resetStyles').onclick=()=>{
    if(undo){state=undo.before;undo=null;}
    else{undo={before:state};state=fresh();}
    save();
  };
  panel.addEventListener('keydown',e=>{
    if(e.isComposing||e.keyCode===229)return;
    e.stopPropagation();
    if(e.key==='Enter'&&e.target.type==='text')e.target.blur();
    if(e.key==='Escape'){
      e.preventDefault();
      if(exporting)showOutput(false);
      else if(comparing)compare(false);
      else if(view!=='home')navigate('home');
      else open(false);
    }
  });
  render();
  if(location.hash==='#tune'){
    queuePanel.select(0);
    if(mobile.matches)menu(true);
    open(true);
  }
})();
