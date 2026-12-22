'use strict'
// Synthetic session labels for the ProjectRow sample, independent of D3.
// A task key and a repository-scoped issue are different references.
// Keep the repository on the issue itself, independent of the display group.
const task = key => ({kind:'task', key})
const issue = (repo, number) => ({kind:'issue', repo, number})
const projects = [
  {id:'work', location:'仓库 work · 主工作树', title:'Work', expanded:true, hint:'架构与交互',
    sessions:[
      ['架构草稿','刚刚','Codex',task('WK-40'),0],
      ['输入框的回车行为','8 分钟','Codex',task('WK-42'),1],
      ['验证中文输入法','26 分钟','OpenCode',issue('work', 128),1]
    ], files:['架构草稿 v1','WK-42 · 输入框 C 版']},
  {id:'work-ui', location:'仓库 work · 目录 frontend/', title:'前端', scope:'Work', hint:'输入框',
    sessions:[
      ['输入框 C 版的两份意见','1 小时','OpenCode',task('WK-42'),0],
      ['核对迟到的测试报告','昨天','Codex',issue('work', 129),1]
    ], files:['WK-42 · 输入框 C 版','B 版自动测试 · 迟到报告']},
  {id:'atlas-ui', location:'独立仓库 atlas-web', title:'前端', scope:'Atlas', hint:'搜索页',
    sessions:[
      ['搜索建议','2 小时','Codex',task('AT-18'),0],
      ['键盘选择搜索结果','昨天','OpenCode',issue('atlas-web', 37),1]
    ], files:['AT-18 · 搜索页 A 版','最近使用的搜索条件']},
  {id:'reading', location:'本地资料夹 · 未关联仓库', title:'论文阅读', expanded:true, hint:'记忆与学习',
    sessions:[
      ['默写和重读的区别','昨天','Codex',task('RD-16'),0],
      ['延迟测试的条件','3 天','OpenCode',task('RD-17'),1]
    ], files:['提取与记忆 · 第 3 段','理解先于回忆 · 第 5 段']},
  {id:'long', location:'仓库 research · 工作树 notes', title:'多会话协作中的上下文切换与长期工作记录研究', hint:'研究笔记',
    sessions:[
      ['切换之后回到哪里','上周','Codex',task('UX-10'),0],
      ['如何找回昨天的选句','上周','OpenCode',issue('research', 61),1]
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
    details.querySelector('.material').textContent = '材料 · ' + button.dataset.material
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

const footer = document.querySelector('footer')
const archived = []
function updateUndo() {
  footer.hidden = !archived.length
  footer.querySelector('span').textContent = archived.length
    ? '已归档「' + archived.at(-1).item.querySelector('.title').textContent + '」' : ''
}
function archive(item) {
  reveal(null)
  const list = item.parentElement
  const siblings = [...list.querySelectorAll('li:not([hidden])')]
  const at = siblings.indexOf(item)
  const next = siblings[at+1] || siblings[at-1]
  item.hidden = true
  const button = item.querySelector('.session')
  archived.push({item, wasCurrent:button.hasAttribute('aria-current')})
  button.removeAttribute('aria-current')
  updateUndo()
  const target = next?.querySelector('.session') || list.previousElementSibling.querySelector('button')
  target.focus()
}
footer.querySelector('button').onclick = () => {
  const {item, wasCurrent} = archived.pop()
  item.hidden = false
  updateUndo()
  const list = item.parentElement
  if (list.hidden) list.previousElementSibling.querySelector('button').click()
  const button = item.querySelector('.session')
  if (wasCurrent && !rows.querySelector('[aria-current]')) button.setAttribute('aria-current','true')
  button.focus()
}

// Match the monochrome marks used in the TaskRow and SessionRow samples.
const marks = {
  Codex: '<path d="M5 17a4.8 4.8 0 0 1-.3-9.2A7 7 0 0 1 18 7a5.2 5.2 0 0 1 .7 10.3H5Z"/><path d="m8 9 2.6 2.5L8 14m5-.1h3"/>',
  OpenCode: '<path stroke="none" fill="currentColor" fill-rule="evenodd" d="M3 2h18v20H3zm4 4v12h10V6z"/><path stroke="none" fill="currentColor" opacity=".5" d="M7 10h7v8H7z"/>'
}

function sessionItem([title, age, harness, link, fileIndex], project) {
  const item = document.createElement('li')
  const button = document.createElement('button')
  button.type = 'button'
  button.className = 'session'
  button.innerHTML = '<svg class="harness" viewBox="0 0 24 24" role="img"></svg>' +
    '<span class="title"></span><small class="age"></small><small class="meta"></small>'
  const icon = button.querySelector('.harness')
  icon.innerHTML = marks[harness]
  icon.setAttribute('aria-label', harness)
  button.querySelector('.title').textContent = title
  button.querySelector('.age').textContent = age
  const meta = button.querySelector('.meta')
  meta.classList.add(link.kind)
  meta.textContent = link.kind === 'issue' ? 'Issue #' + link.number : '任务 ' + link.key
  button.dataset.link = link.kind === 'issue' ? 'Issue ' + link.repo + '#' + link.number : meta.textContent
  button.dataset.source = project.location
  button.dataset.material = project.files[fileIndex]
  button.setAttribute('aria-label', [title, age, harness, button.dataset.link].join('，'))
  const action = document.createElement('button')
  action.type = 'button'
  action.className = 'archive'
  action.setAttribute('aria-label', '归档，' + title)
  action.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="4" width="18" height="4" rx="1"/><path d="M5 8v10q0 2 2 2h10q2 0 2-2V8m-10 4h6"/></svg>'
  action.onclick = () => archive(item)
  item.onpointerenter = item.onpointermove = () => reveal(button)
  item.addEventListener('focusin', event => {
    if (event.target.matches(':focus-visible')) reveal(button)
  })
  const leave = event => {
    if (revealed === button && !item.contains(event.relatedTarget)) reveal(null)
  }
  item.addEventListener('focusout', leave)
  item.onpointerleave = leave
  button.onclick = () => {
    reveal(null)
    reveal(button)
    rows.querySelector('.session[aria-current]')?.removeAttribute('aria-current')
    button.setAttribute('aria-current', 'true')
  }
  item.append(button, action)
  return item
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

for (const project of projects) {
  const sessions = document.createElement('ul')
  sessions.id = 'sessions-' + project.id
  sessions.setAttribute('aria-label', [project.scope,project.title,'会话'].filter(Boolean).join(' / '))
  sessions.hidden = !project.expanded
  sessions.append(...project.sessions.map(data => sessionItem(data, project)))
  const row = api.create({
    ...project, controls:sessions.id, density:density.value,
    onToggle(open, id, button) {
      button.setAttribute('aria-expanded', String(open))
      reveal(null)
      sessions.hidden = !open
      if (open) {
        const fits = row.offsetHeight + sessions.offsetHeight + 2 <= rows.clientHeight
        const target = fits ? sessions : sessions.querySelector('li:not([hidden])') || row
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
