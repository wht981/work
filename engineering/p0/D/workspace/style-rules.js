'use strict';
// Shared styles are calculated first. Only explicitly edited properties override them.
window.listStyleRules=(()=>{
  const basics={
    font:['字体大小',12,16,.5,13.5], tone:['文字明暗',-30,30,1,0],
    emphasis:['强调字重',400,700,10,500], density:['列表行高',28,42,1,31]
  };
  const layout={
    pad:['左侧留白',12,26,1,15],gap:['图文间距',4,14,1,8],
    section:['分区留白',0,12,1,6],'project-gap':['展开组尾间距',0,16,1,3]
  };
  // Label, color, size relative to list text, use emphasis.
  const roles={
    main:['主要内容','#60666B',0,false],
    heading:['结构标题','#494D51',0,true],
    active:['当前内容','#494D51',0,true],
    sectionName:['分区标题','#8F9397',-1.5,true],
    secondary:['辅助信息','#8C9094',-2,false],
    controls:['列表操作','#60666B',0,false],
    action:['浮窗操作','#1B3933',-1.5,true],
    reference:['引用链接','#41658D',-1.5,false],
    status:['状态说明','#8F9397',-2,false]
  };
  // Consumer, role, optional list position and shared row height. Summary uses a smaller size.
  const parts={
    chat:['普通会话','main',0,'chat'], selected:['选中会话','active',0,'chat'],
    project:['项目名','heading',0,'project'],
    task:['普通任务','main',1,'task'], current:['选中任务','active',1,'task'],
    nav:['列表操作','controls',null,'nav'],muted:['分区标题','sectionName'],faint:['时间与数量','secondary'],
    strong:['浮窗标题','heading'],text:['浮窗摘要','main'],status:['浮窗项目与状态','status'],
    link:['浮窗操作','action'],ref:['GitHub 编号','reference']
  };
  const heights={project:'项目行高',chat:'会话行高',task:'任务行高',nav:'操作行高'};
  const attributes={color:'颜色',size:'字号',weight:'字重'};
  const ranges={size:['字号',10,18,.5],weight:['字重',300,800,10],height:['行高',28,42,1]};
  const fresh=()=>({base:Object.fromEntries(Object.entries(basics).map(([id,v])=>[id,v[4]])),shared:{},local:{}});
  const validColor=v=>typeof v==='string'&&/^#[a-f0-9]{6}$/i.test(v);
  const valid=(v,[,min,max,step])=>Number.isFinite(v)&&v>=min&&v<=max&&Number.isInteger((v-min)/step);
  const field=(id,attr)=>attr==='color'?id:id+'-'+attr;
  const heightKey=id=>parts[id][3]&&parts[id][3]+'-height';
  function restore(data){
    const state=fresh();
    for(const [id,spec] of Object.entries(basics))if(valid(data?.base?.[id],spec))state.base[id]=data.base[id];
    for(const [id,spec] of Object.entries(layout))if(valid(data?.shared?.[id],spec))state.shared[id]=data.shared[id];
    for(const [level,table] of [['shared',roles],['local',parts]]){
      for(const id of Object.keys(table))for(const attr of Object.keys(attributes)){
        const name=field(id,attr),v=data?.[level]?.[name];
        if(attr==='color'?validColor(v):valid(v,ranges[attr]))state[level][name]=v;
      }
    }
    for(const id of Object.keys(heights)){
      const k=id+'-height',v=data?.local?.[k];
      if(valid(v,ranges.height))state.local[k]=v;
    }
    return state;
  }
  const shade=(hex,delta)=>'#'+hex.slice(1).match(/../g).map(n=>
    Math.min(255,Math.max(0,parseInt(n,16)+delta)).toString(16).padStart(2,'0')).join('').toUpperCase();
  function resolve({base,shared,local}){
    const basic={},inherited={};
    for(const [id,[,hex,offset,bold]] of Object.entries(roles)){
      basic[id]=['action','reference'].includes(id)?hex:shade(hex,base.tone);
      basic[id+'-size']=Math.max(10,base.font+offset);
      basic[id+'-weight']=bold?base.emphasis:400;
    }
    for(const [id,spec] of Object.entries(layout))basic[id]=spec[4];
    const common={...basic,...shared};
    for(const [id,[,role]] of Object.entries(parts)){
      for(const attr of Object.keys(attributes))inherited[field(id,attr)]=common[field(role,attr)];
    }
    inherited['text-size']=Math.max(10,inherited['text-size']-1);
    for(const id of Object.keys(heights))inherited[id+'-height']=base.density;
    for(const id of Object.keys(layout))inherited[id]=common[id];
    return {basic,common,inherited,values:{...inherited,...local}};
  }
  const format=(k,v)=>typeof v==='string'||k.endsWith('-weight')||k==='emphasis'?v:
    k==='tone'?(v>0?'+':'')+v:v+'px';
  function describe(values,table){
    const out={};
    for(const [id,[label]] of Object.entries(table))for(const [attr,name] of Object.entries(attributes)){
      const k=field(id,attr);
      if(Object.hasOwn(values,k))out[label+name]=format(k,values[k]);
    }
    for(const [id,[label]] of Object.entries(layout))if(Object.hasOwn(values,id))out[label]=format(id,values[id]);
    for(const [id,label] of Object.entries(heights)){
      const k=id+'-height';
      if(Object.hasOwn(values,k))out[label]=format(k,values[k]);
    }
    return out;
  }
  function report(state){
    return {
      '基础':Object.fromEntries(Object.entries(basics).map(([k,[label]])=>[label,format(k,state.base[k])])),
      '共用调整':describe(state.shared,roles),'组件微调':describe(state.local,parts),
      '实际样式':describe(resolve(state).values,parts)
    };
  }
  return {basics,layout,parts,roles,attributes,ranges,heights,field,heightKey,format,fresh,resolve,restore,report,validColor};
})();
