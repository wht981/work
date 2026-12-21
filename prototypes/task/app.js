const $ = id => document.getElementById(id)
const review = new Review()
const study = new Study($('quote').textContent)
const card = $('card')
const body = $('body')
const actions = $('actions')
const sample = '帮我找反方研究，明天给我对照'
const notes = ['', '']
let learning = false
let returning = null
let composing = false
let questionDraft
let returnPoint

function editor() { return learning ? $('notes') : $('draft') }

function progress() {
  const waiting = review.reports.filter(report => !report.feedback)
  const status = review.deferred ? '暂缓，WK-43 等待'
    : waiting.length === 2 ? '两份意见等你判断'
    : waiting.length ? waiting[0].author + '等你判断' : '等两方补充'
  const next = study.task ? study.task.accepted ? '等研究助手交还' : '等研究助手接手'
    : study.proposal ? '继续修改提议' : '问问这段话'
  $('explain').textContent = study.task ? '查看学习任务 L-01' : study.proposal ? '继续修改提议' : '问选中句　「这是什么意思？」'
  $('progress').textContent = learning ? '学习摘录　' + next : 'WK-42　输入框 C · ' + status
}

function switchTo(value) {
  learning = value
  $('paper').hidden = value
  $('reading').hidden = !value
  $('work').setAttribute('aria-pressed', !value)
  $('learn').setAttribute('aria-pressed', value)
  progress()
  editor().focus({ preventScroll: true })
}

function selection(field) {
  return {
    start: field.selectionStart, end: field.selectionEnd, direction: field.selectionDirection,
    top: field.scrollTop, left: field.scrollLeft
  }
}

function focusEditor(field, point) {
  field.focus({preventScroll: true})
  if (point?.start == null) return
  field.setSelectionRange(point.start, point.end, point.direction)
  field.scrollTop = point.top
  field.scrollLeft = point.left
}

function rememberQuestion() {
  const field = $('ask')
  questionDraft = field.value ? { value: field.value, ...selection(field) } : undefined
}

function openCard() {
  const field = editor()
  returnPoint = { field, position: selection(field), y: $('scene').scrollTop }
  render()
  card.showModal()
  if (learning && $('ask')) focusEditor($('ask'), questionDraft)
}

function back() {
  if (returning !== null) {
    const id = 'back' + returning
    returning = null
    render()
    $(id).focus()
    return
  }
  if ($('ask')) rememberQuestion()
  card.close()
  const {field, position, y} = returnPoint
  focusEditor(field, position)
  $('scene').scrollTop = y
  // Deliver the stale fixture only after leaving the review. Never rerender the editor.
  if (!learning && !review.tests.has('B')) {
    review.receive({version: 'B', result: '通过'})
    $('late').classList.add('arrived')
    $('late').textContent = 'B 版通过 · C 版仍待核实 · 调查未知'
  }
}

function render() {
  body.replaceChildren()
  actions.replaceChildren()
  $('level').hidden = learning || returning !== null
  $('identity').textContent = learning ? '无项目 · 学习摘录' : 'WK-42 · Work / 输入框 C 版'
  if (learning) renderStudy()
  else if (returning !== null) renderFeedback()
  else renderReview()
  progress()
  body.scrollTop = 0
}

function renderReview() {
  const level = $('level').value
  const pending = review.reports.filter(report => !report.feedback).map(report => report.author)
  const wait = pending.length ? pending.join('和') + '在等你决定' : '等两方补充意见'
  body.innerHTML = `
    <h2>回车应该发送，还是换行？</h2>
    <p id="wait" role="status">${review.deferred ? '已暂缓。' : ''}${wait}。WK-43 的快捷键说明仍在等这个选择。</p>
    <div class="risks">
      <div>C 版测试${review.tests.get(review.version) || '待核实'}${review.tests.has('B') ? '　·　迟到的测试仅 B 版通过' : '，尚无报告'}</div>
      <div>输入法调查已受理后失联，结果${review.investigation}。</div>
    </div>
    <div class="comparison"></div>
    <details id="source" ${level === '完整' ? 'open' : ''}>
      <summary>原话与来源</summary>
      <p>原委托 · 昨天 · Work / 前端对话</p>
      <q>帮我看下中文输入法回车误发，只查原因，先别改。</q>
      <p>后续查询</p>
      <q>昨天前端那个怎么样了？</q>
      <p>只读试用 · 两份报告均针对 C 版。未验收，未授权修改或发布。</p>
    </details>`
  review.reports.forEach((report, index) => {
    const section = document.createElement('section')
    section.innerHTML = `
      <small>${report.author}　·　${report.version} 版</small>
      <h3>${report.advice}</h3>
      ${level === '精简' ? '' : '<p>' + report.reason + '</p>'}
      <details ${level === '完整' ? 'open' : ''}>
        <summary>试用依据</summary>
        <p>${report.time}　${report.via} / ${report.version} 版</p>
        <p>${report.evidence}</p>
      </details>
      ${report.feedback ? '<p class="receipt"></p>' : '<button id="back' + index + '">退回这份</button>'}`
    body.querySelector('.comparison').append(section)
    if (report.feedback) {
      section.querySelector('.receipt').textContent = '已退回 · 等补充。「' + report.feedback + '」'
    } else {
      const button = $('back' + index)
      button.setAttribute('aria-label', '退回' + report.author + '报告')
      button.onclick = () => {
        returning = index
        render()
        $('feedback').focus()
      }
    }
  })
  actions.innerHTML = '<button id="defer"></button><button class="primary" id="resume">回到草稿</button>'
  $('defer').textContent = review.deferred ? '恢复判断' : '暂缓判断'
  $('defer').onclick = () => {
    if (review.deferred) review.deferred = false
    else review.defer()
    render()
    $('defer').focus()
  }
  $('resume').onclick = back
}

function renderFeedback() {
  const index = returning
  const report = review.reports[index]
  body.innerHTML = `
    <h2>退回${report.author}的「${report.advice}」</h2>
    <p>仅退回 C 版这份意见。另一份保持原状，WK-43 继续等待。</p>
    <label for="feedback">需要补充什么？</label>
    <textarea id="feedback" rows="3" placeholder="例如，补一组中文选词的试用记录"></textarea>
    <p class="error" role="alert"></p>`
  $('feedback').value = notes[index]
  $('feedback').oninput = event => { notes[index] = event.target.value }
  actions.innerHTML = '<button id="cancel">取消</button><button class="primary" id="confirm">确认退回 · 模拟</button>'
  $('cancel').onclick = back
  $('confirm').onclick = () => {
    try { review.sendBack(report.version, index, notes[index]) }
    catch (error) { return invalid(error, 'feedback') }
    returning = null
    render()
    $('resume').focus()
    body.querySelectorAll('.comparison section')[index].querySelector('.receipt').scrollIntoView({block:'nearest'})
  }
}

function invalid(error, id) {
  body.querySelector('.error').textContent = error.message
  $(id).focus()
}

function renderStudy() {
  body.innerHTML = '<small>只引用选中句 · 第 3 段</small><blockquote></blockquote>'
  body.querySelector('blockquote').textContent = (study.task || study.proposal || study).quote
  if (study.answer) {
    const chat = document.createElement('div')
    chat.innerHTML = '<p class="question"></p><p class="reply"></p><small>当场回答 · 未创建任务</small>'
    chat.querySelector('.question').textContent = study.question
    chat.querySelector('.reply').textContent = study.answer
    if (study.proposal || study.task) {
      const previous = document.createElement('details')
      previous.innerHTML = '<summary>查看上一次问答</summary>'
      previous.append(chat)
      body.append(previous)
    } else body.append(chat)
  }
  if (study.proposal || study.task) return renderProposal()
  const example = study.answer ? sample : '这是什么意思？'
  actions.innerHTML = `<div class="composer">
    <button class="accent" id="example">试一句　${example}</button>
    <div><textarea id="ask" aria-label="问一句" rows="2" placeholder="想做点什么？"></textarea>
    <button id="send" class="primary">发送</button></div></div>`
  $('ask').value = questionDraft?.value ?? ''
  $('ask').onkeydown = event => {
    if (event.key === 'Enter' && !event.shiftKey && !composing && !event.isComposing && event.keyCode !== 229) {
      event.preventDefault()
      ask()
    }
  }
  $('send').onclick = () => ask()
  $('example').onclick = () => ask(example)
}

function ask(example) {
  const text = example ?? $('ask').value
  if (!text.trim() || composing) return
  if (example) rememberQuestion()
  else questionDraft = undefined
  study.ask(text)
  render()
  if ($('ask')) focusEditor($('ask'), questionDraft)
  else $('goal')?.focus()
}

function renderProposal() {
  const item = study.proposal || study.task
  const section = document.createElement('section')
  section.className = 'proposal'
  section.innerHTML = `
    <p class="question"></p>
    <h2></h2>
    <p id="state" role="status"></p>
    <small>模拟交接范围仅含选中句、目标与交还条件。</small>
    <label for="goal">目标</label><textarea id="goal" rows="2"></textarea>
    <label for="delivery">交还条件</label><textarea id="delivery" rows="2"></textarea>
    <p class="error" role="alert"></p>`
  body.append(section)
  section.querySelector('.question').textContent = item.original
  section.querySelector('h2').textContent = study.task ? '学习任务 L-01' : '任务提议 · 尚未创建'
  for (const key of ['goal','delivery']) {
    $(key).value = item[key]
    $(key).readOnly = !!study.task
    $(key).oninput = event => { item[key] = event.target.value }
  }
  if (study.task) {
    $('state').textContent = item.accepted ? '研究助手已接手，等它交还对照。' : '已创建，等研究助手确认接手。'
    actions.innerHTML = `${item.accepted ? '' : '<button id="accept">模拟接手</button>'}<button id="done" class="primary">返回摘录</button>`
    if ($('accept')) $('accept').onclick = () => {
      item.accepted = true
      render()
      $('done').focus()
    }
    $('done').onclick = back
  } else {
    $('state').textContent = '研究助手稍后交还。可直接修改。'
    actions.innerHTML = '<button id="cancel">取消提议</button><button id="confirm" class="primary">确认创建</button>'
    $('cancel').onclick = () => {
      questionDraft ??= { value: item.original }
      study.cancel()
      render()
      focusEditor($('ask'), questionDraft)
    }
    $('confirm').onclick = () => {
      try { study.confirm(item) }
      catch (error) { return invalid(error, item.goal.trim() ? 'delivery' : 'goal') }
      render()
      $('done').focus()
    }
  }
}

$('work').onclick = () => switchTo(false)
$('learn').onclick = () => switchTo(true)
$('dock').onclick = $('link').onclick = openCard
$('explain').onclick = () => {
  if (!study.proposal && !study.task) study.ask('这是什么意思？')
  openCard()
}
$('close').onclick = back
$('level').onchange = render
card.addEventListener('compositionstart', () => { composing = true })
card.addEventListener('compositionend', () => { composing = false })
card.addEventListener('cancel', event => {
  event.preventDefault()
  if (!composing) back()
})
card.addEventListener('keydown', event => {
  if (event.key === 'Escape' && (event.isComposing || composing || event.keyCode === 229)) event.preventDefault()
})
switchTo(false)
$('draft').setSelectionRange(2, 6, 'forward')
