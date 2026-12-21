const $ = id => document.getElementById(id)
const modal = document.querySelector('dialog')
const narrow = matchMedia('(max-width: 780px)')
const note = $('note')
const question = $('question')
const scenes = {
  project: {
    title: '架构草稿', origin: 'Work  /  设计笔记',
    intro: '把两份报告放在一起看。先弄清它们各自在回答什么，再决定哪些选择可以合在一起。',
    text: '如果两个会话都在等……', anchor: '两个会话',
    prompt: '昨天前端那个怎么样了？'
  },
  study: {
    title: '怎样才算学会？', origin: '无项目  /  阅读笔记',
    intro: '记得一个概念，和能在新问题里用上它，可能需要不同的练习。',
    text: '先试着回忆，还是先看一个例子？', anchor: '先试着回忆',
    prompt: '这是什么意思？'
  }
}
let scene, page, filter = '', composing = false
let picks = []
const isStudy = () => scene === scenes.study
const selection = el => [el.selectionStart, el.selectionEnd, el.selectionDirection]
const current = () => scene.versions[scene.index]

function remember() {
  Object.assign(current(), { text: note.value, range: selection(note), scroll: note.scrollTop })
  scene.prompt = question.value
  scene.promptRange = selection(question)
  scene.promptScroll = question.scrollTop
  scene.deskScroll = $('desk').scrollTop
}
function restore() {
  const v = current()
  if (note.value !== v.text) note.value = v.text
  if (question.value !== scene.prompt) question.value = scene.prompt
  note.setSelectionRange(...v.range)
  question.setSelectionRange(...scene.promptRange)
  scene.focus.focus({ preventScroll: true })
  note.scrollTop = v.scroll
  question.scrollTop = scene.promptScroll
  $('desk').scrollTop = scene.deskScroll
  $('version').textContent = '第 2 段  /  草稿 v' + (scene.index + 1) + ' · 可编辑'
  $('history').replaceChildren()
  if (scene.versions.length > 1) {
    const old = scene.index === 0
    $('history').append(action(old ? '有新版 · 重新定位' : '查看旧稿 v1', () => {
      remember()
      if (old) relocate()
      else { scene.index = 0; scene.focus = note; restore() }
    }))
  }
}

function action(label, fn, cls = '') {
  const b = document.createElement('button')
  b.textContent = label
  b.className = cls
  b.onclick = fn
  return b
}

function switchScene(name) {
  if (scene) remember()
  scene = scenes[name]
  if (!scene.versions) {
    const start = scene.text.indexOf(scene.anchor)
    Object.assign(scene, {
      versions: [{text: scene.text, range: [start, start + scene.anchor.length, 'backward'], scroll: 0}],
      index: 0, focus: note, deskScroll: 0, promptRange: [scene.prompt.length, scene.prompt.length],
      promptScroll: 0, refs: [], staged: []
    })
  }
  for (const id of ['project', 'study']) $(id).setAttribute('aria-pressed', name === id)
  for (const id of ['origin','title','intro']) $(id).textContent = scene[id]
  $('diagram').hidden = isStudy()
  $('reading').hidden = !isStudy()
  showPicker(!narrow.matches || isStudy())
  attachments()
  restore()
  go('list', narrow.matches && isStudy())
}

function showPicker(show) {
  $('picker').hidden = !show
  $('desk').inert = show && narrow.matches
  $('open').setAttribute('aria-expanded', show)
}
function openPicker() {
  showPicker(true)
  go('list')
}
function leave() {
  remember()
  if (scene.pending) return relocate()
  finishReturn()
}
function finishReturn() {
  showPicker(false)
  picks = scene.staged = [...scene.refs]
  restore()
}

function relocate() {
  const old = current()
  const [start, end, direction] = old.range
  const word = old.text.slice(start, end)
  const next = scene.versions[1]
  const range = locate(next.text, word)
  dialog('架构草稿已更新到 v2')
  $('body').innerHTML = '<p class="risk">段落已移动，尚未套用旧位置。</p><small>v1 · 原选区</small><blockquote></blockquote><small>v2 · 新稿</small><blockquote></blockquote><p></p>'
  const [from, to] = $('body').querySelectorAll('blockquote')
  from.textContent = word || '只有光标，没有选中文字'
  if (range) {
    const mark = document.createElement('mark')
    mark.textContent = word
    to.append(next.text.slice(0, range[0]), mark, next.text.slice(range[1]))
    to.scrollTop = mark.offsetTop - to.offsetTop - 36
  } else to.textContent = next.text
  $('body').lastChild.textContent = range ? '新版中只找到这一处。' : '无法唯一定位。可回旧稿，或从新版开头手动找回。'
  function choose(index) {
    modal.close()
    scene.pending = false
    scene.index = index
    if (index) {
      next.range = range ? [...range, direction] : [0, 0]
      next.scroll = 0
      scene.focus = note
    }
    finishReturn()
    if (index && range) {
      // Measure wrapped text in a temporary copy without modifying the live editor.
      const measure = note.cloneNode()
      measure.removeAttribute('id')
      measure.className = 'measure'
      measure.value = next.text.slice(0, range[1])
      note.after(measure)
      note.scrollTop = measure.scrollHeight - note.clientHeight
      measure.remove()
    }
  }
  $('actions').append(action('回旧稿 v1', () => choose(0)),
    action(range ? '定位到新版选句' : '从新版开头读', () => choose(1), 'primary'))
}

function attachments() {
  const count = scene.refs.length
  $('open').textContent = count ? '对话已引 ' + count + ' 句' : isStudy() ? '对照材料' : '查找材料'
  $('attachments').replaceChildren()
  if (scene.refs.length) {
    $('attachments').append(action('查看对话引用 · ' + scene.refs.length, () => {
      openPicker()
      preview()
    }))
    for (const ref of scene.refs) {
      const line = document.createElement('small')
      line.textContent = label(ref)
      $('attachments').append(line)
    }
  }
}

function material(key) {
  const m = materials[key]
  return '<section class="material"><small>' +
    (m.project ? m.project + ' / 前端 · ' + m.task : m.section) +
    '</small><h3>' + m.title + ' ' + m.version + ' 版</h3>' +
    (key === 'work' ? '<p>回车发送，还是换行？</p><p class="risk">C 版自动测试待核实 · 第三项调查失联</p><p class="extra">WK-43 等你确定回车行为。</p>' : '') +
    (key === 'late' ? '<p class="risk">只适用于 B 版。C 版仍待核实。</p>' : '') +
    '<div class="lines">' + m.lines.map(([by, text], index) =>
      '<button class="sentence" data-key="' + key + '" data-line="' + index + '"><small>' + by +
      '</small><span>' + text + '</span></button>').join('') + '</div></section>'
}

function syncPicks() {
  for (const b of document.querySelectorAll('.sentence')) {
    const ref = excerpt(b.dataset.key, Number(b.dataset.line))
    b.setAttribute('aria-pressed', picks.some(r => r.id === ref.id))
    b.setAttribute('aria-label', '引用' + label(ref) + '，' + ref.text)
  }
  const changed = picks.length !== scene.refs.length || picks.some((r,i) => r.id !== scene.refs[i]?.id)
  $('return').textContent = changed ? '取消并返回' : '回原处'
  const n = picks.length
  $('preview').disabled = !n && !scene.refs.length
  $('preview').textContent = n ? '预览引用 · ' + n : scene.refs.length ? '确认清空引用' : '预览引用'
}
function results() {
  const keys = find($('query').value, filter)
  $('content').innerHTML = '<p class="count" role="status">' +
    (keys.length ? keys.length + ' 份材料' + (keys.length > 1 ? ' · 两个项目都有“前端”' : '') : '没有匹配的材料') + '</p>'
  for (const key of keys) {
    const m = materials[key]
    const b = action('', () => go(key), 'result')
    b.id = key
    b.innerHTML = '<span class="doc" aria-hidden="true"></span><span><strong>' + m.project +
      ' / 前端</strong><span>' + m.title + ' ' + m.version + ' 版 · ' + m.task +
      '</span><small class="extra">' + (key === 'work' ? '回车行为待决定' : '搜索建议与键盘操作') +
      '</small></span><span aria-hidden="true">›</span>'
    $('content').append(b)
  }
  if (!keys.length) $('content').append(action('清空筛选', () => {
    $('query').value = ''
    setFilter('')
    $('query').focus()
  }))
  const hint = document.createElement('p')
  hint.className = 'full'
  hint.textContent = '只查找本页合成材料。选项目只会缩小结果范围。'
  $('content').append(hint)
}

function go(target, focus = true) {
  const previous = page
  page = target
  picks = scene.staged
  const list = page === 'list'
  $('back').hidden = list
  $('back').textContent = target === 'late' ? '‹ 回 C 版' : '‹ 结果'
  $('back').title = 'Esc 返回上一层'
  $('heading').textContent = list ? isStudy() ? '对照材料' : '查找材料' : page === 'late' ? '迟到报告' : '材料详情'
  $('permission').textContent = list && !isStudy() ? '筛选项目 · 目录未授权' : '点选原句引用 · 目录未授权'
  $('search').hidden = !list || isStudy()
  if (isStudy()) {
    $('content').innerHTML = '<p class="count">无项目 · 选择要对照的原句</p>' + material('paper') + material('blog') +
      '<p class="full">两份摘录独立保留来源与版本，未选的句子不会带入对话。</p>'
  } else if (list) results()
  else {
    $('content').innerHTML = material(page)
    if (page === 'work') {
      const late = action('查看 B 版迟到报告  ›', () => go('late'), 'report')
      late.id = 'report'
      $('content').querySelector('.risk').after(late)
      const details = document.createElement('details')
      details.innerHTML = '<summary>查看原话与调查记录</summary><p>“昨天前端那个怎么样了？”</p><p>原委托“帮我看下中文输入法回车误发，只查原因，先别改”。第三项调查已受理后失联，结果未知。</p>'
      details.open = $('density').value === '完整'
      $('content').append(details)
      if (scene.versions.length === 1) {
        const change = action('模拟原稿更新', () => {
          scene.versions.push({text: '补记：需要先核对版本。\n\n' + note.value})
          scene.pending = true
          change.textContent = '原稿已更新 · 回原处时定位'
          change.disabled = true
        }, 'simulate')
        change.id = 'change'
        $('content').append(change)
      } else if (scene.pending) $('content').insertAdjacentHTML('beforeend', '<p class="risk">原稿已更新 · 回原处时定位</p>')
    }
  }
  syncPicks()
  $('scroll').scrollTop = 0
  if (focus) {
    const source = list ? $(previous) : previous === 'late' ? $('report') : null
    const dest = source && $('content').contains(source) ? source :
      list && !isStudy() ? $('query') : $('heading')
    dest.focus()
  }
}
function setFilter(value) {
  filter = value
  for (const b of $('filters').children) b.setAttribute('aria-pressed', b.dataset.filter === filter)
  results()
}
function back() {
  const details = document.querySelector('details[open]')
  if (details && details.contains(document.activeElement)) {
    details.open = false
    details.querySelector('summary').focus()
    return
  }
  if (page === 'list') leave()
  else go(page === 'late' ? 'work' : 'list')
}

function dialog(title) {
  $('modalTitle').textContent = title
  $('body').replaceChildren()
  $('actions').replaceChildren()
  modal.showModal()
}
const label = ref => ref.source + ' ' + ref.version + ' 版 · ' + ref.position

function preview() {
  dialog('引用预览')
  function render(index) {
    $('body').innerHTML = '<p>' + (picks.length ? '仅带入以下 ' + picks.length + ' 句及出处。' : '没有选句，返回后对话将不含引用。') + ' 未发送。</p>'
    picks.forEach((ref, i) => {
      const item = document.createElement('section')
      item.className = 'quote'
      const remove = action('撤掉', () => {
        picks.splice(i, 1)
        syncPicks()
        render(i)
      })
      remove.setAttribute('aria-label', '撤掉 ' + label(ref))
      item.append(remove)
      const source = document.createElement('small')
      source.textContent = label(ref)
      const text = document.createElement('p')
      text.textContent = ref.text
      item.append(source, text)
      if (ref.version === 'B') item.insertAdjacentHTML('beforeend','<p class="risk">旧版依据，不能证明 C 版通过。</p>')
      $('body').append(item)
    })
    $('actions').replaceChildren(action('继续选句', () => modal.close()), action(
      picks.length ? '带回对话' : '不带引用返回', () => {
        scene.refs = [...picks]
        attachments()
        modal.close()
        leave()
      }, 'primary'))
    if (index !== undefined) {
      const buttons = $('body').querySelectorAll('.quote button')
      const next = buttons[index] || buttons[index - 1] || $('actions').firstChild
      next.focus()
    }
  }
  render()
}

$('content').onclick = e => {
  const button = e.target.closest('.sentence')
  if (!button) return
  const ref = excerpt(button.dataset.key, Number(button.dataset.line))
  const i = picks.findIndex(r => r.id === ref.id)
  if (i < 0) picks.push(ref)
  else picks.splice(i, 1)
  syncPicks()
}
$('close').onclick = () => modal.close()
$('preview').onclick = preview
$('open').onclick = openPicker
$('return').onclick = leave
$('back').onclick = back
$('query').value = '前端'
$('query').oninput = () => { if (!composing) results() }
$('clear').onclick = () => { $('query').value = ''; results(); $('query').focus() }
for (const button of $('filters').children) button.onclick = () => setFilter(button.dataset.filter)
for (const id of ['project','study']) $(id).onclick = () => { if (scene !== scenes[id]) switchScene(id) }
for (const el of [note,question]) el.onfocus = () => { scene.focus = el }
$('density').onchange = () => {
  document.body.dataset.density = $('density').value
  const details = document.querySelector('details')
  if (details) details.open = $('density').value === '完整'
}
document.addEventListener('compositionstart', () => { composing = true })
document.addEventListener('compositionend', e => {
  composing = false
  if (e.target === $('query')) results()
})
document.addEventListener('keydown', e => {
  if (composing || e.isComposing || e.keyCode === 229) {
    if (e.key === 'Escape' && modal.open) e.preventDefault()
    return
  }
  if (modal.open) return
  if (e.key === 'Escape' && !$('picker').hidden) {
    e.preventDefault()
    back()
  }
  if (e.target === $('query') && ['Enter','ArrowDown'].includes(e.key)) {
    e.preventDefault()
    document.querySelector('.result')?.focus()
  }
})
narrow.onchange = () => {
  const editing = $('desk').contains(document.activeElement)
  const show = !$('picker').hidden && !(narrow.matches && editing && !modal.open)
  showPicker(show)
  if (show && narrow.matches && !modal.open && !$('picker').contains(document.activeElement)) $('heading').focus()
}
switchScene('project')
