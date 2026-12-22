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
    `<text x="28" y="${y(v)+4}" text-anchor="end">${v}</text><path d="M44 ${y(v)}H550" stroke="#dfdfdf" stroke-dasharray="3 4"/>`)
  const labels = ['当天','第 1 天','第 3 天','第 5 天','第 7 天'].map((label,i) =>
    `<text x="${x(i)}" y="208" text-anchor="middle">${label}</text>`)
  const lines = [[91,84,77,72,69],[94,76,62,54,48]].map((values,n) => {
    const color = n ? '#888888' : '#303030'
    const points = values.map((v,i) => x(i)+','+y(v)).join(' ')
    const dots = values.map((v,i) =>
      `<circle cx="${x(i)}" cy="${y(v)}" r="3.7" fill="#fff" stroke="${color}" stroke-width="2"/>`)
    return `<polyline points="${points}" fill="none" stroke="${color}" stroke-width="2.7"/>` +
      dots.join('') + `<text x="554" y="${y(values.at(-1))+5}" fill="${color}">${values.at(-1)}%</text>`
  })
  $('chart').innerHTML = [...grid,...labels,...lines].join('')
}
drawBrief()

const taskRow = window.WorkTaskRow
const sheet = new CSSStyleSheet()
sheet.replaceSync(taskRow.css)
document.adoptedStyleSheets = [...document.adoptedStyleSheets,sheet]

const entries = [
  {id:'task42', title:'确定输入框的回车行为', project:'Work', clients:['Codex','OpenCode'], issue:'128', hint:'发送还是换行？', status:'待验收', lead:true},
  {id:'task46', title:'适配窄窗任务布局', project:'Work', clients:['OpenCode'], issue:'136'},
  {id:'study', title:'对照主动回忆研究', project:'论文阅读', clients:['Codex'], hint:'正在对比样本和延迟测验'},
  {id:'search', title:'保留搜索页筛选条件', project:'Atlas', clients:['OpenCode'], issue:'37', hint:'返回时还保留筛选吗？'},
  {id:'weekend', title:'整理周末阅读清单', clients:['Codex'], hint:'正在挑选注意力研究'}
].map(props => taskRow.create(props))
$('parent').prepend(entries[0])
$('task42').querySelector('strong').id = 'parentTitle'
$('rows').append(...entries.slice(1))
const row = $('task46')
const result = $('result')
let timer
let ready = false

function refreshScope() {
  const scope = $('scope').value
  let count = 0
  for (const item of entries) {
    const {project} = item.dataset
    item.hidden = archived.has(item) || (scope !== 'all' && (project || 'none') !== scope)
    lineOf(item).hidden = item.hidden
    taskRow.update(item,{hideProject:scope !== 'all'})
    if (!item.hidden && item.querySelector('.state')) count++
  }
  $('parent').hidden = $('task42').hidden
  const remaining = subitems.filter(item => !archived.has(item)).length
  for (const item of subitems) lineOf(item).hidden = archived.has(item)
  toggle.hidden = !remaining
  $('subCount').textContent = remaining+' 项'
  toggle.setAttribute('aria-label',remaining+' 项分任务')
  if (!remaining) closeChildren(false)
  $('count').textContent = count
  $('simulate').parentElement.hidden = row.hidden
}
$('scope').onchange = () => {
  closeChildren(false)
  refreshScope()
}
function update(delivered) {
  clearTimeout(timer)
  ready = delivered
  // Update the existing elements. Delivery must never replace a focused row or change its slot.
  taskRow.update(row,{
    status:ready ? '待验收' : '进行中',
    hint:ready ? '320 px 按钮可见吗？' : '正检查滚动和按钮'
  })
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
const narrow = matchMedia('(max-width: 740px)')
const subtasks = [
  ['核对中文候选词上屏','进行中','Codex','正在复核事件顺序','候选词确认时，回车只用于上屏。正在复核事件顺序。',{issue:'129'}],
  ['比较发送与换行方案','进行中','OpenCode','正在对照两份建议','C 版已有两份相反建议，最终选择留在父任务。'],
  ['复测组合结束后的回车','未知','Codex','未知 · 未收到 C 版','尚未收到 C 版测试结果。B 版迟到的测试只留在 B 版。',{issue:'130'}],
  ['检查英文直输','已完成','OpenCode','已记录回车路径','直接输入时的回车路径已记录。'],
  ['核对 Shift + Enter','已完成','Codex','已合并测试用例','已合并换行测试用例，未改动输入行为。',{merge:'133'}],
  ['检查多行粘贴','已完成','OpenCode','已排除误发','已核对粘贴多行文本时不会触发提交。'],
  ['整理键盘操作说明','进行中','Codex','等待确定默认行为','等回车方案确定后再补齐操作说明。'],
  ['汇总复现步骤','已完成','OpenCode','已记录四步操作','已记录输入、选词、确认上屏和再次回车四步。',{issue:'134'}]
]
const details = new Map()
const subitems = subtasks.map(([title,status,client,hint,text,ref],i) => {
  const button = taskRow.create({
    id:'sub'+i,title,status,clients:[client],hint,...ref
  })
  $('subrows').append(button)
  details.set(button,{title,version:'WK-42 / 分任务 '+(i+1)+' · '+status,text})
  button.onclick = () => selectItem(button)
  return button
})
const archived = new Set()
const priority = new Map()
let sequence = 0
const lineOf = item => item === entries[0] ? $('branch') : item.parentElement
function mountActions(item) {
  let line = item.parentElement
  if (line !== $('parent')) {
    line = document.createElement('div')
    item.replaceWith(line)
    line.append(item)
  }
  line.classList.add('task-line')
  line.append(taskRow.actions(item,{onPin:pinItem,onArchive:archiveItem}))
}
function placeItem(item) {
  const group = subitems.includes(item) ? subitems : entries
  const container = group === entries ? rows : $('subrows')
  const rank = entry => priority.get(entry) || 0
  const order = group.filter(entry => entry === item || lineOf(entry).parentElement === container)
    .sort((a,b) => rank(b) - rank(a))
  const next = order[order.indexOf(item)+1]
  container.insertBefore(lineOf(item),next ? lineOf(next) : null)
}
function pinItem(item,control) {
  const pinned = !priority.has(item)
  if (pinned) priority.set(item,++sequence)
  else priority.delete(item)
  control.setAttribute('aria-pressed',pinned)
  control.title = pinned ? '取消置顶' : '置顶'
  control.setAttribute('aria-label',control.title+' '+item.querySelector('strong').textContent)
  if (item.dataset.part !== 'child') placeItem(item)
  control.focus({preventScroll:true})
  control.scrollIntoView({block:'nearest'})
}
function refreshArchive() {
  const panel = $('archives')
  panel.hidden = archived.size === 0
  if (panel.hidden) panel.open = false
  $('archiveCount').textContent = '已归档 · '+archived.size
  $('restoreList').replaceChildren()
  for (const item of archived) {
    const restore = document.createElement('button')
    restore.textContent = '恢复 '+item.querySelector('strong').textContent
    restore.onclick = () => {
      archived.delete(item)
      refreshScope()
      refreshArchive()
      if (subitems.includes(item) && children.hidden && !$('branch').hidden) showChildren()
      const target = item.getClientRects().length ? item : $('scope')
      target.focus({preventScroll:true})
      target.scrollIntoView({block:'nearest'})
    }
    $('restoreList').prepend(restore)
  }
}
function archiveItem(item) {
  const group = item === entries[0]
  const affects = node => node && (node === item || (group && subitems.includes(node)))
  if (affects(current)) returnToRow()
  const lead = rows.querySelector('.entry[aria-current]')
  if (affects(lead)) taskRow.update(lead,{lead:false})
  if (group) closeChildren(false)
  archived.add(item)
  syncCurrentChild()
  refreshScope()
  refreshArchive()
  $('archiveCount').focus({preventScroll:true})
}
for (const item of [...entries,...subitems]) mountActions(item)

function makeChat(id,title,subtitle,detail) {
  const button = document.createElement('button')
  button.id = id
  button.innerHTML = '<span></span><small></small>'
  button.firstChild.textContent = title
  button.lastChild.textContent = subtitle
  $('chats').append(button)
  details.set(button,{title,...detail})
  button.onclick = () => selectItem(button)
}
makeChat('chat1','中文输入法排查','Work · Codex',{
  version:'会话节选 · Codex',text:'帮我看下中文输入法回车误发，只查原因，先别改。', related:true
})
makeChat('chat2','隔多久再测一次？','论文阅读 · Codex',{
  version:'会话节选 · Codex',text:'把当天和第七天的测验分开看。两组的复习总时长一样吗？'
})

let current
let anchor
function renderDetail(item) {
  const detail = details.get(item)
  const child = subitems.includes(item)
  const repo = item.dataset.project === 'Atlas' ? 'demo/atlas' : 'demo/work'
  const ref = item.querySelector('.github')?.cloneNode(true)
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
  $('origin').textContent = item.dataset.clients?.replace(' ',' · ') || ''
  if (ref) {
    ref.lastChild.textContent = ref.title+' '+repo+ref.textContent
    $('origin').append(ref)
  }
  $('parentLink').hidden = !child && !detail?.related
  $('parentLink').textContent = child ? '父任务 · 确定输入框的回车行为' : '关联任务 · 确定输入框的回车行为'
  $('delivery').hidden = item !== row || !ready
  fit()
}
function selectItem(item, source = item) {
  taskRow.dismiss()
  $('chats').querySelector('[aria-current]')?.removeAttribute('aria-current')
  // A task stays current when its detail closes or a conversation is previewed.
  if (item.classList.contains('entry')) {
    const previous = rows.querySelector('.entry[aria-current]')
    if (previous) taskRow.update(previous,{lead:false})
    taskRow.update(item,{lead:true})
    syncCurrentChild()
  } else {
    item.setAttribute('aria-current','true')
  }
  current = item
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
  if ($('chats').contains(current)) current.removeAttribute('aria-current')
  current = null
  const target = [anchor, toggle, $('scope'), $('sessionTab')]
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

// The current child is one real button in either location. The parent and
// its count remain separate targets, and the list keeps its original order.
function syncCurrentChild() {
  const pinned = $('branch').querySelector('[data-part=child]')
  const active = children.hidden && subitems.find(item => item.hasAttribute('aria-current'))
  if (pinned && pinned !== active) {
    placeItem(pinned)
    pinned.removeAttribute('data-part')
    pinned.removeAttribute('aria-describedby')
    $('task42').removeAttribute('data-part')
  }
  if (active && active !== pinned) {
    $('task42').dataset.part = 'parent'
    active.dataset.part = 'child'
    active.setAttribute('aria-describedby','parentTitle')
    $('parent').after(lineOf(active))
  }
}
let savedScroll
function setExpandedBranch(expanded) {
  taskRow.dismiss()
  children.hidden = !expanded
  toggle.setAttribute('aria-expanded',expanded)
  toggle.title = expanded ? '收起分任务' : '展开分任务'
  syncCurrentChild()
}
function closeChildren(restore = true) {
  if (children.hidden) return
  setExpandedBranch(false)
  rows.scrollTop = savedScroll
  if (restore) {
    if ($('branch').querySelector('[data-part=child]')) {
      $('branch').scrollIntoView({block:'nearest'})
    }
    toggle.focus({preventScroll:true})
  }
}
function showChildren() {
  savedScroll = rows.scrollTop
  setExpandedBranch(true)
  const selected = children.querySelector('[aria-current]')
  const target = selected || toggle
  target.focus({preventScroll:true})
  // Keep the first child clear of the sticky parent after a partial scroll.
  const first = selected || children.querySelector('.task-line:not([hidden]) .entry')
  first.scrollIntoView({block:'nearest'})
}
toggle.onclick = () => children.hidden ? showChildren() : closeChildren()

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
