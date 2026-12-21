const test = require('node:test')
const assert = require('node:assert/strict')
const { locate, excerpt, find } = require('./model.js')

test('同名目标并列，按项目或任务纠正', () => {
  assert.deepEqual(find('前端'), ['work', 'atlas'])
  assert.deepEqual(find('前端', 'Atlas'), ['atlas'])
  assert.deepEqual(find('wk-42'), ['work'])
  assert.deepEqual(find('不存在'), [])
})

test('引用只含选中的原句和来源，旧版保留身份', () => {
  const b = excerpt('late', 0)
  assert.deepEqual(Object.keys(b).sort(), ['id','position','source','text','version'])
  assert.equal(b.version, 'B')
  assert.match(b.source, /Work.*WK-42/)
  assert.ok(!b.text.includes('C 版'))
  assert.notEqual(b.id, excerpt('work', 0).id)
  assert.throws(() => excerpt('work', 9))
})

test('新位置必须唯一且非空，拒绝猜测', () => {
  assert.deepEqual(locate('新段\n如果两个会话', '两个会话'), [5,9])
  for (const word of ['', ' ', '旧', '会', '会会']) assert.equal(locate('会会会', word), null)
})
