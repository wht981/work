import { runProbe } from './probe'
import { useLayoutEffect, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import type { Delivery } from './contract'
import './ui.css'

function Editor({ initial }: { initial: Delivery }) {
  const [saved, setSaved] = useState(initial)
  const [draft, setDraft] = useState(initial.draft)
  const [busy, setBusy] = useState(false)
  const [message, setMessage] = useState(initial.revision ? '已从本机恢复' : '仅保存在本机')
  const [proof, setProof] = useState('尝试改写只读的交付标题')
  const field = useRef<HTMLTextAreaElement>(null)
  const dirty = draft !== saved.draft

  useLayoutEffect(() => {
    field.current?.focus()
    field.current?.setSelectionRange(initial.draft.length, initial.draft.length)
    if (window.workMode) queueMicrotask(() => runProbe(initial))
  }, [initial])

  async function submit(probe: boolean) {
    if (busy || (!probe && !dirty)) return
    setBusy(true)
    const change = { draft, revision: saved.revision }
    const request = probe ? { ...change, title: '未经授权的新标题' } : change
    try {
      const reply = await window.work.save(request)
      if (probe) {
        const check = await window.work.read()
        setProof('error' in reply && reply.error === 'invalid' && 'value' in check &&
          check.value.title === saved.title && check.value.draft === saved.draft &&
          check.value.revision === saved.revision
          ? '主进程已拒绝修改标题，回读确认原记录未变。'
          : '未能确认拦截，请重开核对。')
      } else if ('value' in reply) {
        setSaved({ ...saved, ...change, revision: reply.value })
        setMessage('已保存到本机')
      } else {
        setMessage(reply.error === 'stale' ? '版本已变，请复制草稿后重开' : '保存失败，请保留文字并重试')
      }
    } catch {
      if (probe) setProof('主进程未响应，结果未知。')
      else setMessage('未收到保存回执，请复制草稿后重开')
    } finally {
      setBusy(false)
      field.current?.focus()
    }
  }

  return <>
    <header>
      <svg width="44" height="44" viewBox="0 0 44 44" aria-hidden="true">
        <rect width="44" height="44" rx="13" fill="#e1ebff"/>
        <path d="M11 15v14h22V15zM15 20h1m3 0h1m3 0h1m3 0h1M17 25h10"
          fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round"/>
      </svg>
      <div><small>本地交付　/　版本 {saved.version}</small><h1>{saved.title}</h1></div>
    </header>
    <p>候选词展开时，回车先确认选词。发送行为仍待验证。</p>
    <section>
      <label htmlFor="draft">架构草稿</label>
      <textarea id="draft" ref={field} value={draft} maxLength={4096} spellCheck={false}
        placeholder="如果两个会话都在等……" readOnly={busy}
        onChange={e => { setDraft(e.target.value); setMessage(e.target.value === saved.draft ? '没有新改动' : '尚未保存') }}
        onKeyDown={e => {
          if ((e.metaKey || e.ctrlKey) && e.key === 's' && !e.nativeEvent.isComposing) {
            e.preventDefault()
            void submit(false)
          }
        }}/>
      <div className="actions">
        <span role="status">{message}</span>
        <button disabled={busy || !dirty} onClick={() => submit(false)}>保存草稿 <kbd>⌘S</kbd></button>
      </div>
    </section>
    <footer>
      <button disabled={busy} onClick={() => submit(true)}>模拟非法写入</button>
      <span role="status">{proof}</span>
    </footer>
  </>
}

const root = createRoot(document.querySelector('main')!)
window.work.read().then(result => {
  if ('value' in result) root.render(<Editor initial={result.value}/>)
  else if (window.notifyTest) window.notifyTest('failed')
  else root.render(<p>无法读取本机记录。请退出后检查档案，原库不会被重建。</p>)
}).catch(() => root.render(<p>无法连接主进程，请重开窗口。</p>))
