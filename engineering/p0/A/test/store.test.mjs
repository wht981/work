import assert from 'node:assert/strict'
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import test from 'node:test'
import { openStore as open } from '../src/store.ts'

const schema = readFileSync(new URL('../src/schema.sql', import.meta.url), 'utf8')
const openStore = path => open(path, schema)

test('未知版本、无版本旧库、损坏副本都不重建，离线备份能重复恢复', t => {
  mkdirSync('.local', { recursive: true })
  const dir = mkdtempSync(resolve('.local/db-'))
  t.after(() => rmSync(dir, { recursive: true, force: true }))
  const path = resolve(dir, 'draft.sqlite')
  const backup = resolve(dir, 'backup.sqlite')
  for (const version of [0, 2]) {
    const other = new DatabaseSync(path)
    other.exec(`CREATE TABLE IF NOT EXISTS old_data(x); PRAGMA user_version = ${version}`)
    other.close()
    const original = readFileSync(path)
    assert.throws(() => openStore(path), /database/)
    assert.deepEqual(readFileSync(path), original)
  }
  rmSync(path)
  const store = openStore(path)
  try {
    assert.deepEqual(store.save({ draft: '如果两个会话都在等……', revision: 0 }), { value: 1 })
    for (const draft of ['a\0b', '\ud800']) {
      assert.deepEqual(store.save({ draft, revision: 1 }), { error: 'invalid' })
    }
  } finally { store.close() }
  copyFileSync(path, backup)
  writeFileSync(path, 'not a sqlite database')
  assert.throws(() => openStore(path), /not a database/)
  assert.equal(readFileSync(path, 'utf8'), 'not a sqlite database')
  for (let i = 0; i < 2; i++) {
    copyFileSync(backup, path)
    const restored = openStore(path)
    try {
      assert.equal(restored.read().value.draft, '如果两个会话都在等……')
      assert.deepEqual(restored.save({ draft: '', revision: 1 }), { value: 2 })
    } finally { restored.close() }
  }
})
