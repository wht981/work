'use strict'
const $ = id => document.getElementById(id)

// A local slice of P0-D workspace 876a6e3. The surrounding rows are reading context.
const paths = {
  paper:'M4 4h13v15a2 2 0 0 0 2 2H6a2 2 0 0 1-2-2z M17 8h4v11a2 2 0 0 1-2 2M8 9h5M8 13h5M8 17h3',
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

function update(delivered) {
  clearTimeout(timer)
  ready = delivered
  // Update the existing elements. Delivery must never replace a focused row or change its slot.
  row.classList.toggle('ready', ready)
  $('signal').className = ready ? 'state' : 'running'
  $('signal').textContent = ready ? '•' : ''
  $('count').textContent = ready ? '2' : '1'
  $('status').textContent = ready ? '待验收 · 前端' : '前端 · 进行中'
  $('hint').textContent = ready ? '320 像素宽时，按钮能看全吗？' : '正在检查滚动和按钮位置'
  $('simulate').textContent = ready ? '重新演示' : '模拟交付'
  $('version').textContent = ready ? 'Work / WK-46 · v2 · 待验收' : 'Work / WK-46 · 进行中'
  $('summary').textContent = ready ? '窄窗下，长标题会挤掉操作按钮吗？' : '前端已检查布局，正在验证滚动。交付后可在这里试看。'
  $('delivery').hidden = !ready
  if (!ready) {
    setExpanded(false)
    setWidth(320)
    timer = setTimeout(() => update(true), 4200)
  }
}

$('simulate').onclick = () => update(!ready)
// A mouse press or a dialog click can clear a selection in the reading pane.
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
row.onpointerdown = rememberPassage
row.onclick = () => result.showModal()
function returnToRow() {
  result.close()
  row.focus({preventScroll:true})
  if (passage) getSelection().setBaseAndExtent(...passage)
}
$('back').onclick = returnToRow
result.oncancel = event => {
  event.preventDefault()
  returnToRow()
}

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
