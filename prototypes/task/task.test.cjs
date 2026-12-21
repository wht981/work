const { test } = require('node:test')
const assert = require('node:assert/strict')
const { Study, Review } = require('./task.js')

test('当场回答、取消、过期确认与重复确认', () => {
  const study = new Study('学习选句')
  study.ask('这是什么意思？')
  assert.match(study.answer, /回忆/)
  assert.equal(study.proposal, null)
  assert.equal(study.task, null)
  const request = '帮我找反方研究，明天给我对照'
  study.ask(request)
  const old = study.proposal
  study.cancel()
  study.confirm(old)
  assert.equal(study.task, null)
  study.ask(request)
  const proposal = study.proposal
  study.confirm(old)
  assert.equal(study.task, null)
  proposal.goal = ' '
  assert.throws(() => study.confirm(proposal))
  proposal.goal = '只看短期效果'
  study.confirm(proposal)
  const first = study.task
  study.confirm(proposal)
  study.ask(request)
  assert.equal(study.proposal, null)
  assert.equal(study.task, first)
  assert.equal(first.quote, '学习选句')
  assert.equal(first.original, request)
  assert.equal(first.goal, '只看短期效果')
})

test('暂缓后仅退一份，旧版迟到和重复到达不改变 C', () => {
  const review = new Review()
  review.defer()
  assert.ok(review.deferred)
  assert.throws(() => review.sendBack('B', 0, '旧版'))
  assert.throws(() => review.sendBack('C', 0, '  '))
  review.sendBack('C', 0, '补多行例子')
  assert.throws(() => review.sendBack('C', 0, '覆盖'))
  assert.equal(review.deferred, false)
  for (let i = 0; i < 2; i++) review.receive({version:'B', result:'通过'})
  assert.equal(review.tests.get('B'), '通过')
  assert.equal(review.tests.has('C'), false)
  assert.equal(review.reports[0].feedback, '补多行例子')
  assert.equal(review.reports[1].feedback, undefined)
  assert.equal(review.investigation, '未知')
})
