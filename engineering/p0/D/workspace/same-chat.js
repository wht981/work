'use strict';
// Offline variation of D30 chat.unknown. No product command or real transport.
(() => {
  function replay(create,examples){
    const transport=create(examples);
    const chat={id:'W',client:'A',model:'m7'};
    transport.reset(chat,'chat.unknown');
    const wire=transport.state(chat);
    const scope=sequence=>Object.freeze({chat:chat.id,harness:chat.client,thread:'a7',sequence});
    let current=scope(1),models=['m7'],canWrite=true,original=null,receipt=null;
    const delayed={...current,models:['m7'],allowed:true,expires:5};
    const routeKeys=['chat','harness','thread','sequence'];
    const attemptKeys=['chat','harness','thread','message','attempt','version'];
    const matches=(expected,event,keys)=>keys.every(key=>expected[key]===event[key]);
    const send=()=>{
      if(!canWrite||!chat.model||original)return false;
      transport.submit(chat,'请复核 B 版');
      original=Object.freeze({...current,message:'M1',attempt:'T1',version:'B'});
      canWrite=false;
      return true;
    };
    function switchTo(harness){
      if(harness===chat.client)return;
      chat.client=harness;
      current=scope(current.sequence+1);
      chat.model=null;models=[];canWrite=false;
    }
    function deliver(event){
      if(event.kind==='catalog'){
        if(!matches(current,event,routeKeys)||event.allowed!==true||!(event.expires>4))return false;
        models=[...event.models];
        // A catalog never selects a model or grants permission to send.
        return true;
      }
      if(event.kind!=='receipt'||!original||receipt||wire.result!=='accepted'||
         !matches(original,event,attemptKeys)||typeof event.id!=='string'||!event.id.trim())return false;
      receipt=event.id;
      return true;
    }
    function lookup(){
      if(!original||!transport.canRead(chat))return [];
      transport.lookup(chat);
      // Simulate the second response being queued alongside the first A's catalog.
      if(wire.result!=='accepted')return [];
      return [{kind:'catalog',...delayed},{kind:'receipt',...original,id:'ack-T1'}];
    }
    const view=()=>({
      current,models:[...models],selection:chat.model,canWrite,original,receipt,
      m1:receipt?'已受理':original?'结果未知':'待发送',m2:'本地草稿',
      sends:wire.sent.length,reads:wire.reads.length
    });
    return {send,switchTo,lookup,deliver,view,wire};
  }
  if(typeof module!=='undefined'&&module.exports)module.exports=replay;
  else window.listTrial.sameChat=replay;
})();
