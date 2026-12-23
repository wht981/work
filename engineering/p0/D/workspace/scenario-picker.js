'use strict';
// The picker knows only scenario IDs and copy. State and effects belong to the host.
window.listTrial.scenarioPicker=({title,description,examples,choose,back})=>{
  const dialog=document.createElement('dialog');
  dialog.id='scenePicker';
  dialog.setAttribute('aria-labelledby','sceneTitle');
  dialog.innerHTML='<div class="sceneHead"><div><h2 id="sceneTitle">'+esc(title)+'</h2><p>'+esc(description)+'</p></div>'+
    '<button type="button" aria-label="关闭演练菜单">'+icon('close')+'</button></div><div class="sceneList"></div>';
  document.body.append(dialog);
  const list=dialog.querySelector('.sceneList');
  const dismiss=()=>{dialog.close();back();};
  dialog.querySelector('button').onclick=dismiss;
  dialog.oncancel=e=>{e.preventDefault();dismiss();};
  dialog.onclick=e=>{if(e.target===dialog)dismiss();};
  dialog.onkeydown=e=>e.stopPropagation();
  return (id,trace='')=>{
    list.replaceChildren();
    if(trace){
      const p=document.createElement('p');
      p.className='sceneTrace';p.textContent=trace;list.append(p);
    }
    for(const group of new Set(examples.map(item=>item.group))){
      const label=document.createElement('h3');
      label.textContent=group;list.append(label);
      for(const item of examples.filter(x=>x.group===group)){
        const row=document.createElement('button');
        row.type='button';row.dataset.scene=item.id;
        row.setAttribute('aria-pressed',String(id===item.id));
        row.innerHTML='<span>'+esc(item.name)+'</span><small>'+esc(item.hint)+'</small>'+(id===item.id?icon('check'):'');
        row.onclick=()=>{dialog.close();choose(item.id);};
        list.append(row);
      }
    }
    dialog.showModal();
    list.querySelector('[aria-pressed=true]')?.focus({preventScroll:true});
    list.scrollTop=0;
    const current=list.querySelector('[aria-pressed=true]');
    if(current&&current.getBoundingClientRect().bottom>list.getBoundingClientRect().bottom)
      current.scrollIntoView({block:'nearest'});
  };
};
