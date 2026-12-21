import type { Delivery } from './contract'

const text = "如果两个会话都在等……\n先看 C 的回车验证 '？"

function check(ok: unknown) {
  if (!ok) throw new Error('Desktop check failed')
}

function waitFor(message: string) {
  return new Promise<void>(resolve => {
    const observer = new MutationObserver(() => {
      if (document.body.textContent?.includes(message)) {
        observer.disconnect()
        resolve()
      }
    })
    observer.observe(document.body, { subtree: true, childList: true, characterData: true })
  })
}

// Only enabled by the host in a fresh check-* profile. No desktop input.
export async function runProbe(initial: Delivery) {
  const report = window.notifyTest!
  try {
    const field = document.querySelector('textarea')!
    check(field.offsetWidth > 0 && field === document.activeElement)
    check(initial.version === 'C' && initial.title === '输入框的回车行为')
    const mode = window.workMode
    if (mode === 'bench') {
      check(field.value === text && initial.revision === 1)
      report('ready')
      setTimeout(() => report('done'), 5500)
      return
    }
    if (mode === 'save' || mode === 'locked') {
      const locked = mode === 'locked'
      if (!locked) report('ready')
      check(locked ? field.value === text : field.value === '')
      const value = locked ? '不得落库' : text
      const setValue = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')!.set!
      field.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }))
      field.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true, data: '如' }))
      const changed = waitFor('尚未保存')
      setValue.call(field, value)
      field.dispatchEvent(new InputEvent('input', { bubbles: true, data: value }))
      await changed
      const saved = waitFor(locked ? '保存失败' : '已保存到本机')
      field.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, metaKey: true, key: 's' }))
      await saved
      check(field.value === value)
    } else {
      check(field.value === text && initial.revision === 1)
      check(innerWidth <= 360 && document.documentElement.scrollWidth <= innerWidth)
      const rejected = waitFor('主进程已拒绝')
      document.querySelector<HTMLButtonElement>('footer button')!.click()
      await rejected
      check(document.documentElement.scrollWidth <= innerWidth)
      // @ts-expect-error Deliberately send an array through the real bridge.
      const positional = await window.work.save(['越权覆盖', 1])
      check('error' in positional && positional.error === 'invalid')
      const base = { draft: '越权覆盖', revision: 1 }
      for (const change of [{ ...base, approved: true }, { ...base, draft: 1 },
        { ...base, draft: 'x'.repeat(4097) }, { ...base, revision: 0 }, { ...base, revision: -1 }]) {
        const result = await window.work.save(change as typeof base)
        check('error' in result && result.error === (change.revision === 0 ? 'stale' : 'invalid'))
      }
      const read = await window.work.read()
      check('value' in read && read.value.draft === text && read.value.revision === 1)
    }
    report('done')
  } catch {
    report('failed')
  }
}
