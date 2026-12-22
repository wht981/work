'use strict'
// Standalone synthetic project and chat list. No external sessions or file access.
// A task key and a repository-scoped issue are different references.
// Keep the repository on the issue itself, independent of the display group.
const task = key => ({kind:'task', key})
const issue = (repo, number) => ({kind:'issue', repo, number})
const projects = [
  {id:'work', location:'仓库 work · 主工作树', title:'Work', expanded:true, hint:'架构与交互',
    sessions:[
      ['outline','架构草稿','刚刚','Codex',task('WK-40'),0],
      ['enter','输入框的回车行为','8 分钟','Codex',task('WK-42'),1],
      ['ime','验证中文输入法','26 分钟','OpenCode',issue('work', 128),1]
    ], files:['架构草稿 v1','WK-42 · 输入框 C 版']},
  {id:'work-ui', location:'仓库 work · 目录 frontend/', title:'前端', scope:'Work', hint:'输入框',
    sessions:[
      ['versions','输入框 C 版的两份意见','1 小时','OpenCode',task('WK-42'),0],
      ['late','核对迟到的测试报告','昨天','Codex',issue('work', 129),1]
    ], files:['WK-42 · 输入框 C 版','B 版自动测试 · 迟到报告']},
  {id:'atlas-ui', location:'独立仓库 atlas-web', title:'前端', scope:'Atlas', hint:'搜索页',
    sessions:[
      ['suggest','搜索建议','2 小时','Codex',task('AT-18'),0],
      ['keys','键盘选择搜索结果','昨天','OpenCode',issue('atlas-web', 37),1]
    ], files:['AT-18 · 搜索页 A 版','最近使用的搜索条件']},
  {id:'reading', location:'本地资料夹 · 未关联仓库', title:'论文阅读', expanded:true, hint:'记忆与学习',
    sessions:[
      ['recall','默写和重读的区别','昨天','Codex',task('RD-16'),0],
      ['delay','延迟测试的条件','3 天','OpenCode',task('RD-17'),1]
    ], files:['提取与记忆 · 第 3 段','理解先于回忆 · 第 5 段']},
  {id:'long', location:'仓库 research · 工作树 notes', title:'多会话协作中的上下文切换与长期工作记录研究', hint:'研究笔记',
    sessions:[
      ['switch','切换之后回到哪里','上周','Codex',task('UX-10'),0],
      ['quote','如何找回昨天的选句','上周','OpenCode',issue('research', 61),1]
    ], files:['现场恢复实验记录','间隔一天后的访谈提纲']}
]
const api = window.WorkProjectRow
const sheet = new CSSStyleSheet()
sheet.replaceSync(api.css)
document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet]
const rows = document.querySelector('#rows')
const dialog = document.querySelector('dialog')
const density = document.querySelector('select')

function items(labels) {
  return labels.map(label => {
    const li = document.createElement('li')
    li.textContent = label
    return li
  })
}

// One delayed preview shared by the list. No second tooltip on a long row.
const details = document.querySelector('#details')
let revealed, previewTimer
function dismiss() {
  clearTimeout(previewTimer)
  details.hidden = true
  revealed?.removeAttribute('aria-describedby')
}
function reveal(button) {
  if (revealed === button) return
  dismiss()
  revealed?.removeAttribute('data-reveal')
  revealed = button
  if (!button) return
  button.setAttribute('data-reveal', '')
  previewTimer = setTimeout(() => {
    details.querySelector('strong').textContent = button.querySelector('.title').textContent
    details.querySelector('small').textContent = button.querySelector('.age').textContent
    const relation = details.querySelector('.relation')
    relation.replaceChildren(button.querySelector('.harness').cloneNode(true), button.dataset.link)
    relation.classList.toggle('issue', button.querySelector('.meta').classList.contains('issue'))
    const chat = chats.get(button.parentElement.dataset.chat)
    details.querySelector('.status').textContent = [chat.link && chat.status,chat.text && '草稿'].filter(Boolean).join(' · ')
    details.querySelector('.material').textContent = chat.material ? '材料 · ' + chat.material : ''
    details.querySelector('.source').textContent = button.dataset.source
    details.hidden = false
    button.setAttribute('aria-describedby', details.id)
    const box = button.parentElement.getBoundingClientRect()
    const side = box.right + details.offsetWidth + 22 <= innerWidth
    const top = side ? box.top - 8 : box.bottom + details.offsetHeight + 12 <= innerHeight
      ? box.bottom + 4 : box.top - details.offsetHeight - 4
    details.style.left = (side ? box.right + 14 : box.right - details.offsetWidth) + 'px'
    details.style.top = Math.max(6, Math.min(top, innerHeight - details.offsetHeight - 6)) + 'px'
  }, 550)
}
rows.addEventListener('scroll', () => {
  if (!revealed) return
  const box = revealed.getBoundingClientRect()
  const bounds = rows.getBoundingClientRect()
  if (box.bottom <= bounds.top || box.top >= bounds.bottom) reveal(null)
  else if (!details.hidden) dismiss()
})
window.addEventListener('resize', () => reveal(null))
window.addEventListener('blur', () => reveal(null))
document.addEventListener('keydown', event => {
  if (event.key === 'Escape' && !event.isComposing && event.keyCode !== 229) dismiss()
})

const byId = id => document.getElementById(id)
const search = byId('search')
const draft = byId('draft')
const messages = byId('messages')
const pinned = byId('pinned')
const chats = new Map()
const work = projects[0]
const footer = document.querySelector('footer')
const archived = []
// Match the monochrome marks used in the TaskRow and SessionRow samples.
const marks = {
  Director:'<circle cx="12" cy="12" r="10.5" fill="currentColor" stroke="none"/><path d="M9 9v6m6-6v6" stroke="white" stroke-width="2.2"/>',
  Codex: '<path d="M5 17a4.8 4.8 0 0 1-.3-9.2A7 7 0 0 1 18 7a5.2 5.2 0 0 1 .7 10.3H5Z"/><path d="m8 9 2.6 2.5L8 14m5-.1h3"/>',
  OpenCode: '<path stroke="none" fill="currentColor" fill-rule="evenodd" d="M3 2h18v20H3zm4 4v12h10V6z"/><path stroke="none" fill="currentColor" opacity=".5" d="M7 10h7v8H7z"/>'
}

function mount(data, list) {
  const chat = {age:'刚刚', text:'', status:'', ...data}
  const {id, title, age, harness, link, project} = chat
  chats.set(id, chat)
  const item = document.createElement('li')
  item.dataset.chat = id
  chat.line = item
  const button = document.createElement('button')
  button.type = 'button'
  button.className = 'session'
  chat.button = button
  button.innerHTML = '<svg class="harness" viewBox="0 0 24 24" role="img"></svg>' +
    '<span class="title"></span><small class="age"></small><small class="meta"></small>'
  const icon = button.querySelector('.harness')
  icon.innerHTML = marks[harness]
  icon.setAttribute('aria-label', harness)
  button.querySelector('.title').textContent = title
  button.querySelector('.age').textContent = age
  const meta = button.querySelector('.meta')
  meta.classList.add(link?.kind || 'state')
  meta.textContent = !link ? chat.status : link.kind === 'issue' ? 'Issue #' + link.number : '任务 ' + link.key
  button.dataset.link = link?.kind === 'issue' ? 'Issue ' + link.repo + '#' + link.number : meta.textContent
  button.dataset.source = chat.parent ? '来自「' + chat.parent.title + '」' : project?.location || '本地对话'
  button.setAttribute('aria-label', [title, age, harness, button.dataset.link].join('，'))
  const action = document.createElement('button')
  action.type = 'button'
  action.className = 'archive'
  action.setAttribute('aria-label', '归档，' + title)
  action.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="4" width="18" height="4" rx="1"/><path d="M5 8v10q0 2 2 2h10q2 0 2-2V8m-10 4h6"/></svg>'
  action.onclick = () => archive(chat)
  item.onpointerenter = item.onpointermove = event => {
    if (event.target.closest('#count,#resume')) reveal(null)
    else reveal(button)
  }
  item.addEventListener('focusin', event => {
    if (event.target.matches('#count,#resume')) reveal(null)
    else if (event.target.matches(':focus-visible')) reveal(button)
  })
  const leave = event => {
    if (revealed === button && !item.contains(event.relatedTarget)) reveal(null)
  }
  item.addEventListener('focusout', leave)
  item.onpointerleave = leave
  button.onclick = () => select(chat)
  item.append(button, action)
  if (chat.parent) addPin(chat)
  list.append(item)
  return chat
}

function showMaterials(id, button) {
  reveal(null)
  const project = projects.find(item => item.id === id)
  dialog.querySelector('h2').textContent = [project.scope,project.title].filter(Boolean).join(' / ')
  dialog.querySelector('.location').textContent = project.location
  dialog.querySelector('ul').replaceChildren(...items(project.files))
  // Native dialog restores its opener synchronously. A later close event
  // must never reclaim focus after the user has already pressed Tab.
  button.focus({preventScroll:true})
  dialog.showModal()
}
dialog.querySelector('button').onclick = () => dialog.close()

let current, expanded = false, composing = false, serial = 0
const query = () => search.value.trim().toLowerCase()
const isComposing = event => composing || event.isComposing || event.keyCode === 229
const delegates = document.createElement('ul')
delegates.id = 'delegates'
delegates.setAttribute('aria-label','交互体验与协调的委托')
const branch = document.createElement('li')
branch.append(delegates)
const resume = document.createElement('button')
resume.id = 'resume'
const count = document.createElement('button')
count.id = 'count'
count.setAttribute('aria-controls',delegates.id)
const director = mount({
  id:'coord', title:'交互体验与协调', project:work, harness:'Director', status:'1 项待验收',
  text:'如果两个会话都在等……', material:'WK-42 · 输入框 C 版',
  messages:[['我','把任务行、项目行和会话行分开试，先看哪一处需要我决定。'],
    ['Director','TaskRow 已经可以试了，等你验收。ProjectRow 和 SessionRow 的讨论可以各自接着写。']]
}, document.createDocumentFragment())
director.line.append(count, resume)
const children = [
  ['task','TaskRow','Codex','待验收',23,'收起分任务后，还能看出刚才选中的是哪一项吗？'],
  ['project','ProjectRow','OpenCode','进行中',24,'两个同名的前端项目，一个对应目录，一个有独立仓库。'],
  ['session','SessionRow','Codex','可接续',25,'切换以后，试试能不能回到刚才选中的那句话。']
].map(([id,title,harness,status,number,message]) => mount({
  id,title,harness,status,age:({task:'2 分钟',project:'6 分钟',session:'昨天'})[id],parent:director,project:work,link:issue('work',number),
  text:id === 'session' ? '切回对话时，' : '',messages:[[harness,message]]
},delegates))

for (const project of projects) {
  const list = document.createElement('ul')
  list.id = 'sessions-' + project.id
  list.setAttribute('aria-label', [project.scope,project.title,'会话'].filter(Boolean).join(' / '))
  if (project === work) list.append(director.line, branch)
  for (const [id,title,age,harness,link,index] of project.sessions) {
    const material = project.files[index]
    const chat = mount({id,title,age,harness,link,project,material,
      messages:id === 'enter' ? [['Codex','候选词确认后，下一次回车可以发送。'],['OpenCode','长消息容易误发，建议回车换行。']]
        : [[harness,'上次讨论的材料是「' + material + '」。']]},list)
    chat.line.className = 'original'
  }
  const row = api.create({
    ...project, controls:list.id, density:density.value,
    onToggle(open) {
      if (query()) search.value = ''
      project.expanded = open
      sync()
      if (open) {
        const fits = row.offsetHeight + list.offsetHeight + 2 <= rows.clientHeight
        const target = fits ? list : list.querySelector('li:not([hidden])') || row
        target.scrollIntoView({block:'nearest'})
      }
    },
    onMaterials:showMaterials
  })
  project.row = row
  project.list = list
  project.toggle = row.querySelector('[data-action=toggle]')
  project.toggle.onmousedown = keepEditor
  rows.append(row, list)
}
density.onchange = () => {
  for (const row of rows.querySelectorAll('.work-project')) row.dataset.density = density.value
}

// The same stable chat and DOM row survive filtering, pinning and archival.
function matches(chat, term) {
  return [chat.title, chat.harness, chat.status, chat.text && '草稿', chat.button.dataset.link,
    chat.project?.scope, chat.project?.title, chat.material].filter(Boolean).join(' ').toLowerCase().includes(term)
}
function sync() {
  reveal(null)
  const term = query()
  const nested = children.filter(c => !c.pinned && !c.archived)
  const pending = nested.filter(c => c.status === '待验收').length
  director.status = pending ? pending + ' 项待验收' : '可接续'
  director.button.querySelector('.meta').textContent = director.status
  director.button.dataset.link = director.status
  director.button.setAttribute('aria-label',director.title + '，Director，' + director.status)
  for (const chat of chats.values()) {
    chat.line.hidden = !!chat.archived || !matches(chat,term)
    if (chat === current) chat.button.setAttribute('aria-current','true')
    else chat.button.removeAttribute('aria-current')
  }
  const found = nested.some(c => !c.line.hidden)
  branch.hidden = !found || !(expanded || term || director.archived)
  if (term && found && !director.archived) director.line.hidden = false
  count.hidden = !!term || !nested.length
  count.textContent = nested.length + ' 项'
  count.setAttribute('aria-expanded',String(!branch.hidden))
  count.setAttribute('aria-label',(expanded?'收起':'展开') + nested.length + ' 项委托，' + director.status)
  resume.hidden = !!term || !branch.hidden || !nested.includes(current)
  resume.replaceChildren()
  if (!resume.hidden) {
    const label = document.createElement('span')
    label.textContent = '当前 · ' + current.title
    resume.append(current.button.querySelector('.harness').cloneNode(true), label,
      current.button.querySelector('.meta').cloneNode(true))
  }
  for (const project of projects) {
    const any = [...project.list.children].some(child => !child.hidden)
    project.row.hidden = !!term && !any
    project.list.hidden = term ? !any : !project.expanded
    project.toggle.setAttribute('aria-expanded',String(!project.list.hidden))
  }
  for (const group of [pinned,byId('created')]) group.hidden = !group.querySelector('li:not([hidden])')
  byId('empty').hidden = !term || [...chats.values()].some(c => !c.line.hidden)
  footer.hidden = !archived.length
  footer.querySelector('span').textContent = archived.length ? '已归档「' + archived.at(-1).chat.title + '」' : ''
}
function keepEditor(event) {
  if (document.activeElement === draft) event.preventDefault()
}
function save() {
  if (!current) return
  current.text = draft.value
  current.selection = [draft.selectionStart, draft.selectionEnd, draft.selectionDirection]
  current.scroll = draft.scrollTop
  current.bodyScroll = messages.scrollTop
}
function render() {
  byId('subject').textContent = current?.title || '选择一个会话'
  byId('context').textContent = current ? [
    current.parent ? '来自「' + current.parent.title + '」' : [current.project?.scope,current.project?.title].filter(Boolean).join(' / '),
    current.harness, current.link && current.button.dataset.link
  ].filter(Boolean).join('  /  ') : ''
  messages.replaceChildren(...(current?.messages || []).map(([name,text]) => {
    const p = document.createElement('p')
    const by = document.createElement('small')
    by.textContent = name
    p.append(by,text)
    return p
  }))
  if (current?.id === 'ime' && !current.replied) {
    const action = document.createElement('button')
    action.id = 'simulate'
    action.textContent = current.waiting ? '等待报告…' : '模拟收到迟到报告'
    action.disabled = !!current.waiting
    action.onmousedown = keepEditor
    action.onclick = () => {
      const target = current
      target.waiting = action.disabled = true
      action.textContent = '等待报告…'
      setTimeout(() => {
        target.replied = true
        target.status = '已回复 · B 版'
        target.button.querySelector('.age').textContent = '已回复'
        target.messages.push(['OpenCode','迟到的报告仅适用于 B 版，C 版仍待核实。'])
        if (target === current) {
          const note = document.createElement('p')
          note.textContent = target.messages.at(-1)[1]
          messages.querySelector('#simulate')?.replaceWith(note)
        }
      },1200)
    }
    messages.append(action)
  }
  draft.disabled = !current
  draft.value = current?.text || ''
  if (!current) return
  messages.scrollTop = current.bodyScroll || 0
  draft.setSelectionRange(...(current.selection || [current.text.length,current.text.length,'none']))
  draft.scrollTop = current.scroll || 0
}
function locate(chat) {
  if (!chat || chat.pinned) return
  if (chat.project) chat.project.expanded = true
  if (chat.parent) expanded = true
}
function select(chat, focus=true) {
  if (composing || chat.archived) return
  save()
  search.value = ''
  current = chat
  locate(chat)
  sync()
  render()
  if (focus) {
    draft.focus({preventScroll:true})
    draft.scrollTop = chat.scroll || 0
    chat.line.scrollIntoView({block:'nearest'})
    if (chat.line.matches(':hover')) reveal(chat.button)
  }
}
function disclose(open, keyboard) {
  expanded = open
  sync()
  const target = open && current?.parent && !current.pinned ? current.button : count
  if (keyboard) target.focus({preventScroll:true})
  target.scrollIntoView({block:'nearest'})
}
count.onmousedown = keepEditor
count.onclick = event => disclose(!expanded, event.detail === 0 || delegates.contains(document.activeElement))
resume.onclick = () => select(current)

function addPin(chat) {
  const pin = document.createElement('button')
  pin.className = 'pin'
  pin.setAttribute('aria-label','固定 ' + chat.title)
  pin.setAttribute('aria-pressed','false')
  pin.innerHTML = '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="m11 2 7 7-4 1-3 5-6-6 5-3Zm-3 10-6 6"/></svg>'
  pin.onmousedown = keepEditor
  pin.onclick = () => {
    const focused = document.activeElement === pin
    chat.pinned = !chat.pinned
    pin.setAttribute('aria-pressed',String(chat.pinned))
    pin.setAttribute('aria-label',(chat.pinned ? '取消固定 ' : '固定 ') + chat.title)
    if (chat.pinned) pinned.append(chat.line)
    else {
      locate(chat)
      const next = children.slice(children.indexOf(chat)+1).find(c => !c.pinned)
      delegates.insertBefore(chat.line,next?.line || null)
    }
    sync()
    if (focused) pin.focus({preventScroll:true})
    chat.line.scrollIntoView({block:'nearest'})
  }
  chat.line.append(pin)
}
function visibleChats() {
  return [...rows.querySelectorAll('[data-chat]')].filter(line => line.getClientRects().length)
    .map(line => chats.get(line.dataset.chat))
}
function archive(chat) {
  if (composing) return
  const siblings = visibleChats().filter(c => c.line.parentElement === chat.line.parentElement)
  const at = siblings.indexOf(chat)
  const next = siblings[at+1] || siblings[at-1]
  const wasCurrent = chat === current
  if (wasCurrent) save()
  archived.push({chat, wasCurrent})
  chat.archived = true
  if (wasCurrent) {
    current = null
    render()
  }
  sync()
  const fallback = chat.parent && !director.archived && !chat.pinned ? director.button : chat.project?.toggle
  const target = next?.button || fallback
  const focus = target?.getClientRects().length ? target : search
  focus.focus()
}
footer.querySelector('button').onclick = () => {
  if (composing) return
  const {chat,wasCurrent} = archived.pop()
  chat.archived = false
  search.value = ''
  locate(chat)
  if (wasCurrent && !current) select(chat)
  else {
    sync()
    chat.button.focus()
  }
}

draft.oninput = draft.onblur = save
draft.addEventListener('compositionstart', () => { composing = true })
draft.addEventListener('compositionend', () => { composing = false; save() })
draft.onkeydown = event => {
  if (event.key !== 'Escape' || isComposing(event) || !current) return
  event.preventDefault()
  if (!details.hidden) { dismiss(); return }
  search.value = ''
  sync()
  const target = current.button.getClientRects().length ? current.button
    : resume.getClientRects().length ? resume : current.project.toggle
  target.focus()
}
rows.addEventListener('keydown', event => {
  if (isComposing(event) || event.defaultPrevented) return
  if (event.key === 'Escape' && !details.hidden) { dismiss(); return }
  const chat = chats.get(event.target.closest('[data-chat]')?.dataset.chat)
  if (!chat) return
  const list = visibleChats()
  const i = list.indexOf(chat)
  const index = {ArrowUp:i-1,ArrowDown:i+1,Home:0,End:list.length-1}[event.key]
  if (typeof index === 'number') {
    event.preventDefault()
    list[Math.max(0,Math.min(index,list.length-1))].button.focus()
  } else if (event.key === 'ArrowRight' && chat === director && !count.hidden) {
    event.preventDefault()
    if (expanded) children.find(c => !c.archived && !c.pinned)?.button.focus()
    else disclose(true,true)
  } else if (['ArrowLeft','Escape'].includes(event.key) && expanded && !count.hidden &&
      (chat === director || (chat.parent && !chat.pinned && !director.archived))) {
    event.preventDefault()
    disclose(false,true)
  }
})
search.oninput = () => { sync(); rows.scrollTop = 0 }
search.onkeydown = event => {
  if (isComposing(event)) return
  if (event.key === 'Escape') {
    event.preventDefault()
    search.value = ''
    sync()
    current?.line.scrollIntoView({block:'nearest'})
  }
  if (event.key !== 'Enter' && event.key !== 'ArrowDown') return
  event.preventDefault()
  const first = visibleChats().find(c => matches(c,query()))
  if (!first) return
  if (event.key === 'Enter') select(first)
  else first.button.focus()
}
const choices = byId('choices')
const choose = byId('choose')
function menu(open) {
  choices.hidden = !open
  choose.setAttribute('aria-expanded',String(open))
  if (open) {
    reveal(null)
    choices.firstElementChild.focus()
  }
}
function create(harness) {
  if (composing) return
  menu(false)
  const list = byId('created')
  const chat = mount({id:'new-' + ++serial, title:'新建对话 ' + serial, harness,
    status:'未启动', messages:[[harness,'这是本地草稿，尚未启动执行。']]},list)
  list.prepend(chat.line)
  select(chat)
}
byId('new').onclick = () => create('Director')
choose.onclick = () => menu(choices.hidden)
for (const button of choices.children) button.onclick = () => create(button.textContent)
choices.onkeydown = event => {
  if (event.key === 'Escape') { menu(false); choose.focus() }
  if (['ArrowUp','ArrowDown'].includes(event.key)) {
    event.preventDefault()
    const options = [...choices.children]
    options[(options.indexOf(event.target) + (event.key === 'ArrowUp' ? 2 : 1))%3].focus()
  }
}
for (const type of ['focusin','pointerdown']) document.addEventListener(type,event => {
  if (!event.target.closest('.create')) menu(false)
})
select(director,false)
