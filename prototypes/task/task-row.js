;(function () {
  'use strict'
  if (window.WorkTaskRow?.api === 1 && window.WorkTaskRow.revision === 'T11') return

  const css = `
.entry,.entry *,.row-tools,.row-tools * { box-sizing:border-box }
.entry {
  position:relative; display:flex; align-items:center; gap:7px; width:100%; min-width:0; min-height:32px;
  padding:5px 8px; appearance:none; cursor:pointer; border:0; border-radius:8px; background:transparent;
  font:400 13px/1.45 -apple-system,BlinkMacSystemFont,"PingFang SC","Microsoft YaHei",sans-serif;
  text-align:left; color:#333; transition:background .13s;
}
.entry[hidden] { display:none }
.entry:hover,.entry:has(.change:popover-open),.task-line:hover>.entry { background:#f0f0f0 }
.entry:focus-visible,.row-tools button:focus-visible { outline:2px solid #797979; outline-offset:-2px }
.entry[aria-current],.task-line:hover>.entry[aria-current] { background:#e9e9e9 }
.entry[aria-current] strong { color:#181818; font-weight:570 }
.entry .lines { min-width:0; flex:1; display:flex; flex-direction:column; gap:3px }
.entry strong { display:block; font-size:13px; font-weight:460; color:#333; overflow:hidden; white-space:nowrap; text-overflow:ellipsis; padding-right:var(--task-row-end,23px) }
.entry .signal { position:absolute; right:15px; top:50%; translate:50% -50%; display:inline-flex; flex:none; align-items:center; justify-content:center; width:15px; height:15px; border-radius:50%; font:550 12px/1 system-ui; color:#616161 }
.entry .state { width:7px; height:7px; background:#161616 }
.entry .unknown { font-size:11px; border:1px dashed #777 }
.entry .running { width:12px; height:12px; border:1.5px solid #d9d9d9; border-top-color:#636363; border-left-color:#636363; animation:work-row-spin 2s linear infinite }
.entry.ready .state { animation:work-row-arrive .26s ease-out }
@keyframes work-row-spin { to { transform:rotate(360deg) } }
@keyframes work-row-arrive { from { opacity:.2; transform:scale(.7) } }
.entry .ic,.row-tools svg { display:block; width:14px; height:14px; stroke:currentColor; fill:none; stroke-width:1.7; stroke-linecap:round; stroke-linejoin:round }
.entry .change { color:#606060; font:400 11.5px/1.45 -apple-system,BlinkMacSystemFont,"PingFang SC","Microsoft YaHei",sans-serif; overflow-wrap:anywhere; text-align:left }
.entry .change:not([popover]),.entry .change:popover-open { display:flex; flex-direction:column; gap:3px }
.entry .change[popover]:not(:popover-open) { display:none }
.entry .change[popover] {
  position:fixed; inset:auto; margin:0; width:min(310px,100vw - 16px); padding:10px 13px;
  border:1px solid #d8d8d8; border-radius:12px; background:#fff;
  font-size:12px;
  pointer-events:none; max-height:calc(100dvh - 16px); overflow:hidden;
}
.entry .change[popover]::backdrop { background:none; pointer-events:none }
.entry .change:popover-open { box-shadow:0 7px 20px #00000014,0 1px 4px #00000006; gap:6px; animation:work-row-tip .12s ease-out }
@keyframes work-row-tip { from { opacity:0 } }
.entry .change small { font:inherit; color:inherit }
.entry .tip-header,.entry .meta,.entry .harness,.entry .project,.entry .github { display:flex; align-items:center }
.entry .tip-header { justify-content:space-between; gap:10px; align-items:baseline }
.entry .tip-name { font-weight:550; color:#252525; font-size:13px }
.entry .tip-state { flex:none; color:#717171 }
.entry .meta { flex-wrap:wrap; column-gap:7px; row-gap:3px }
.entry .harness,.entry .github,.entry .project { gap:3px; min-width:0 }
.entry .meta .ic { flex:none; width:13px; height:13px }
.entry .harness .ic { width:15px; height:15px }
.entry .change .issue { color:#245fa5 }
.entry .change .merge { color:#7846ae }
.entry .project:empty,.entry .hint:empty,.entry .change:not([popover]) .tip-header { display:none }
.entry .change:not([popover]) .hint:not(:empty)::before { content:attr(data-status) " · " }
.entry .change:not([popover]) .project svg { display:none }
.entry:not([aria-current])[data-density=peek] .github { display:none }
.entry .action { display:flex; color:#737373 }
.task-line { position:relative }
.row-tools { position:absolute; top:3px; right:3px; display:flex; opacity:0; pointer-events:none }
.row-tools button {
  display:grid; place-items:center; appearance:none; width:24px; height:26px; padding:0; border:0;
  background:transparent; border-radius:6px; color:#858585; cursor:pointer;
}
.row-tools svg { width:15px; height:15px }
.row-tools button:hover,.row-tools button:focus-visible { background:#dedede; color:#262626 }
/* A host that only mounts create() always retains its status. */
.task-line:has(>.row-tools):is(:hover,:has(.archive:focus-visible,.entry:focus-visible .change:popover-open)) {
  & > .entry .signal { visibility:hidden }
  & > .row-tools { opacity:1; pointer-events:auto }
}
.entry[data-part=child]::before { content:'↳'; width:15px; flex:none; text-align:center; font-size:14px }
@media (prefers-reduced-motion:reduce) {
  .entry,.entry * { animation:none!important; transition:none!important }
}
`
  // Only static artwork and fixed markup enter innerHTML. Host values are text.
  const clientMarks = {
    Codex: '<path d="M5 17a4.8 4.8 0 0 1-.3-9.2A7 7 0 0 1 18 7a5.2 5.2 0 0 1 .7 10.3H5Z" fill="none" stroke="currentColor" stroke-linejoin="round" stroke-width="1.9"/><path d="m8 9 2.6 2.5L8 14m5-.1h3" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/>',
    OpenCode: '<path stroke="none" fill="currentColor" fill-rule="evenodd" d="M3 2h18v20H3zm4 4v12h10V6z"/><path fill="currentColor" opacity=".5" d="M7 10h7v8H7z"/>'
  }
  const states = new Map([
    ['进行中',['running','']], ['待验收',['state','']], ['已暂缓',['paused','Ⅱ']],
    ['已完成',['done','✓']], ['未知',['unknown','?']]
  ])
  function svg(path) {
    return '<svg class="ic" aria-hidden="true" viewBox="0 0 24 24">'+path+'</svg>'
  }
  function reference({issue,merge}) {
    const mark = document.createElement('small')
    mark.className = 'github ' + (merge ? 'merge' : 'issue')
    mark.innerHTML = svg(merge
      ? '<circle cx="6" cy="5" r="2.5"/><circle cx="6" cy="19" r="2.5"/><circle cx="18" cy="12" r="2.5"/><path d="M6 8v8M6 8q2 4 9 4"/>'
      : '<circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="2" fill="currentColor"/>')
    mark.title = merge ? '已合并' : '关联工单'
    mark.append('#'+(merge || issue))
    return mark
  }
  function harness(name) {
    const icon = document.createElement('span')
    icon.className = 'harness'
    icon.setAttribute('role','img')
    icon.setAttribute('aria-label',name)
    const path = Object.hasOwn(clientMarks,name) ? clientMarks[name] : '<path d="m4 6 6 6-6 6m9 0h7"/>'
    icon.innerHTML = svg(path)
    icon.append(name)
    return icon
  }

  // Use the browser's top layer to escape clipped lists and shadow hosts.
  let closePreview = null
  function installPreview(button) {
    const tip = button.querySelector('.change')
    function show() {
      if (!tip.hasAttribute('popover') || !button.isConnected || tip.matches(':popover-open')) return
      closePreview?.()
      const controller = new AbortController()
      const opts = {signal:controller.signal,capture:true}
      function close() {
        controller.abort()
        if (tip.matches(':popover-open')) tip.hidePopover()
        closePreview = null
      }
      closePreview = close
      tip.showPopover()
      function place() {
        const row = button.getBoundingClientRect()
        const edge = (button.closest('[data-task-rail]') || button).getBoundingClientRect()
        const {width,height} = tip.getBoundingClientRect()
        let x = edge.right + 5
        let y = row.top
        if (x + width > innerWidth - 8) {
          x = edge.left - width - 5
          if (x < 8) {
            x = Math.max(8,Math.min(row.left,innerWidth-width-8))
            y = row.top > height + 12 ? row.top-height-5 : row.bottom+5
          }
        }
        tip.style.left = x+'px'
        tip.style.top = Math.max(8,Math.min(y,innerHeight-height-8))+'px'
      }
      place()
      window.addEventListener('scroll',place,opts)
      button.getRootNode().addEventListener('scroll',place,opts)
      const observer = new IntersectionObserver(([entry]) => {
        if (!entry.isIntersecting && !controller.signal.aborted) close()
      })
      observer.observe(button)
      controller.signal.addEventListener('abort',() => observer.disconnect())
      for (const type of ['resize','pointerdown','blur']) window.addEventListener(type,close,opts)
      window.addEventListener('keydown',event => {
        if (event.key !== 'Escape' || event.isComposing) return
        close()
        event.preventDefault()
        event.stopPropagation()
      },opts)
      // Crossing to the adjacent archive control stays on the same task.
      const line = button.closest('.task-line') || button
      line.addEventListener('pointerleave',close,{signal:controller.signal})
      button.addEventListener('blur',close,opts)
      button.addEventListener('click',close,opts)
      tip.addEventListener('toggle',() => {
        if (!tip.matches(':popover-open')) close()
      },opts)
    }
    // Layout changes alone can generate pointerenter under a stationary pointer.
    // Require movement and let Esc dismiss the preview until the next visit.
    let previewed = false
    button.addEventListener('pointermove',event => {
      if (previewed || event.pointerType === 'touch' || event.buttons) return
      previewed = true
      show()
    })
    button.addEventListener('pointerleave',() => { previewed = false })
    button.addEventListener('focus',() => {
      if (button.matches(':focus-visible')) show()
    })
  }

  // Sibling buttons keep queue mutations separate from the row's native activation.
  function actions(button, {onArchive}) {
    const tools = document.createElement('span')
    tools.className = 'row-tools'
    const control = document.createElement('button')
    control.type = 'button'
    control.className = 'archive'
    control.title = '归档'
    control.setAttribute('aria-label','归档 '+button.querySelector('strong').textContent)
    control.innerHTML = svg('<rect x="3" y="4" width="18" height="5" rx="1.5"/><path d="M5 9v9a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V9M10 13h4"/>')
    control.onclick = () => onArchive(button,control)
    tools.append(control)
    return tools
  }

  // Keep the native button, listeners and focus stable during background changes.
  function update(button, {status,hint,lead,density,hideProject}) {
    if (density !== undefined) button.dataset.density = density
    if (lead === true) button.setAttribute('aria-current','true')
    if (lead === false) button.removeAttribute('aria-current')
    if (hideProject !== undefined) button.toggleAttribute('data-hide-project',hideProject)
    const tip = button.querySelector('.change')
    const floating = button.dataset.density === 'compact'
    if (floating !== tip.hasAttribute('popover')) {
      if (tip.matches(':popover-open')) closePreview?.()
      if (floating) tip.setAttribute('popover','manual')
      else tip.removeAttribute('popover')
    }
    const project = button.querySelector('.project')
    const name = !floating && button.hasAttribute('data-hide-project') ? '' : button.dataset.project
    if (project.textContent !== name) {
      project.replaceChildren()
      if (name) {
        project.innerHTML = svg('<path d="M3 7V5a2 2 0 0 1 2-2h5l3 3h6a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7ZM3 9h18"/>')
        project.append(name)
      }
    }
    if (hint !== undefined) button.querySelector('.hint').textContent = hint
    const signal = button.querySelector('.signal')
    if (status !== undefined && status !== signal.title) {
      const [kind,symbol] = states.get(status) || ['other','…']
      button.classList.toggle('ready',signal.title === '进行中' && status === '待验收')
      signal.title = status
      tip.querySelector('.tip-state').textContent = status
      tip.querySelector('.hint').dataset.status = status
      signal.className = 'signal '+kind
      signal.textContent = symbol
    }
    const ref = button.querySelector('.github')
    const {clients} = button.dataset
    button.setAttribute('aria-label',[button.querySelector('strong').textContent,signal.title,
      button.dataset.project,clients,ref && ref.title+ref.textContent,
      button.querySelector('.hint').textContent].filter(Boolean).join('，'))
    return button
  }
  function create({id='',title='',project='',clients=[],issue='',merge='',hint='',status='进行中',lead=false,density='compact',action=false}) {
    const button = document.createElement('button')
    button.type = 'button'
    button.id = id
    button.className = 'entry'
    button.dataset.project = project
    button.dataset.clients = clients.join(' ')
    button.innerHTML = '<i class="signal" aria-hidden="true"></i><span class="lines"><strong></strong>' +
      '<span class="change" aria-hidden="true"><span class="tip-header"><span class="tip-name"></span><span class="tip-state"></span></span>' +
      '<span class="meta"><small class="project"></small></span><small class="hint"></small></span></span>'
    button.querySelector('strong').textContent = title
    button.querySelector('.tip-name').textContent = title
    const meta = button.querySelector('.meta')
    for (const name of clients) meta.append(harness(name))
    if (issue || merge) meta.append(reference({issue,merge}))
    installPreview(button)
    if (action) {
      const arrow = document.createElement('span')
      arrow.className = 'action'
      arrow.innerHTML = svg('<path d="M9 5l7 7-7 7"/>')
      button.append(arrow)
    }
    return update(button,{status,hint,lead,density,hideProject:false})
  }
  window.WorkTaskRow = {api:1,revision:'T11',css,create,update,actions,dismiss:() => closePreview?.()}
})()
