'use strict';
// Projection of synthetic examples for #9 only. No network, SDK or Work IPC.
// See ../COMPOSER-API.md for source fields and limits. IDs are sample data.
(() => {
  const codex={
    data:[
      {model:'gpt-5',displayName:'GPT-5',defaultReasoningEffort:'medium',
        supportedReasoningEfforts:[{reasoningEffort:'low'},{reasoningEffort:'medium'},{reasoningEffort:'high'}]},
      {model:'gpt-5-mini',displayName:'GPT-5 mini',defaultReasoningEffort:'low',
        supportedReasoningEfforts:[{reasoningEffort:'low'},{reasoningEffort:'medium'}]}
    ],
    skills:[{name:'审查代码',enabled:true},{name:'解释改动',enabled:true},{name:'已停用',enabled:false}]
  };
  const claude=[
    {value:'sonnet',displayName:'Sonnet',supportsEffort:false},
    {value:'opus',displayName:'Opus',supportsEffort:true,supportedEffortLevels:['medium','high']}
  ];
  // Illustrative variant IDs. They can denote presets other than reasoning strength.
  const openCode=[
    {name:'Qwen3',variants:[]},
    {name:'DeepSeek V3',variants:['fast','deep']}
  ];
  const display=value=>value.charAt(0).toUpperCase()+value.slice(1);
  const reasoning=(values=[],initial)=>({
    label:'Effort',options:values.map(display),
    initial:initial&&values.includes(initial)?display(initial):null
  });
  const profiles={
    Codex:{
      models:Object.fromEntries(codex.data.filter(m=>!m.hidden).map(m=>[m.displayName,
        reasoning(m.supportedReasoningEfforts?.map(x=>x.reasoningEffort),m.defaultReasoningEffort)])),
      extras:codex.skills.filter(x=>x.enabled).map(x=>['spark','Skill',x.name])
    },
    OpenCode:{
      models:Object.fromEntries(openCode.map(m=>[m.name,{label:'变体',options:m.variants}])),
      extras:[['link','命令','查找文档'],['search','命令','搜索代码'],['spark','Skill','解释代码']]
    },
    'Claude Code':{
      models:Object.fromEntries(claude.map(m=>[m.displayName,reasoning(m.supportsEffort?m.supportedEffortLevels:[])])),
      extras:[['spark','命令','梳理思路'],['paper','命令','总结对话']]
    }
  };
  // Simulated dictation belongs to the input surface, independently of the harness.
  window.listTrial.composerSamples={profiles,dictation:true};
})();
