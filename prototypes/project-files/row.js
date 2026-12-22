'use strict'
// Synthetic session labels for the ProjectRow sample, independent of D3.
const projects = [
  {id:'work', title:'Work', expanded:true, hint:'3 个会话 · 架构与交互',
    sessions:[
      ['架构草稿','刚刚','Codex','WK-40'],
      ['输入框的回车行为','8 分钟','Codex','WK-42'],
      ['验证中文输入法','26 分钟','OpenCode','#128']
    ], files:['架构草稿 v1','WK-42 · 输入框 C 版']},
  {id:'work-ui', title:'前端', scope:'Work', hint:'输入框 · 2 个会话',
    sessions:[
      ['输入框 C 版的两份意见','1 小时','OpenCode','WK-42'],
      ['核对迟到的测试报告','昨天','Codex','#129']
    ], files:['WK-42 · 输入框 C 版','B 版自动测试 · 迟到报告']},
  {id:'atlas-ui', title:'前端', scope:'Atlas', hint:'搜索页 · 2 个会话',
    sessions:[
      ['搜索建议','2 小时','Codex','AT-18'],
      ['键盘选择搜索结果','昨天','OpenCode','#37']
    ], files:['AT-18 · 搜索页 A 版','最近使用的搜索条件']},
  {id:'reading', title:'论文阅读', expanded:true, hint:'2 个会话 · 记忆与学习',
    sessions:[
      ['默写和重读的区别','昨天','Codex','RD-16'],
      ['延迟测试的条件','3 天','OpenCode','RD-17']
    ], files:['提取与记忆 · 第 3 段','理解先于回忆 · 第 5 段']},
  {id:'long', title:'多会话协作中的上下文切换与长期工作记录研究', hint:'研究笔记 · 2 个会话',
    sessions:[
      ['切换之后回到哪里','上周','Codex','UX-10'],
      ['如何找回昨天的选句','上周','OpenCode','#61']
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

// One preview at a time, even when pointer and keyboard target different rows.
let revealed
function reveal(button) {
  if (revealed === button) return
  revealed?.removeAttribute('data-reveal')
  revealed?.removeAttribute('data-float')
  revealed = button
  if (!button) return
  button.setAttribute('data-reveal', '')
  const title = button.querySelector('.title')
  if (title.scrollWidth > title.clientWidth) positionHint(button)
}

// Keep a long title readable without increasing the row height.
function positionHint(button) {
  const space = button.getBoundingClientRect().top - rows.getBoundingClientRect().top
  button.dataset.float = space >= 29 ? 'above' : 'below'
}
rows.addEventListener('scroll', () => {
  if (revealed?.hasAttribute('data-float')) positionHint(revealed)
})

function sessionItem([title, age, harness, link]) {
  const item = document.createElement('li')
  const button = document.createElement('button')
  button.type = 'button'
  button.className = 'session'
  button.innerHTML = '<span class="title"></span><small class="age"></small><small class="meta"></small>'
  button.querySelector('.title').textContent = title
  button.querySelector('.age').textContent = age
  button.querySelector('.meta').textContent = harness + ' · ' + link
  button.setAttribute('aria-label', [title, age, harness, link.startsWith('#') ? 'Issue ' + link : '任务 ' + link].join('，'))
  button.onpointerenter = button.onpointermove = () => reveal(button)
  button.onfocus = () => { if (button.matches(':focus-visible')) reveal(button) }
  button.onblur = button.onpointerleave = () => { if (revealed === button) reveal(null) }
  button.onclick = () => {
    rows.querySelector('.session[aria-current]')?.removeAttribute('aria-current')
    button.setAttribute('aria-current', 'true')
  }
  item.append(button)
  return item
}

function showMaterials(id, button) {
  const project = projects.find(item => item.id === id)
  dialog.querySelector('h2').textContent = [project.scope,project.title].filter(Boolean).join(' / ')
  dialog.querySelector('ul').replaceChildren(...items(project.files))
  // Native dialog restores its opener synchronously. A later close event
  // must never reclaim focus after the user has already pressed Tab.
  button.focus({preventScroll:true})
  dialog.showModal()
}
dialog.querySelector('button').onclick = () => dialog.close()

for (const project of projects) {
  const sessions = document.createElement('ul')
  sessions.id = 'sessions-' + project.id
  sessions.setAttribute('aria-label', [project.scope,project.title,'会话'].filter(Boolean).join(' / '))
  sessions.hidden = !project.expanded
  sessions.append(...project.sessions.map(sessionItem))
  const row = api.create({
    ...project, controls:sessions.id, density:density.value,
    onToggle(open, id, button) {
      button.setAttribute('aria-expanded', String(open))
      reveal(null)
      sessions.hidden = !open
      if (open) {
        const fits = row.offsetHeight + sessions.offsetHeight + 2 <= rows.clientHeight
        const target = fits ? sessions : sessions.firstElementChild
        target.scrollIntoView({block:'nearest'})
      }
    },
    onMaterials:showMaterials
  })
  rows.append(row, sessions)
}
density.onchange = () => {
  for (const row of rows.querySelectorAll('.work-project')) row.dataset.density = density.value
}

rows.querySelector('.session').setAttribute('aria-current','true')
