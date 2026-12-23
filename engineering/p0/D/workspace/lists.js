'use strict';
// Experimental host. Reuse the workspace's jobs, drafts, review sheets and navigation.
(() => {
  document.body.classList.add('linkedTrial');
  document.title='Work · 任务与会话 · 本地试验';
  const style=document.createElement('link');
  style.rel='stylesheet';style.href='lists.css';document.head.append(style);
  const tree=$('tree'), rows=$('trayRows');
  const archived=[], openSections=new Set(['projects','state-1','state-2']);
  const pageSizes=new Map();
  let projectAPI,projectSheet;
  const issueFor=t=>window.taskRowTrial?.issueFor(t);
  let alphabetical=false, showTime=true;
  const folderMark=open=>'<svg class="folder" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linejoin="round" aria-hidden="true">'+
    (open?'<path d="M2 18V6a2 2 0 0 1 2-2h5l2.5 3H19a2 2 0 0 1 2 2v1M2 19l3.2-8h17.6l-3.1 8a1.5 1.5 0 0 1-1.4 1H3.5Q2 20 2 19Z"/>':
    '<path d="M2 18V6a2 2 0 0 1 2-2h5l2.5 3H20a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2Z"/>')+'</svg>';
  const label=s=>s.client;
  const smallAction=(name,id,glyph,title)=>act(name,id,icon(glyph),'tiny',title);
  const unique=xs=>[...new Set(xs)];
  const moveFocus=el=>{if(el){el.focus({preventScroll:true});el.scrollIntoView({block:'nearest'});}};

  // Two deliveries can share one project and one conversation.
  function addProject(name){
    projects.push({id:projects.length+1,name});
    return projects.length;
  }
  const glove=addProject('素材手套'), lab=addProject('研究平台');
  const g=session(glove,'素材收集与去重',1,'Codex','刚刚','拖进重复素材时怎么处理？','保留第一次导入的素材。新来源和标签可以合并，原始文件不会被覆盖。');
  const shared=session(lab,'样本口径与训练集划分',0,'Codex','12 分钟','今天新采的样本能直接训练吗？','先核对重复记录，再按来源划分训练集。采集与训练共用这段讨论，各自保留交付结果。');
  const pipeline=session(lab,'断点续传与采集日志',1,'OpenCode','昨天','采集意外中断怎么办？','先核对最后一个完整批次。只从确认过的记录继续。');
  const train=session(lab,'训练基线与评估',2,'OpenCode','周一','哪组是基线？','固定同一份验证集，先比较两次训练的误差。');
  // Keep historical authors on messages. Ordinary chats address a harness directly.
  for(const s of sessions){s.direct=true;s.agent=null;}
  job('SG-01',glove,'确认重复素材的处理方式',2,[g.id],1,'同一张图片再次拖入时，保留一份文件，合并来源和标签。');
  job('SG-02',glove,'整理拖放区域',1,[g.id],1,'正在核对多张素材拖入时的反馈。');
  job('DC-01',lab,'核对样本去重规则',2,[shared.id,pipeline.id],1,'相同来源、相同内容只保留一条。不同来源的同一内容保留出处。');
  job('DC-02',lab,'验证断点续传',1,[pipeline.id],1,'对照中断前后的批次和缺失记录。');
  job('ML-01',lab,'划分训练集和验证集',2,[shared.id,train.id],2,'按来源分组，避免同一条样本同时进入训练集和验证集。');
  job('ML-02',lab,'复测基线误差',0,[train.id],2,'保留训练配置，使用同一份验证集。');
  function addHistory(){
    if(jobs.some(t=>t.sample))return;
    const stages=[
      ['会话搜索','草稿恢复','键盘导航','项目材料','验收队列','窗口布局'],
      ['图片导入','素材去重','标签合并','缩略图','来源记录','批量导出'],
      ['日志对照','批次校验','断点续采','重复记录','缺失检查','来源核对'],
      ['基线对照','样本划分','误差评估','特征筛选','参数记录','训练日志']
    ];
    const examples=[1,glove,lab,lab];
    for(let i=0;jobs.length<500;i++){
      const n=i%4,p=examples[n];
      const name=stages[n][Math.floor(i/4)%6]+' · 第 '+(1+Math.floor(i/24))+' 批';
      const t=job('H-'+(i+1),p,name,4,[],n===3?2:1,'仅用于测试长列表的历史样例。');
      t.sample=true;
    }
    save();render();toast('已补到 500 项 · 刷新可重置');
  }

  // One acceptance decision owns one deliverable, even when several people work on it.
  const list=task('WK-46');
  list.links.unshift(1);
  list.title='打磨任务列表';
  const report='WK-48';
  let foldedReport;
  const requirements=[
    {test:'行高 32 px'},
    {test:'状态图标可辨认'},
    {test:'320 和 390 px 下操作按钮可见',standalone:true}
  ];
  const result=t=>t.id===report?'验证报告':'任务列表';
  function plan(separate){
    const groups=new Map();
    for(const test of requirements){
      const key=separate&&test.standalone?report:list.id;
      if(!groups.has(key))groups.set(key,[]);
      groups.get(key).push(test);
    }
    return groups;
  }
  function setCriteria(t,requirements){
    t.condition=requirements.map(r=>r.test).join('，')+(t.id===report?'，分别记录检查结果。':'。');
    t.body=t.id===report?'交互验证会单独提交报告，等你验收。':'前端正在调整行距和图标。';
  }
  setCriteria(list,requirements);
  sess(1).messages[0].question='把任务列表的行距、状态图标和窄窗布局一起调好，给我试一版。';
  const canChange=()=>[list,task(report)].every(t=>!t||(t.links.includes(1)&&!t.archived&&t.status===1&&!t.submitted));
  function replan(separate){
    if(!canChange()||!!task(report)===separate)return;
    save();
    const groups=plan(separate);
    list.rev++;
    setCriteria(list,groups.get(list.id));
    if(groups.has(report)){
      if(foldedReport){
        foldedReport.links=unique([...foldedReport.links,...list.links]);
        jobs.push(foldedReport);
        foldedReport=null;
      }else job(report,list.project,'提交窄窗验证报告',1,[...list.links],2,'');
      const t=task(report);
      setCriteria(t,groups.get(report));
      t.history.unshift('从 '+list.id+' 拆出，单独验收窄窗报告。');
      list.history.unshift('窄窗验证改为独立交付，见 '+report+'。');
    }else{
      foldedReport=task(report);
      foldedReport.rev++;
      list.links=unique([...list.links,...foldedReport.links]);
      foldedReport.history.unshift('验收条件合并到 '+list.id+'。');
      list.history.unshift(report+' 尚未交付，窄窗验证已并入本次验收。');
      jobs.splice(jobs.indexOf(foldedReport),1);
    }
    window.taskRowTrial?.setCurrent(separate?report:list.id);
    openSections.add('state-1');render();
    if(queuePanel.active===1)rows.scrollTop=0;
    restoreDraft();
  }
  function coordination(){
    const extra=task(report), items=[list,extra].filter(Boolean);
    const open=items.filter(t=>t.status!==4);
    let reply=extra?'窄窗报告要单独验收。我把它交给交互验证，前端继续调列表，两项可以分别交付。':
      foldedReport?'窄窗验证已并回列表。交互验证继续检查，你只要验收一次。':
      '前端调行距和图标，交互验证检查窄窗。三处改动一起验收，我只跟进一项。';
    if(!open.length)reply='已全部验收，任务已退出活跃列表。交付记录保留在这里。';
    else if(open.length<items.length)reply=result(items.find(t=>t.status===4))+'已验收。还剩'+result(open[0])+'。';
    else if(items.some(t=>t.submitted))reply=extra?'两项分别验收。退回其中一项，另一项的结果仍然保留。':'三处改动一起验收，打开任务就能核对交付条件。';
    if(items.some(t=>!t.links.includes(1)))reply='关联已调整。这里只显示仍与这段会话关联的交付，其他任务可在「看板」里找到。';
    const change=canChange()?act('requirement',extra?'joint':'separate',
      (extra?'改成一起验收':'窄窗报告单独交付')+icon('arrow'),'changeRequirement'):'';
    const visible=t=>t.links.includes(1);
    const done=items.filter(t=>t.status===4&&visible(t));
    const history=done.length?'<details><summary>已验收 · '+done.length+'</summary><div class="linked">'+done.map(jobRow).join('')+'</div></details>':'';
    const live=open.some(visible)?'<div class="linked">'+open.filter(visible).map(jobRow).join('')+'</div>':'';
    return '<div class="coordination"><p aria-live="polite">'+esc(reply)+'</p>'+live+history+change+'</div>';
  }
  // The two lists share disclosure controls. Counts always refer to the full section.
  function section(key,title,count,content,extra=''){
    const open=openSections.has(key);
    return '<section class="listSection"><div class="sectionHead">'+
      '<button class="disclosure" data-do="section" data-id="'+key+'" aria-expanded="'+open+'" aria-controls="body-'+key+'">'+
      esc(title)+icon('right')+'<small>'+count+'</small></button>'+extra+'</div>'+
      '<div class="sectionBody" id="body-'+key+'"'+(open?'':' hidden')+'>'+content+'</div></section>';
  }
  function taskLine(t){
    return '<div class="entry" data-key="'+t.id+'"><button class="openFallback">'+short(t.title)+symbol(t.status)+'</button></div>';
  }
  const taskKey=t=>'state-'+t.status;
  function taskMarkup(){
    const active=jobs.filter(t=>!t.archived);
    const groups=[1,2,0,3,4].map(status=>{
      const key='state-'+status;
      const tasks=active.filter(t=>t.status===status);
      if(status===1)tasks.sort((a,b)=>Number(b.id===report||b===list)-Number(a.id===report||a===list));
      if(status===2)tasks.sort((a,b)=>Number(a.held)-Number(b.held));
      if(status===0)tasks.reverse();
      const limit=pageSizes.get(key)||12;
      const more=tasks.length>limit?act('moreTasks',key,'再显示 '+Math.min(tasks.length-limit,12)+' 项','moreRows'):'';
      const content=openSections.has(key)?tasks.slice(0,limit).map(taskLine).join('')+more||note('暂无任务'):'';
      const extra=status===2?smallAction('review','','arrow','打开待我处理'):'';
      return section(key,states[status],tasks.length,content,extra);
    });
    const stored=jobs.filter(t=>t.archived);
    if(stored.length)groups.push(section('taskArchive','归档',stored.length,stored.map(t=>
      act('restoreTask',t.id,short(t.title)+icon('left'),'jump','恢复 '+t.title)).join('')));
    return groups.join('');
  }
  const taskHint=t=>[statusText(t),t.links.length+' 个会话',t.condition||t.body].join(' · ');
  function archiveTask(id){
    task(id).archived=true;archived.push(task(id));
    save();render();undoBar();
  }
  function undoBar(){
    const t=archived.at(-1);
    $('undoArchive').hidden=!t;
    $('undoArchive').innerHTML=t?short('已归档 · '+t.title)+act('undoArchive','','撤销','text'):'';
  }

  // One chat can be reached from several tasks. Only its stable id owns a draft.
  const chatHint=(s,count)=>[s.title,label(s),s.draft?'有草稿':s.time,count+' 个关联任务'].join('，');
  const chatBadge=s=>s.draft?icon('pencil'):showTime?esc(s.time):'';
  // Updating draft presence must not replace the row under an open preview.
  function updateDraft(s){
    const hint=chatHint(s,related(s.id).length);
    for(const row of tree.querySelectorAll('[data-chat="'+s.id+'"] .session')){
      row.setAttribute('aria-label',hint);
      row.querySelector('small').innerHTML=chatBadge(s);
    }
    window.listDock?.updateSessions();
  }
  function chatLine(s){
    const current=s.id===view.sid, tasks=related(s.id);
    const hint=chatHint(s,tasks.length);
    return '<div class="chatLine'+(current?' here':'')+'" data-chat="'+s.id+'">'+
      '<button data-do="session" data-id="'+s.id+'" class="session'+(current?' selected':'')+'" aria-label="'+esc(hint)+'"'+
      (current?' aria-current="true"':'')+'>'+short(s.title)+'<small>'+chatBadge(s)+'</small></button>'+
      '<div class="chatTools">'+smallAction('chatLinks',s.id,'link','查看关联任务 · '+tasks.length)+
      smallAction('archiveChat',s.id,'tray','归档会话')+'</div></div>';
  }

  const menuButton=()=>tree.querySelector('[data-do=projectOptions]');
  const options=document.createElement('div');
  options.id='projectOptions';options.popover='manual';
  options.setAttribute('role','group');options.setAttribute('aria-label','项目列表选项');
  rail.append(options);
  function projectOptions(){
    if(options.matches(':popover-open')){options.hidePopover();return;}
    const item=(key,text,checked)=>'<button data-do="projectSetting" data-id="'+key+'"'+
      (checked===undefined?'':' aria-pressed="'+checked+'"')+'>'+text+(checked?icon('check'):'')+'</button>';
    options.innerHTML=item('sort','按项目名称排序',alphabetical)+item('time','显示会话时间',showTime)+
      '<hr>'+item('expand','展开所有项目')+item('collapse','收起所有项目');
    options.showPopover();
    const r=menuButton().getBoundingClientRect(),b=options.getBoundingClientRect();
    options.style.left=Math.max(8,r.right-b.width)+'px';
    options.style.top=(r.bottom+b.height+10<innerHeight?r.bottom+4:r.top-b.height-4)+'px';
    options.querySelector('button').focus({preventScroll:true});
  }
  options.addEventListener('toggle',()=>{
    const open=options.matches(':popover-open');
    menuButton()?.setAttribute('aria-expanded',String(open));
    if(!open)setTimeout(queuePanel.settle,0);
  });
  function closeOptions(event){
    if(options.matches(':popover-open')&&!options.contains(event.target)&&!menuButton()?.contains(event.target))options.hidePopover();
  }
  for(const event of ['pointerdown','focusin','scroll'])document.addEventListener(event,closeOptions,true);
  window.addEventListener('resize',()=>options.hidePopover());
  function projectSetting(key){
    options.hidePopover();
    if(key==='sort')alphabetical=!alphabetical;
    else if(key==='time')showTime=!showTime;
    else {
      openSections.add('projects');
      for(const p of projects)key==='expand'?expanded.add(p.id):expanded.delete(p.id);
    }
    sidebar();menuButton()?.focus({preventScroll:true});
  }
  function folder(p){
    const group=document.createElement('section');
    group.className='group';
    const holder=document.createElement('div');
    holder.className='projectHost';
    const children=document.createElement('div');
    children.id='project-'+p.id;children.className='children';
    const list=sessions.filter(s=>s.project===p.id&&!s.archived);
    children.hidden=!expanded.has(p.id);
    children.innerHTML=list.map(s=>chatLine(s)).join('')||act('newChat',p.id,'＋ 新建会话','session muted');
    if(projectAPI){
      const root=holder.attachShadow({mode:'open',delegatesFocus:true});
      root.adoptedStyleSheets=[projectSheet];
      const item=projectAPI.create({id:p.id,title:p.name,expanded:expanded.has(p.id),
        hint:list.length+' 个会话',controls:children.id,
        onToggle:()=>run('fold',String(p.id))});
      item.querySelector('[data-action=materials]')?.remove();
      item.querySelector('.chevron')?.remove();
      item.querySelector('.folder').outerHTML=folderMark(expanded.has(p.id));
      root.append(item);
    }else holder.innerHTML=act('fold',p.id,folderMark(expanded.has(p.id))+esc(p.name),'plainFolder');
    // Native shadow events stay in D2. The host carries a locator for the existing dock.
    holder.dataset.do='fold';holder.dataset.id=p.id;holder.tabIndex=-1;
    holder.setAttribute('aria-expanded',String(expanded.has(p.id)));
    holder.addEventListener('click',e=>{e.stopPropagation();if(e.composedPath()[0]===holder)run('fold',String(p.id));});
    if(!projectAPI)holder.firstElementChild.onclick=()=>run('fold',String(p.id));
    group.append(holder,children);
    return group;
  }
  function sidebar(){
    window.listTrial?.hidePreview?.();
    const y=tree.scrollTop;
    const recent=sessions.filter(s=>!s.archived).sort((a,b)=>(b.order||0)-(a.order||0));
    const stored=sessions.filter(s=>s.archived);
    tree.innerHTML=section('projects','项目',projects.length,'',smallAction('projectOptions','','more','项目列表选项')+smallAction('newProject','','plus','新建项目'))+
      section('recent','最近',recent.length,recent.map(chatLine).join('')||note('没有最近会话'))+
      section('chatArchive','归档',stored.length,stored.map(s=>
        act('restoreChat',s.id,short(s.title)+icon('left'),'jump','恢复 '+s.title)).join('')||note('还没有归档会话'));
    const ordered=alphabetical?[...projects].sort((a,b)=>a.name.localeCompare(b.name,'zh-CN')):projects;
    $('body-projects').append(...ordered.map(folder));
    menuButton().setAttribute('aria-controls',options.id);
    menuButton().setAttribute('aria-expanded',String(options.matches(':popover-open')));
    tree.scrollTop=y;
  }
  function revealSession(id){
    const s=sess(id);if(!s)return;
    s.order=Date.now();
    if(s.archived)openSections.add('chatArchive');
    else if(!s.project)openSections.add('recent');
    else if(openSections.has('projects')||!openSections.has('recent')){
      openSections.add('projects');expanded.add(s.project);
    }
  }

  const conditionField='<label>交付条件<input id="condition" required maxlength="160" placeholder="怎样才算完成？例如，320 px 下可操作"></label>';
  const routeOptions=()=>window.listTrial?.composer?.limited?'':('<label>Harness<select id="newRoute">'+Object.keys(clients).map(name=>option(name,name)).join('')+'</select></label>');
  const taskTools=t=>(t.condition?'<div class="criteria"><small>交付条件</small>'+esc(t.condition)+'</div>':'')+
    '<div class="linkTools">'+act('editChats',t.id,icon('link')+'管理关联','soft')+'</div>';
  const checkbox=(id,name,selected)=>'<label class="choice"><input type="checkbox" name="association" value="'+id+'" '+
    (selected?'checked':'')+'>'+esc(name)+'</label>';
  const done='<button class="primary" type="submit">保存关联</button>';
  function dialog({kind,id}){
    if(kind==='issuePreview'){
      const t=task(id);
      return {title:'GitHub · #'+issueFor(t),body:note(projectName(t.project)+' · 本地模拟，未连接 GitHub')+
        '<h2>'+esc(t.title)+'</h2><p>'+esc(t.condition||t.body)+'</p>'+note(statusText(t)+' · '+t.id+' · 第 '+t.rev+' 版'),
        foot:act('pop','','返回','soft')+act('detail',t.id,'查看任务','primary')};
    }
    if(kind==='editChats'){
      const t=task(id);
      return {title:'管理任务关联',body:note(t.title)+
        '<div class="caption">关联会话 · 可跨项目</div>'+sessions.map(s=>checkbox(s.id,
          s.title+' · '+projectName(s.project)+(s.archived?' · 已归档':''),t.links.includes(s.id))).join('')+
        note('只改变关联。不会发送草稿或启动执行。'),foot:done};
    }
    if(kind==='editTasks'){
      const s=sess(id);
      return {title:'管理会话关联',body:note(s.title)+jobs.map(t=>
        checkbox(t.id,t.id+' · '+t.title,t.links.includes(s.id))).join(''),foot:done};
    }
    if(kind==='taskLinks'){
      const t=task(id);
      return {title:'关联会话 · '+t.links.length,body:note(t.title)+
        (t.links.map(sid=>sessionRow(sess(sid))).join('')||note('这项任务尚未关联会话。')),
        foot:act('editChats',t.id,'管理关联','soft')+act('detail',t.id,'查看任务','primary')};
    }
    if(kind==='chatLinks'){
      const s=sess(id), list=related(s.id);
      return {title:'关联任务 · '+list.length,body:note(s.title+' · '+label(s))+
        (list.map(jobRow).join('')||note('这段会话没有任务。')),
        foot:act('editTasks',s.id,'管理关联','soft')+act('session',s.id,'进入会话','primary')};
    }
    if(kind==='help')return {title:'试用统一列表',body:
      '<p>悬停「项目」，点「…」调整排序和时间。点击文件夹展开会话。悬停会话或任务可以移入浮窗操作，键盘用 → 进入、Esc 返回。</p>'+
      '<p>右侧图标依次表示客户端与模型，悬停图标可看全名。GitHub 编号仅打开本地模拟记录。</p>'+
      '<p>点输入框展开，切换 Harness 和模型。＋ 可引用对话、试用技能或命令。听写只插入示例文字，不访问麦克风。输入框下方可对照 Work v1，普通会话只在本页编辑。Enter 在本页模拟发送，Shift + Enter 换行。点放大图标写长文，Esc 收回。</p>'+
      '<p>在「交互体验与协调」点「窄窗报告单独交付」，观察一项变两项。交付前可改成一起验收。</p>'+
      '<p>打开任务，核对交付条件，模拟交付后采纳或退回。已采纳的结果仍能从会话和全部任务找到。</p>'+
      '<p>在「核对样本去重规则」和「划分训练集和验证集」里打开同一段会话，检查草稿和选区。历史样例见「看板」。</p>'+
      note('合成数据 · 仅本页有效。归档隐藏列表入口，保留关联及待验收责任。刷新重置。')+
      note($('trialVersion').textContent+' · '+$('projectVersion').textContent),
      foot:act('homeBrief','','阅读简报','soft')+(!jobs.some(t=>t.sample)?act('history500','','补到 500 项','primary'):note('已加入历史样例'))};
  }
  function submit({kind,id}){
    if(kind==='newJob'){
      if(!$('condition').value.trim()){
        $('condition').setCustomValidity('请填写交付条件');$('condition').reportValidity();return true;
      }
      openSections.add('state-0');return false;
    }
    if(!['editChats','editTasks'].includes(kind))return false;
    const values=new Set([...modal.querySelectorAll('[name=association]:checked')].map(el=>el.value));
    if(kind==='editChats'){
      task(id).links=[...values].map(Number);
    }else{
      for(const t of jobs){
        const sid=Number(id);
        if(values.has(t.id)&&!t.links.includes(sid))t.links.push(sid);
        if(!values.has(t.id))t.links=t.links.filter(link=>link!==sid);
      }
    }
    render();pop();toast('双向关联已更新');return true;
  }
  function runTrial(action,id){
    const s=sess(id);
    const toggle=(set,key)=>set.has(key)?set.delete(key):set.add(key);
    const focusAction=()=>moveFocus(rail.querySelector('[data-do="'+action+'"][data-id="'+id+'"]'));
    if(action==='projectOptions'){projectOptions();return true;}
    if(action==='projectSetting'){projectSetting(id);return true;}
    if(['chatLinks','taskLinks','editTasks','editChats','issuePreview'].includes(action)){openPage({kind:action,id});return true;}
    if(action==='allBoard'){mode='board';openDesk();return true;}
    if(action==='requirement'){replan(id==='separate');return true;}
    if(action==='history500'){
      closeModal();queuePanel.select(1);
      addHistory();rows.scrollTop=0;return true;
    }
    if(action==='section'){
      toggle(openSections,id);
      if(id.startsWith('state-')||id==='taskArchive')queuePanel.refresh();
      else sidebar();
      focusAction();return true;
    }
    if(action==='moreTasks'){
      const n=pageSizes.get(id)||12;
      pageSizes.set(id,n+12);queuePanel.refresh();
      moveFocus($('body-'+id).querySelectorAll('.entry')[n]?.querySelector('.rowHost,button'));return true;
    }
    if(action==='archiveChat'){
      s.archived=true;archived.push(s);sidebar();listDock.updateSessions();undoBar();return true;
    }
    if(action==='restoreTask'||action==='restoreChat'||action==='undoArchive'){
      const item=action==='undoArchive'?archived.at(-1):action==='restoreTask'?task(id):s;
      if(!item)return true;
      item.archived=false;
      const at=archived.indexOf(item);if(at>=0)archived.splice(at,1);
      if(item.links){openSections.add(taskKey(item));save();render();}
      else {revealSession(item.id);sidebar();listDock.updateSessions();}
      undoBar();toast('已恢复「'+item.title+'」');return true;
    }
    return false;
  }

  function projectMode(refresh=false){openSections.add('projects');if(refresh)sidebar();}
  function ready(version,density){
    $('versionPair').prepend(version);density.hidden=true;
    $('review').hidden=true;
    $('tasks').dataset.do='allBoard';$('tasks').innerHTML=icon('board')+'看板';
    render();
    window.taskRowTrial.setCurrent(list.id);
    if(['#compose','#scenarios'].includes(location.hash))go({sid:2},false);
    else queuePanel.select(1);
  }
  function handover(){
    const running=t=>t?.status===1&&!t.archived;
    return [list,task(report)].find(running)||jobs.find(running);
  }
  function delivered(t){
    if(t===list||t.id===report){
      t.submitted=true;
      t.body=t.id===report?'第 '+t.rev+' 版 · 320 px 下标题截断，按钮可用。390 px 下标题完整，按钮可用。':
        '第 '+t.rev+' 版 · 行高 32 px，状态图标可辨认。'+(task(report)?'窄窗验证另行提交。':'320 和 390 px 下操作按钮可见。');
    }
  }
  const browsing=()=>tree.matches(':hover,:focus-within')||window.listTrial?.previewOpen?.()||options.matches(':popover-open');
  for(const event of ['focusout','pointerleave']){
    tree.addEventListener(event,()=>setTimeout(queuePanel.settle,0));
  }
  window.listTrial={tasks:taskMarkup,sidebar,updateDraft,dialog,submit,run:runTrial,archiveTask,taskHint,taskTools,browsing,
    coordination,conditionField,routeOptions,ready,projectMode,revealSession,handover,delivered,fromDraft:false};
  $('sheets').after(Object.assign(document.createElement('div'),{id:'undoArchive',hidden:true}));
  document.querySelector('.help span').innerHTML='<span id="versionPair"><span id="projectVersion">连接 D2…</span></span>';
  const isChange=e=>e.target.closest('[data-do=section],[data-do=fold]');
  rail.addEventListener('mousedown',e=>{
    window.listTrial.fromDraft=document.activeElement===draft;
    if(window.listTrial.fromDraft)save();
    if(isChange(e)&&document.activeElement===draft)e.preventDefault();
  },true);
  rail.addEventListener('click',e=>{
    if(window.listTrial.fromDraft&&isChange(e))queueMicrotask(()=>{
      if(!modal.open&&view.sid&&!mobile.matches)restoreDraft();
    });
  },true);
  rail.addEventListener('keydown',()=>{window.listTrial.fromDraft=false;},true);
  tree.addEventListener('keydown',e=>{
    if(composition||e.isComposing||e.defaultPrevented)return;
    const line=e.target.closest('.chatLine');
    if(!line)return;
    const all=[...tree.querySelectorAll('.chatLine .session')].filter(el=>el.offsetHeight);
    const index=all.indexOf(line.querySelector('.session'));
    if(['ArrowUp','ArrowDown'].includes(e.key)){
      e.preventDefault();moveFocus(all[Math.max(0,Math.min(all.length-1,index+(e.key==='ArrowUp'?-1:1)))]);
    }
  });

  // Only a trusted sibling's exported component is loaded, never the standalone page.
  let loading=false, queued;
  function install(api){
    const version=$('projectVersion');
    try{
      if(api?.api!==1||!api.revision||!api.css||typeof api.create!=='function')throw Error();
      if(projectAPI&&projectAPI.revision===api.revision&&projectAPI.css===api.css&&
          String(projectAPI.create)===String(api.create)){queued=null;version.textContent=api.revision;return;}
      if(modal.open||browsing()){queued=api;return;}
      const sheet=new CSSStyleSheet();sheet.replaceSync(api.css+
        `
        .work-project:hover {background:transparent}
        .work-project strong {color:var(--list-project);font-size:var(--list-project-size);font-weight:var(--list-project-weight);line-height:1.4}
        .work-project .folder {color:var(--list-project);width:16px;height:16px;margin:0}
        .work-project [data-action=toggle] {gap:var(--list-gap);padding:2px 8px;min-height:var(--list-project-height)}
        `);
      if(!sheet.cssRules.length||!api.create({id:0,title:'验证'}).querySelector('[data-action=toggle]'))throw Error();
      projectAPI=api;projectSheet=sheet;queued=null;version.textContent=api.revision;sidebar();
    }catch{version.textContent=projectAPI?'保留 '+projectAPI.revision:'项目行回退';}
  }
  function loadProject(){
    if(loading||document.hidden)return;
    if(location.protocol!=='file:'||!location.pathname.endsWith('/p0-d-experience/work/engineering/p0/D/workspace/index.html'))return install(null);
    loading=true;
    const script=document.createElement('script');
    delete window.WorkProjectRow;
    script.src='../../../../../../d-project-files/work/prototypes/project-files/project-row.js?v='+Date.now();
    script.onload=script.onerror=()=>{
      loading=false;script.remove();const api=window.WorkProjectRow;delete window.WorkProjectRow;install(api);
    };
    document.head.append(script);
  }
  const settle=()=>setTimeout(()=>{if(queued)install(queued);},0);
  tree.addEventListener('pointerleave',settle);tree.addEventListener('focusout',settle);
  modal.addEventListener('close',settle);
  setInterval(()=>{if(!queuePanel.active&&!['face','line','mini'].includes(document.body.dataset.shape))loadProject();},4500);
  window.addEventListener('focus',loadProject);
  $('sessionTab').addEventListener('click',loadProject);
  const controls=document.createElement('link');
  controls.rel='stylesheet';controls.href='tuner.css';document.head.append(controls);
  function loadScript(src){
    const script=document.createElement('script');script.async=false;script.src=src;document.head.append(script);
  }
  loadScript('preview.js');loadScript('trial.js');loadScript('style-rules.js');
  loadScript('composer-samples.js');
  loadScript('../collab/chat.js');loadScript('composer-demo.js');loadScript('scenario-picker.js');
  loadScript('composer.js');
  // The inspector reads its defaults from the host stylesheet on first paint.
  if(style.sheet)loadScript('tuner.js');
  else style.addEventListener('load',()=>loadScript('tuner.js'),{once:true});
  loadProject();
})();
