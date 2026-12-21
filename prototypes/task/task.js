class Study {
  constructor(quote) { this.quote = quote }

  answer = ''
  question = ''
  proposal = null
  task = null

  ask(text) {
    const request = text.trim()
    if (!request || this.proposal) return
    if (/明天|稍后|交还|下周|以后给|回头|找反方/.test(request)) {
      if (this.task) return
      this.proposal = {
        original: request, goal: request === '帮我找反方研究，明天给我对照' ? '找出不支持选中观点的研究' : request,
        delivery: request.includes('明天') ? '明天交还正反观点对照，列出研究条件' : '',
        quote: this.quote
      }
    } else {
      this.question = request
      this.answer = /什么|回忆|阅读|解释|意思|为什么/.test(request)
        ? '合上书，试着说出刚读的内容，就是主动回忆。文中认为，这样比再读一遍更容易在几天后想起来。'
        : '这个模拟只回答文中关于主动回忆的问题。可以试试「这是什么意思？」'
    }
  }

  cancel() { this.proposal = null }

  confirm(candidate) {
    if (!candidate || candidate !== this.proposal || this.task) return
    if (!candidate.goal.trim() || !candidate.delivery.trim()) throw Error('请补全目标和交还条件。')
    this.task = { ...candidate, accepted: false }
    this.cancel()
  }
}

class Review {
  version = 'C'
  deferred = false
  investigation = '未知'
  tests = new Map()
  reports = [
    { version: 'C', author: '前端', via: 'Codex', advice: '回车发送', time: '09:12',
      reason: '短消息可以直接发出，换行用 Shift + 回车。',
      evidence: '单行试用记录 · 输入「收到」后按回车，消息发出。中文选词过程未覆盖。' },
    { version: 'C', author: '交互验证', via: 'OpenCode', advice: '回车换行', time: '09:18',
      reason: '写长段落时避免误发，发送用 ⌘ / Ctrl + 回车。',
      evidence: '多行试用记录 · 写完第一段按回车，草稿提前发出。建议保留换行，再显式发送。' }
  ]

  defer() { this.deferred = true }

  sendBack(version, index, note) {
    const report = this.reports[index]
    if (version !== this.version || report?.version !== version || report.feedback) throw Error('请重新核对版本和报告。')
    if (!note.trim()) throw Error('写下需要对方补充的内容。')
    report.feedback = note.trim()
    this.deferred = false
  }

  receive({ version, result }) { this.tests.set(version, result) }
}

if (typeof module !== 'undefined') module.exports = { Study, Review }
