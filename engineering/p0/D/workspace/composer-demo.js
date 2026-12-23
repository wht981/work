'use strict';
// Synthetic transport for the composer only. Never constructs a product IPC request.
(() => {
  function demo(examples){
    const choices=new Map(examples.map(item=>[item.id,item]));
    const sessions=new WeakMap();
    const state=s=>{
      if(!sessions.has(s))reset(s);
      return sessions.get(s);
    };
    function reset(s,id='chat.ready'){
      const item=choices.get(id);
      const allowed=['reply','not-sent','lost','revoked','expired','accepted'].includes(item?.fixture);
      sessions.set(s,{item,result:allowed?'ready':'blocked',sent:[],reads:[],attempt:null});
    }
    const canSend=s=>['ready','reply'].includes(state(s).result);
    const canRead=s=>state(s).result==='unknown'&&state(s).item.fixture==='lost';
    function submit(s,text){
      const trial=state(s);
      if(!canSend(s))return false;
      const mode=trial.item.fixture;
      trial.attempt=Object.freeze({session:s.id,client:s.client,model:s.model,text});
      if(mode==='not-sent'){
        trial.result='not-sent';
        return false;
      }
      trial.sent.push(trial.attempt);
      trial.result=mode==='reply'?'reply':mode==='accepted'?'accepted':'unknown';
      // Only the ordinary local conversation generates a message and a reply.
      return trial.result==='reply';
    }
    function lookup(s){
      if(!canRead(s))return;
      const trial=state(s);
      trial.reads.push(trial.attempt);
      if(trial.reads.length===2)trial.result='accepted';
    }
    return {state,reset,canSend,canRead,submit,lookup};
  }
  if(typeof module!=='undefined'&&module.exports)module.exports=demo;
  else window.listTrial.composerDemo=demo;
})();
