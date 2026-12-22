'use strict'
const $ = id => document.getElementById(id)

// A local slice of P0-D workspace 876a6e3. All projects, issues and conversations are synthetic.
const paths = {
  paper:'M4 4h13v15a2 2 0 0 0 2 2H6a2 2 0 0 1-2-2z M17 8h4v11a2 2 0 0 1-2 2M8 9h5M8 13h5M8 17h3',
  chat:'M5 4h14a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H9l-6 3V6a2 2 0 0 1 2-2Z',
  tasks:'M3 6l2 2 4-5m3 3h9M3 14l2 2 4-5m3 3h9M12 20h9',
  tray:'M5 4h14l3 10v5a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1v-5zM2 14h6l2 3h4l2-3h6',
  left:'M15 5l-7 7 7 7', right:'M9 5l7 7-7 7'
}
for (const mark of document.querySelectorAll('[data-icon]')) {
  mark.innerHTML = '<svg class="ic" viewBox="0 0 24 24" aria-hidden="true"><path d="' + paths[mark.dataset.icon] + '"/></svg>'
}

function drawBrief() {
  const x = i => 44 + 124 * i
  const y = v => 184 - 1.64 * v
  const grid = [0,25,50,75,100].map(v =>
    `<text x="28" y="${y(v)+4}" text-anchor="end">${v}</text><path d="M44 ${y(v)}H550" stroke="#dfe5e1" stroke-dasharray="3 4"/>`)
  const labels = ['当天','第 1 天','第 3 天','第 5 天','第 7 天'].map((label,i) =>
    `<text x="${x(i)}" y="208" text-anchor="middle">${label}</text>`)
  const lines = [[91,84,77,72,69],[94,76,62,54,48]].map((values,n) => {
    const color = n ? '#a58c68' : '#177563'
    const points = values.map((v,i) => x(i)+','+y(v)).join(' ')
    const dots = values.map((v,i) =>
      `<circle cx="${x(i)}" cy="${y(v)}" r="3.7" fill="#fff" stroke="${color}" stroke-width="2"/>`)
    return `<polyline points="${points}" fill="none" stroke="${color}" stroke-width="2.7"/>` +
      dots.join('') + `<text x="554" y="${y(values.at(-1))+5}" fill="${color}">${values.at(-1)}%</text>`
  })
  $('chart').innerHTML = [...grid,...labels,...lines].join('')
}
drawBrief()

const row = $('task46')
const result = $('result')
let timer
let ready = false

// Monochrome shorthand for the two simulated clients. Keep the icon hit area
// in place when the project label changes to a progress or review prompt.
const clientMarks = {
  Codex: '<path d="M5 17a4.8 4.8 0 0 1-.3-9.2A7 7 0 0 1 18 7a5.2 5.2 0 0 1 .7 10.3H5Z" fill="none" stroke="currentColor" stroke-linejoin="round" stroke-width="1.9"/><path d="m8 9 2.6 2.5L8 14m5-.1h3" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/>',
  OpenCode: '<path fill="currentColor" fill-rule="evenodd" d="M3 2h18v20H3zm4 4v12h10V6z"/><path fill="currentColor" opacity=".5" d="M7 10h7v8H7z"/>'
}
const entries = [...document.querySelectorAll('#rows .entry')]
for (const item of entries) {
  const label = document.createElement('span')
  label.className = 'change'
  const hint = item.querySelector('.hint')
  hint.replaceWith(label)
  for (const name of item.dataset.clients.split(' ')) {
    const icon = document.createElement('span')
    icon.className = 'harness'
    icon.setAttribute('role', 'img')
    icon.setAttribute('aria-label',name)
    icon.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true">' + clientMarks[name] + '</svg>'
    label.append(icon)
  }
  const slot = document.createElement('span')
  slot.className = 'slot'
  const project = document.createElement('small')
  project.className = 'project'
  const issue = document.createElement('small')
  issue.className = 'issue'
  issue.textContent = item.dataset.issue ? '#' + item.dataset.issue : ''
  slot.append(project,hint)
  label.append(issue)
  label.append(slot)
}

function refreshScope() {
  const scope = $('scope').value
  let count = 0
  for (const item of entries) {
    const {project,clients,issue} = item.dataset
    item.hidden = scope !== 'all' && (project || 'none') !== scope
    item.querySelector('.project').textContent = scope === 'all' ? project || '' : ''
    const waiting = item.querySelector('.state') !== null
    if (waiting && !item.hidden) count++
    const status = waiting ? '待验收' : '进行中'
    item.firstElementChild.title = status
    item.setAttribute('aria-label', [item.querySelector('strong').textContent, status,
      project, clients, issue && '工单 #' + issue, item.querySelector('.hint').textContent].filter(Boolean).join('，'))
  }
  $('parent').hidden = $('task42').hidden
  $('count').textContent = count
  $('simulate').parentElement.hidden = row.hidden
}
$('scope').onchange = () => {
  closeChildren(false)
  refreshScope()
}
$('metadata').onchange = () => {
  document.body.dataset.text = $('metadata').value
}

function update(delivered) {
  clearTimeout(timer)
  ready = delivered
  // Update the existing elements. Delivery must never replace a focused row or change its slot.
  row.classList.toggle('ready', ready)
  $('signal').className = ready ? 'state' : 'running'
  $('signal').textContent = ready ? '•' : ''
  $('hint').textContent = ready ? '320 px 按钮可见吗？' : '正检查滚动和按钮'
  refreshScope()
  $('simulate').textContent = ready ? '重新演示' : '模拟交付'
  if (current === row) renderDetail(row)
  if (!ready) {
    setExpanded(false)
    setWidth(320)
    timer = setTimeout(() => update(true), 4200)
  }
}

$('simulate').onclick = () => update(!ready)
// A mouse press or switching tasks can clear a selection in the reading pane.
let passage
function rememberPassage() {
  const { anchorNode, anchorOffset, focusNode, focusOffset, isCollapsed } = getSelection()
  passage = !isCollapsed && $('brief').contains(anchorNode) && $('brief').contains(focusNode)
    ? [anchorNode, anchorOffset, focusNode, focusOffset] : null
}
// Tab can collapse the range before the row receives focus.
$('brief').onkeydown = event => {
  if (event.key === 'Tab') rememberPassage()
}
// Keep navigation within the list independent of the item in the reading pane.
const children = $('children')
const toggle = $('childrenToggle')
const rows = $('rows')
const wide = matchMedia('(min-width: 960px)')
const narrow = matchMedia('(max-width: 740px)')
const subtasks = [
  ['核对中文候选词上屏','进行中','候选词确认时，回车只用于上屏。正在复核事件顺序。',129],
  ['比较发送与换行方案','进行中','C 版已有两份相反建议，最终选择留在父任务。'],
  ['复测组合结束后的回车','未知','尚未收到 C 版测试结果。B 版迟到的测试只留在 B 版。',130],
  ['检查英文直输','已完成','直接输入时的回车路径已记录。'],
  ['核对 Shift + Enter','已完成','已记录换行行为。'],
  ['检查多行粘贴','已完成','已核对粘贴多行文本时不会触发提交。'],
  ['整理键盘操作说明','进行中','等回车方案确定后再补齐操作说明。'],
  ['汇总复现步骤','已完成','已记录输入、选词、确认上屏和再次回车四步。',134]
]
const details = new Map()
function makeItem(container, id, title, subtitle, detail) {
  const button = document.createElement('button')
  button.id = id
  button.innerHTML = '<span></span><small></small>'
  button.firstChild.textContent = title
  button.lastChild.textContent = subtitle
  if (detail.issue) {
    const reference = document.createElement('small')
    reference.className = 'issue'
    reference.textContent = '#' + detail.issue
    button.lastChild.before(reference)
    button.setAttribute('aria-label',[title,subtitle,'工单 '+reference.textContent].join('，'))
  }
  $(container).append(button)
  details.set(button,{title,...detail})
  button.onclick = () => selectItem(button)
}
subtasks.forEach(([title,status,text,issue],i) => {
  makeItem('subrows','sub'+i,title,status,{version:'WK-42 / 分任务 '+(i+1)+' · '+status,text,issue})
})
makeItem('chats','chat1','中文输入法排查','Work · Codex',{
  version:'会话节选 · Codex',text:'帮我看下中文输入法回车误发，只查原因，先别改。', related:true
})
makeItem('chats','chat2','隔多久再测一次？','论文阅读 · Codex',{
  version:'会话节选 · Codex',text:'把当天和第七天的测验分开看。两组的复习总时长一样吗？'
})

let current
let anchor
function renderDetail(item) {
  const detail = details.get(item)
  const child = $('subrows').contains(item)
  const issue = detail?.issue || item.dataset.issue
  const repo = item.dataset.project === 'Atlas' ? 'demo/atlas' : 'demo/work'
  const origin = [item.dataset.clients?.replace(' ',' · '), issue && '关联工单 '+repo+'#'+issue]
  const version = item === row ? 'Work / WK-46' + (ready ? ' · v2 · 待验收' : ' · 进行中')
    : item === $('task42') ? 'Work / WK-42 · C 版 · 待验收'
    : [item.dataset.project, '进行中'].filter(Boolean).join(' · ')
  $('version').textContent = detail?.version || version
  $('heading').textContent = detail?.title || item.querySelector('strong').textContent
  $('summary').textContent = detail?.text || ({
    task42:'候选词上屏后，再按回车是发送还是换行？C 版的两份建议分别倾向发送和换行，需要你选定默认行为。',
    task46:ready ? '窄窗下，长标题会挤掉操作按钮吗？' : '前端已检查布局，正在验证滚动。交付后可在这里试看。',
    study:'正在对比两组的样本量和延迟测验时间，核对是否可以直接比较。',
    search:'返回搜索页后，正在核对已选项目和时间范围是否保持不变。',
    weekend:'正在挑选与视觉注意力相关的文章，准备按预计阅读时间排列。'
  })[item.id]
  $('origin').textContent = origin.filter(Boolean).join('　')
  $('parentLink').hidden = !child && !detail?.related
  $('parentLink').textContent = child ? '父任务 · 确定输入框的回车行为' : '关联任务 · 确定输入框的回车行为'
  $('delivery').hidden = item !== row || !ready
  fit()
}
function selectItem(item, source = item) {
  current?.removeAttribute('aria-current')
  current = item
  current.setAttribute('aria-current','true')
  anchor = source
  result.hidden = false
  $('brief').inert = true
  $('rail').inert = narrow.matches
  renderDetail(item)
  result.scrollTop = 0
  $('back').focus({preventScroll:true})
}
function returnToRow() {
  result.hidden = true
  $('brief').inert = false
  $('rail').inert = false
  current.removeAttribute('aria-current')
  current = null
  const target = [anchor, toggle, $('up'), $('scope'), $('sessionTab')]
    .find(control => control.getClientRects().length)
  target.focus({preventScroll:true})
  if (passage) getSelection().setBaseAndExtent(...passage)
}
$('rail').onpointerdown = () => { if (!current && !getSelection().isCollapsed) rememberPassage() }
$('brief').onpointerdown = () => { passage = null }
for (const item of entries) item.onclick = () => selectItem(item)
$('parentLink').onclick = () => selectItem($('task42'),anchor)
$('back').onclick = returnToRow
narrow.onchange = () => { $('rail').inert = narrow.matches && !!current }

let savedScroll
function closeChildren(restore = true) {
  if (children.hidden) return
  children.hidden = true
  $('rail').after(children)
  toggle.setAttribute('aria-expanded','false')
  $('tasks').classList.remove('drilled')
  document.body.removeAttribute('data-mode')
  rows.scrollTop = savedScroll
  if (restore) toggle.focus({preventScroll:true})
}
function showChildren(focus = true) {
  const layout = $('layout').value
  const mode = layout === 'side' && !wide.matches ? 'drill' : layout
  if (children.hidden) savedScroll = rows.scrollTop
  const leavingInline = document.body.dataset.mode === 'inline' && mode !== 'inline'
  const previous = document.activeElement
  document.body.dataset.mode = mode
  $('tasks').classList.toggle('drilled',mode === 'drill')
  if (mode === 'inline') $('parent').after(children)
  else if (mode === 'drill') $('tasks').append(children)
  else $('rail').after(children)
  if (leavingInline && mode === 'side') rows.scrollTop = savedScroll
  toggle.setAttribute('aria-expanded','true')
  children.hidden = false
  $('subcount').textContent = mode !== layout ? '窄窗 · 8 项分任务' : '8 项分任务'
  $('more').hidden = mode !== 'inline'
  $('subrows').classList.toggle('short',mode === 'inline')
  $('subrows').scrollTop = 0
  if (mode === 'inline') rows.scrollTop = 0
  if (focus) {
    const start = mode === 'inline' ? $('sub0') : $('up')
    start.focus({preventScroll:true})
  } else if (children.contains(previous)) {
    if (previous.id === 'more' || previous.id === 'up' && mode === 'inline') $('sub0').focus()
    else previous.focus()
  }
}
toggle.onclick = () => children.hidden ? showChildren() : closeChildren()
$('up').onclick = () => closeChildren()
$('more').onclick = () => {
  $('subrows').classList.remove('short')
  $('more').hidden = true
  $('sub3').focus()
}
$('layout').onchange = () => {
  if (!$('task42').hidden && !$('tasks').hidden) showChildren(false)
}
wide.onchange = () => { if (!children.hidden && $('layout').value === 'side') showChildren(false) }

const tabs = [$('sessionTab'),$('taskTab')]
let taskScroll = 0
function switchTab(tab) {
  if (tab.getAttribute('aria-selected') === 'true') return
  if (tab === $('sessionTab')) {
    closeChildren(false)
    taskScroll = rows.scrollTop
  }
  for (const button of tabs) {
    const selected = button === tab
    button.setAttribute('aria-selected',selected)
    button.tabIndex = selected ? 0 : -1
    $(button.getAttribute('aria-controls')).hidden = !selected
  }
  if (tab === $('taskTab')) rows.scrollTop = taskScroll
  tab.focus()
}
for (const [index,tab] of tabs.entries()) {
  tab.onclick = () => switchTab(tab)
  tab.onkeydown = event => {
    if (!['ArrowLeft','ArrowRight','Home','End'].includes(event.key)) return
    event.preventDefault()
    switchTab(tabs[({Home:0,End:1})[event.key] ?? 1-index])
  }
}
document.addEventListener('keydown',event => {
  if (event.key !== 'Escape' || event.isComposing) return
  if (!children.hidden && (children.contains(event.target) || event.target === toggle || !current)) closeChildren()
  else if (current) returnToRow()
})

// Keep the preview at its stated CSS width, including on a device narrower than the sample.
function fit() {
  const sample = $('sample')
  if (!sample.offsetWidth) return
  const scale = Math.min(1, $('frame').clientWidth / sample.offsetWidth)
  sample.style.transform = 'scale(' + scale + ')'
  $('frame').style.height = sample.offsetHeight * scale + 'px'
  $('scale').textContent = scale < 1 ? '缩放至 ' + Math.round(100 * scale) + '%' : '实际大小'
}
function setWidth(width) {
  for (const size of [320,390]) $('size' + size).setAttribute('aria-pressed',size === width)
  $('sample').style.width = width + 'px'
  fit()
}
function setExpanded(expanded) {
  $('expand').setAttribute('aria-expanded',expanded)
  $('expand').textContent = expanded ? '收起' : '展开'
  $('longName').classList.toggle('clip',!expanded)
  fit()
}
for (const size of [320,390]) $('size' + size).onclick = () => setWidth(size)
$('expand').onclick = () => setExpanded($('expand').getAttribute('aria-expanded') !== 'true')
const observer = new ResizeObserver(fit)
observer.observe($('sample'))
observer.observe($('frame'))
update(false)
