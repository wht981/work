'use strict';
const assert=require('node:assert/strict');
const create=require('../workspace/composer-demo.js');
module.exports=examples=>{
  const demo=create(examples);
  const other={id:2,client:'OpenCode',model:'Qwen3'};
  const observed=new Map();
  for(const item of examples){
    const s={id:1,client:'Codex',model:'GPT-5'};
    demo.reset(s,item.id);
    const trial=demo.state(s);
    const reply=demo.submit(s,'一条消息');
    assert.equal(reply,trial.result==='reply');
    if(!reply){
      assert.ok(!demo.canSend(s));
      assert.equal(demo.submit(s,'重复按键'),false);
    }
    assert.ok(demo.canSend(other));demo.lookup(other);
    assert.equal(trial.reads.length,0);
    // A fresh view of this session must read the same attempt. No automatic lookup.
    assert.equal(demo.state(s),trial);
    if(trial.result==='unknown'){
      assert.equal(trial.sent.length,1);
      assert.equal(trial.attempt.text,'一条消息');
      assert.ok(Object.isFrozen(trial.attempt));
    }
    demo.lookup(s);
    if(item.fixture==='lost'){
      assert.equal(trial.reads.length,1);
      assert.equal(trial.result,'unknown');
      assert.equal(demo.submit(s,'编辑后的文本'),false);
    }
    demo.lookup(s);demo.lookup(s);
    for(const ref of trial.reads)assert.equal(ref,trial.sent[0]);
    observed.set(item.id,{sends:trial.sent.length,reads:trial.reads.length,result:trial.result});
    demo.reset(s);
    assert.equal(demo.state(s).sent.length,0);
    assert.equal(demo.state(s).reads.length,0);
  }
  demo.reset(other,'unregistered');
  assert.equal(demo.submit(other,'缺少依据'),false);
  return observed;
};
