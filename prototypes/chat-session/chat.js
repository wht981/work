const {create,targets,plan,commit,addRef,routeFor} = ChatModel
const state = create()
const $ = id => document.getElementById(id)
const draft = $('draft'), log = $('history'), modal = document.querySelector('dialog')
const sheet = $('body'), page = document.body
const stack = []
let chat = state.chats.work
let composing = false

function node(tag, text, cls) {
  const element = document.createElement(tag)
  if (text != null) element.textContent = text
  if (cls) element.className = cls
  return element
}
function button(text, action, cls) {
  const b = node('button',text,cls)
  b.onclick = action
  return b
}
function quote(ref) {
  const q = node('blockquote',ref.text)
  q.append(node('small',ref.source))
  return q
}
function selection(el) {
  return [el.selectionStart,el.selectionEnd,el.selectionDirection]
}
function focusEditor() {
  draft.focus({preventScroll:true})
  draft.setSelectionRange(...chat.selection)
  draft.scrollTop = chat.draftScroll || 0
}
function saveEditor() {
  chat.text = draft.value
  chat.selection = selection(draft)
  chat.draftScroll = draft.scrollTop
}
function material() {
  return chat.key === 'work' ? $('note') : $('excerpt')
}
function layout(next) {
  saveEditor()
  const old = page.dataset.layout
  if (old === 'side' || old === 'closed') chat.sourceScroll = $('source').scrollTop
  if (old !== 'closed') savePosition()
  page.dataset.layout = next
  if (next === 'full') threadList($('threads'))
  $('resize').textContent = next === 'full' ? '小窗' : '完整对话'
  $('source').scrollTop = chat.sourceScroll || 0
  if (next === 'closed') {
    material().focus({preventScroll:true})
    material().scrollIntoView({block:'nearest'})
  } else {
    restorePosition()
    focusEditor()
  }
}
function savePosition() {
  chat.scroll = log.scrollHeight - log.scrollTop - log.clientHeight < 3 ? null : log.scrollTop
}
function restorePosition() {
  log.scrollTop = chat.scroll ?? log.scrollHeight
}
function choose(key) {
  saveEditor()
  savePosition()
  if (page.dataset.layout === 'side') chat.sourceScroll = $('source').scrollTop
  chat = state.chats[key]
  draft.value = chat.text
  $('work').hidden = key !== 'work'
  $('paper').hidden = key !== 'paper'
  $('source').scrollTop = chat.sourceScroll || 0
  render()
  done()
}
function threadList(container) {
  container.replaceChildren(node('small','最近对话'))
  for (const c of Object.values(state.chats)) {
    const b = button(c.title,()=>choose(c.key),'item')
    b.setAttribute('aria-current',String(c === chat))
    b.append(node('small',(c.text ? '草稿 · ' : '') + targets[c.key].topic))
    container.append(b)
  }
}
function showSheet() {
  const {title,draw} = stack.at(-1)
  $('dialogTitle').textContent = title
  sheet.replaceChildren()
  draw()
  if (!modal.open) modal.showModal()
  sheet.scrollTop = 0
  const first = sheet.querySelector('button:not(:disabled)')
  const focusTarget = first || $('dismiss')
  focusTarget.focus({preventScroll:true})
}
function push(title,draw) {
  stack.push({title,draw})
  showSheet()
}
function done() {
  stack.length = 0
  modal.close()
  focusEditor()
}
function back() {
  stack.pop()
  if (stack.length) showSheet()
  else done()
}
modal.oncancel = e => { e.preventDefault(); back() }
$('dismiss').onclick = back

function describe(r) {
  if (r.session === 'read') return '查看已有结果 · 零运行'
  return r.engine + ' · ' + (r.session === 'new' ? '新开 Session' : (r.mode || '接续') + ' ' + r.session)
}
function details(m) {
  push('当时的路由',()=>{
    sheet.append(node('h3',targets[m.target].label),node('p',targets[m.target].topic),
      node('p',describe(m) + (m.run ? ' · ' + m.run : '')))
    sheet.append(node('small',m.run ? '发送原话' : '本地查询 · 未发送'),node('p',m.text,'original'))
    if (m.refs.length) sheet.append(...m.refs.map(quote))
    else sheet.append(node('small','无附加引用'))
    sheet.append(node('p',m.reply,m.unknown ? 'warning' : ''))
  })
}
function evidence() {
  push('WK-42 · 输入框 C 版',()=>{
    sheet.append(node('h3','回车发送，还是换行？'),
      node('p','你决定后，WK-43 才能继续。'),
      node('small','前端 · Codex · CX-42 · 昨天 16:20'),
      node('p','回车发送，Shift + Enter 换行。沿用短消息习惯。'),
      node('small','交互验证 · OpenCode · OC-42 · 昨天 17:05'),
      node('p','回车换行，保留专用发送按钮。长文本不容易误发。'),
      node('p','C 版测试待核实。' + (state.late ? '迟到的通过报告仅适用于 B 版。' : ''),'warning'),
      node('p','第三项调查 R-41 已受理后失联，结果未知。未重试。','warning'))
  })
}
function historyView() {
  log.replaceChildren()
  chat.history.forEach((m,i)=>{
    const pair = node('div',null,'pair')
    pair.append(node('p',m.text,'mine'))
    const who = targets[m.target].label
    pair.append(button(who + '　' + (m.engine || '已有结果') + '  ›',()=>details(m),'byline'))
    pair.append(node('p',m.reply,m.unknown ? 'warning' : ''))
    if (!i && chat.key === 'work') {
      const decision = button('回车发送，还是换行？',evidence,'decision')
      decision.prepend(node('small','WK-42　 /　 输入框 C 版'))
      decision.append(node('span','前端建议发送，交互验证建议换行。'),
        node('span','WK-43 等你决定　查看两份依据 ›','link'))
      pair.append(decision,node('small','C 版测试待核实 · 第三项调查失联，结果未知','warning'))
    }
    if (page.dataset.level === 'all') {
      pair.append(node('small',m.time + '　' + describe(m) + (m.run ? ' · ' + m.run : '')))
      pair.append(...m.refs.map(quote))
    }
    log.append(pair)
  })
}
function composeView() {
  const pending = chat.history.filter(m=>m.unknown)
  $('unknown').hidden = !pending.length
  if (pending.length) {
    $('unknown').textContent = '已受理后断线 · ' + pending.length + ' 项结果未知，未重发 ›'
    $('unknown').onclick = ()=>push('待核实的运行',()=>{
      for (const m of pending) {
        const b = button(targets[m.target].label + ' · ' + m.run,()=>details(m),'item')
        b.append(node('small',describe(m)),node('span',m.text))
        sheet.append(b)
      }
    })
  }
  $('route').textContent = (chat.key === 'work' ? '前端' : '阅读助手') + ' · ' + describe(chat.route) + ' ⌄'
  $('route').title = targets[chat.key].label + ' · 选择路由'
  $('ref').replaceChildren()
  chat.refs.forEach((ref,index)=>{
    const row = node('div',null,'line')
    const view = button(ref.source,()=>push('已选摘录',()=>sheet.append(quote(ref))),'link')
    row.append(view,removeButton(ref,index))
    $('ref').append(row)
  })
  $('notice').textContent = chat.notice
  $('suggest').replaceChildren()
  const examples = ['昨天前端那个怎么样了？']
  if (chat.key === 'paper') examples.unshift('这是什么意思？')
  for (const text of examples) {
    $('suggest').append(button(text,()=>{
      draft.setRangeText(text,draft.selectionStart,draft.selectionEnd,'end')
      onEdit()
      focusEditor()
    },'suggestion'))
  }
  $('suggest').hidden = !!chat.text
  $('preview').disabled = !chat.text.trim()
}
function render() {
  $('title').textContent = chat.title
  threadList($('threads'))
  historyView()
  composeView()
  restorePosition()
}
function onEdit() {
  saveEditor()
  chat.notice = ''
  $('notice').textContent = ''
  $('suggest').hidden = !!chat.text
  $('preview').disabled = !chat.text.trim()
  if (page.dataset.layout === 'full') threadList($('threads'))
}
function selectedRef() {
  const el = material()
  const [a,b] = selection(el)
  const text = el.value.slice(a,b)
  if (!text.trim()) return null
  if (chat.key === 'paper' && a === 0 && text === targets.paper.ref.text) return targets.paper.ref
  const title = chat.key === 'work' ? '架构草稿 v3 §2' : '视觉认知 · 第 3 版 §2.2'
  return {text,source:title + ' · ' + (a+1) + '–' + b}
}
function removeButton(ref,index) {
  const remove = button('×',()=>{
    chat.refs.splice(index,1)
    composeView()
    if (modal.open) showSheet()
    else focusEditor()
  })
  remove.setAttribute('aria-label','移除引用 ' + ref.source)
  remove.title = '从草稿移除这条引用'
  return remove
}
function attach(ref) {
  addRef(chat,ref)
  composeView()
  if (page.dataset.layout === 'closed') layout('side')
  done()
}
function refs() {
  push('添加选段',()=>{
    const choices = new Set([selectedRef(),targets[chat.key].ref])
    choices.delete(null)
    for (const ref of choices) {
      const b = button(ref.source,()=>attach(ref),'item')
      if (chat.refs.some(item => item.source === ref.source && item.text === ref.text)) {
        b.disabled = true
        b.append(node('small','已添加'))
      }
      b.append(node('span',ref.text))
      sheet.append(b)
    }
    sheet.append(node('small','也可回到原文，选中文字后引用。不会附带全文。'))
  })
}
function routes(initial, apply) {
  let r = {...initial}
  push('选择执行上下文',()=>{
    sheet.append(node('h3',targets[r.target].label))
    const option = (title,sub,action,active) => {
      const b = button(title,action,'item')
      b.setAttribute('aria-pressed',String(active))
      b.append(node('small',sub))
      sheet.append(b)
    }
    option('查看已有结果','只在本地查阅，不运行也不发送。',()=>apply({...r,session:'read'}),r.session==='read')
    const group = node('div',null,'group')
    for (const engine of ['Codex','OpenCode']) {
      const b = button(engine,()=>{
        r = routeFor(state,r.target,engine)
        showSheet()
        sheet.querySelector('[data-engine="'+engine+'"]').focus()
      })
      b.dataset.engine = engine
      b.setAttribute('aria-pressed',String(r.engine===engine))
      group.append(b)
    }
    sheet.append(group)
    for (const s of state.sessions.filter(s=>s.target===r.target && s.engine===r.engine)) {
      option('接续 ' + s.id,s.title,()=>apply({...r,session:s.id}),r.session===s.id)
    }
    option('新开 Session','从空白开始，不带旧对话或授权。',()=>apply({...r,session:'new'}),r.session==='new')
    sheet.append(node('small','切换环境只影响下一条。选择后仍可预览和取消。'))
  })
}
function review() {
  saveEditor()
  if (!chat.text.trim() || composing || modal.open) return
  const ambiguous = chat.text.includes('前端')
  let r = ambiguous ? null : {...chat.route}
  function pick() {
    push('你指的是哪位前端？',()=>{
      sheet.append(node('p',chat.text,'original'))
      for (const key of ['work','atlas']) {
        const target = targets[key]
        const b = button(target.label,()=>{
          const base = key === chat.key ? chat.route : routeFor(state,key,chat.route.engine)
          r = {...base,session:/怎么样|进展|结果/.test(chat.text) ? 'read' : base.session}
          stack.pop()
          if (stack.length) showSheet()
          else preview()
        },'item')
        b.append(node('small',target.topic))
        sheet.append(b)
      }
      sheet.append(node('small','选择后先预览。原对话和其他材料留在这里。'),button('取消',done))
    })
  }
  function preview() {
    push('本次范围',()=>{
      const p = plan(state,chat,r)
      const read = p.session === 'read'
      const target = targets[p.target]
      const who = node('div',null,'line')
      who.append(node('h3',target.label))
      if (ambiguous) who.append(button('改选目标',pick,'link'))
      sheet.append(who,node('small',target.topic),
        button(describe(r) + '　⌄',()=>routes(r,choice=>{r=choice; back()}),'item'),
        node('small',read ? '本地查询 · 不发送' : '仅发送以下内容 · 只读模拟'),
        node('p',p.text,'original'))
      if (!read && !p.refs.length) sheet.append(node('small','无附加引用'))
      p.refs.forEach((ref,index)=>{
        const q = quote(ref)
        q.prepend(removeButton(ref,index))
        sheet.append(q)
      })
      if (p.refs.length) sheet.append(node('small','点 × 从草稿移除对应摘录。'))
      if (chat.refs.length && !p.refs.length) {
        sheet.append(node('p',(read ? '仅查阅' : '跨项目') + '，' + chat.refs.length + ' 处摘录留在原对话，不发送。','warning'))
      }
      sheet.append(node('small',read ? '查看已存报告，不创建 Session 或运行。'
        : (p.session === 'new' ? '空白上下文。' : '对方仍可见该 Session 原有内容。') +
          '不附带其他聊天、全文或授权。'))
      const error = node('p','','warning')
      error.setAttribute('role','alert')
      if (!read && state.network !== 'online') error.textContent = state.network === 'lost'
        ? '模拟受理后断线，结果将保留为未知。' : '当前离线，发送会失败并保留草稿。'
      const line = node('div',null,'buttons')
      line.append(button('取消',done),button(read ? '查看结果' : '模拟发送',()=>{
        try {
          chat.notice = commit(state,chat,p) ? '' : '未发送 · 离线。恢复在线后请手动预览。'
        } catch (e) {
          error.textContent = e.message
          return
        }
        draft.value = chat.text
        chat.scroll = null
        render()
        done()
      },'primary'))
      sheet.append(error,line)
    })
  }
  if (ambiguous) pick()
  else preview()
}

$('resize').onclick = ()=>layout(page.dataset.layout === 'full' ? 'side' : 'full')
$('close').onclick = ()=>layout('closed')
$('reopen').onclick = ()=>layout('side')
$('switch').onclick = ()=>push('切换对话',()=>threadList(sheet))
$('route').onclick = ()=>routes(chat.route,r=>{chat.route=r; composeView(); done()})
$('add').onclick = refs
$('useNote').onclick = $('usePaper').onclick = ()=>{
  if (selectedRef()) attach(selectedRef())
  else material().focus()
}
$('level').onchange = e=>{
  savePosition()
  page.dataset.level = e.target.value
  historyView()
  restorePosition()
}
$('network').onchange = e=>{
  state.network = e.target.value
  if (state.network === 'online') {
    for (const c of Object.values(state.chats)) if (c.notice) c.notice = '已恢复在线 · 仍未发送，请手动预览。'
    $('notice').textContent = chat.notice
  }
}
$('late').onclick = ()=>{
  state.late = true
  $('late').textContent = 'B 通过 · C 待核实'
  $('late').setAttribute('aria-disabled','true')
}
draft.oninput = onEdit
draft.onblur = saveEditor
draft.oncompositionstart = ()=>{composing = true}
draft.oncompositionend = ()=>{composing = false; onEdit()}
$('preview').onclick = review
document.addEventListener('keydown',e=>{
  if (composing || e.isComposing || e.keyCode === 229 || modal.open || e.defaultPrevented) return
  if (e.key === 'Enter' && e.target === draft && !e.shiftKey) {
    e.preventDefault()
    if (!e.repeat) review()
  }
  if (e.key === 'Escape' && page.dataset.layout !== 'closed') {
    e.preventDefault()
    layout(page.dataset.layout === 'full' ? 'side' : 'closed')
  }
})
$('note').setSelectionRange(2,6,'backward')
$('excerpt').setSelectionRange(0,targets.paper.ref.text.length)
render()
