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

export function openStore(filename: string) {
  const db = new DatabaseSync(filename)
  try {
    const version = db.prepare('PRAGMA user_version').get()?.user_version
    if (version === 0) {
      if (db.prepare('SELECT 1 FROM sqlite_schema LIMIT 1').get()) {
        throw new Error('Unknown unversioned database')
      }
      db.exec(`BEGIN IMMEDIATE;
        CREATE TABLE delivery (
          id INTEGER PRIMARY KEY CHECK(id = 1), title TEXT NOT NULL, version TEXT NOT NULL,
          draft TEXT NOT NULL, revision INTEGER NOT NULL CHECK(revision >= 0)
        ) STRICT;
        INSERT INTO delivery VALUES (1, '输入框的回车行为', 'C', '', 0);
        PRAGMA user_version = 1;
        COMMIT;`)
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
