const { test } = require('node:test')
const assert = require('node:assert/strict')
const { create, plan, commit, routeFor, addRef, targets } = require('./model.js')

test('同名目标先选，改选不附带原材料或目标报告', () => {
  const state = create()
  const chat = state.chats.paper
  chat.text = '昨天前端那个怎么样了？'
  addRef(chat,{source: '论文', text: '私有选段'})
  assert.throws(() => plan(state, chat, chat.route), /选择/)
  for (const target of ['work','atlas']) {
    const route = routeFor(state, target, 'Codex')
    const preview = plan(state, chat, route)
    assert.deepEqual(preview.refs, [])
    assert.ok(!JSON.stringify(preview).includes('论文'))
  }
  assert.equal(state.runs, 0)
})

test('只查看不运行，离线不创建 Session 或重发，已受理失联不重复', () => {
  const s = create(), c = s.chats.work
  c.text = '再核对一次'
  const p = plan(s, c, {...c.route, session: 'new'})
  s.network = 'offline'
  assert.equal(commit(s, c, p), false)
  assert.equal(c.text, p.text)
  s.network = 'online'
  assert.equal(s.runs, 0)
  const lookup = plan(s,c,{...c.route,session:'read'})
  commit(s,c,lookup)
  assert.equal(s.runs,0)
  assert.equal(c.route.session,'CX-42')
  c.text = p.text
  s.network = 'lost'
  commit(s,c,p)
  assert.equal(s.runs,1)
  assert.equal(c.history.at(-1).unknown,true)
  s.network = 'online'
  assert.throws(() => commit(s,c,p))
  c.text = p.text
  assert.throws(() => commit(s,c,p),/核实/)
  assert.equal(s.runs,1)
})

test('历史快照与环境绑定，切回原 Session 后可接续', () => {
  const s = create(), c = s.chats.work
  c.text = '用新上下文'
  commit(s,c,plan(s,c,{...c.route,session:'new'}))
  const first = c.history.at(-1)
  assert.equal(first.mode,'新开')
  assert.equal(first.session,c.route.session)
  c.text = '下一个问题'
  assert.throws(() => plan(s,c,{...c.route,engine:'OpenCode'}))
  commit(s,c,plan(s,c,routeFor(s,'work','OpenCode')))
  assert.equal(first.engine,'Codex')
  assert.equal(c.route.session,'OC-44')
  c.text = '回原上下文'
  commit(s,c,plan(s,c,{...c.route,engine:'Codex',session:'CX-42'}))
  assert.equal(c.history.at(-1).mode,'接续')
  assert.equal(s.runs,3)
})

test('预览后改稿拒发，临时插问不改原路由和未发的材料', () => {
  const state = create(), chat = state.chats.work
  chat.text = '再请前端复查'
  addRef(chat,{source:'草稿',text:'未选用的材料'})
  const route = {...chat.route}
  const p = plan(state,chat,routeFor(state,'atlas','OpenCode'))
  chat.text += '一次'
  assert.throws(()=>commit(state,chat,p),/重新预览/)
  assert.equal(state.runs,0)
  commit(state,chat,plan(state,chat,routeFor(state,'atlas','OpenCode')))
  assert.deepEqual(chat.route,route)
  assert.equal(chat.refs[0].source,'草稿')
  assert.deepEqual(chat.history.at(-1).refs,[])
})

test('相同摘录去重，撤销使旧预览失效，换环境不回填，历史保留快照', () => {
  const s = create(), c = s.chats.work
  const note = {source:'架构草稿 v3 §2 · 3–6',text:'两个会话'}
  c.text = '请前端复查'
  addRef(c,note)
  addRef(c,{...note})
  addRef(c,targets.work.ref)
  const preview = plan(s,c,c.route)
  assert.deepEqual(preview.refs,[note,targets.work.ref])
  c.refs.pop()
  assert.throws(()=>commit(s,c,preview),/重新预览/)
  assert.equal(preview.refs.length,2)
  c.refs.pop()
  const next = routeFor(s,'work','OpenCode')
  assert.deepEqual(plan(s,c,next).refs,[])
  addRef(c,note)
  addRef(c,targets.work.ref)
  commit(s,c,plan(s,c,next))
  assert.deepEqual(c.refs,[])
  addRef(c,note)
  c.refs[0].text = '新选段'
  assert.deepEqual(c.history.at(-1).refs,[note,targets.work.ref])
})

test('本地查阅、离线和跨项目发送不消耗原草稿摘录', () => {
  const s = create(), c = s.chats.work
  addRef(c,targets.work.ref)
  addRef(c,{source:'草稿 v3 §2',text:'两个会话'})
  const expected = structuredClone(c.refs)
  c.text = '昨天前端怎么样了？'
  commit(s,c,plan(s,c,{...c.route,session:'read'}))
  assert.deepEqual(c.history.at(-1).refs,[])
  assert.deepEqual(c.refs,expected)
  c.text = '请前端复查'
  s.network = 'offline'
  assert.equal(commit(s,c,plan(s,c,c.route)),false)
  assert.deepEqual(c.refs,expected)
  s.network = 'lost'
  commit(s,c,plan(s,c,routeFor(s,'atlas','Codex')))
  assert.deepEqual(c.history.at(-1).refs,[])
  assert.deepEqual(c.refs,expected)
  assert.equal(s.runs,1)
})
