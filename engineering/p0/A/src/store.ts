import { DatabaseSync } from 'node:sqlite'
import type { Change, Delivery, Reply } from './contract'

function valid(input: unknown): input is Change {
  if (!input || typeof input !== 'object' || Array.isArray(input)) return false
  const { draft, revision } = input as Partial<Change>
  return Object.keys(input).length === 2 && Object.hasOwn(input, 'draft') &&
    Object.hasOwn(input, 'revision') && typeof draft === 'string' && draft.length <= 4096 &&
    !draft.includes('\0') && draft.isWellFormed() &&
    typeof revision === 'number' && Number.isSafeInteger(revision) && revision >= 0
}

export function openStore(filename: string, schema: string) {
  const db = new DatabaseSync(filename)
  try {
    const version = db.prepare('PRAGMA user_version').get()?.user_version
    if (version === 0) {
      if (db.prepare('SELECT 1 FROM sqlite_schema LIMIT 1').get()) {
        throw new Error('Unknown unversioned database')
      }
      db.exec(`BEGIN IMMEDIATE;\n${schema}\nCOMMIT;`)
    } else if (version !== 1) {
      throw new Error('Unsupported draft database version')
    }
    const select = db.prepare('SELECT title, version, draft, revision FROM delivery WHERE id = 1')
    const update = db.prepare(`UPDATE delivery SET draft = ?, revision = revision + 1
      WHERE id = 1 AND revision = ? RETURNING revision`)
    return {
      read(): Reply<Delivery> {
        const row = select.get()
        if (!row) return { error: 'storage' }
        return { value: row as Delivery }
      },
      save(input: unknown): Reply<number> {
        if (!valid(input)) return { error: 'invalid' }
        const row = update.get(input.draft, input.revision)
        return row ? { value: Number(row.revision) } : { error: 'stale' }
      },
      close: () => db.close()
    }
  } catch (error) {
    db.close()
    throw error
  }
}
