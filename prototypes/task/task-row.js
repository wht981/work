;(function () {
  'use strict'
  if (window.WorkTaskRow?.api === 1 && window.WorkTaskRow.revision === 'T8') return

  const css = `
.entry, .entry * { box-sizing:border-box }
.entry {
  --ease:cubic-bezier(.2,.77,.24,1);
  display:flex; align-items:center; gap:8px; width:100%; min-width:0; padding:10px var(--task-row-end,8px) 10px 8px;
  appearance:none; cursor:pointer; border:0; border-radius:10px; background:transparent; box-shadow:none;
  font:400 13px/1.45 -apple-system,BlinkMacSystemFont,"PingFang SC","Microsoft YaHei",sans-serif;
  text-align:left; color:#333; transition:background .16s;
}
.entry[hidden] { display:none }
.entry:hover { background:#f1f1f1 }
.entry:focus-visible { outline:2px solid #777; outline-offset:-2px }
.entry[aria-current] { background:#e9e9e9 }
.entry[aria-current] strong { color:#161616; font-weight:570 }
.entry .lines { min-width:0; flex:1; display:flex; flex-direction:column; gap:3px }
.entry strong,.entry small { overflow:hidden; white-space:nowrap; text-overflow:ellipsis }
.entry strong { font-size:13px; font-weight:460; color:#393939 }
.entry small { font-size:11.5px; font-weight:400; color:#606060 }
.entry .signal { display:inline-flex; flex:none; align-items:center; justify-content:center; width:15px; height:15px; border-radius:50%; font:550 12px/1 system-ui; color:#616161 }
.entry .state { font-size:15px; color:#333; border:1.6px solid #555 }
.entry .unknown { font-size:11px; border:1px dashed #777 }
.entry .running { width:12px; height:12px; margin:1.5px; border:1.5px solid #d9d9d9; border-top-color:#636363; border-left-color:#636363; animation:work-row-spin 2s linear infinite }
.entry.ready .state { animation:work-row-arrive .26s var(--ease) }
@keyframes work-row-spin { to { transform:rotate(360deg) } }
@keyframes work-row-arrive { from { opacity:.2; transform:scale(.7) } }
.entry .change { display:flex; align-items:center; gap:5px; min-width:0; min-height:17px; color:#696969 }
.entry .harness { position:relative; flex:none; width:16px; display:grid; place-items:center }
.entry .harness svg { width:16px; height:16px }
.entry .harness:hover { color:#404040 }
.entry .harness:hover::after {
  content:attr(aria-label); position:absolute; z-index:1; bottom:calc(100% + 4px); left:-6px;
  padding:3px 7px; background:#303030; color:white; border-radius:5px; font:12px/1.5 -apple-system,sans-serif;
}
.entry .slot { display:grid; flex:1; min-width:0; grid-template-columns:minmax(0,1fr) }
.entry .slot small { grid-area:1 / 1; transition:opacity .16s,transform .22s var(--ease) }
.entry .hint { opacity:0; transform:translateY(4px); color:#575757 }
.entry:not([aria-current]):is(:hover,:focus-visible) .hint:not(:empty) { opacity:1; transform:none }
.entry:not([aria-current]):is(:hover,:focus-visible) .slot:has(.hint:not(:empty)) .project { opacity:0; transform:translateY(-4px) }
.entry[aria-current] .slot { flex:0 1 auto }
.entry[aria-current] .hint { display:none }
.entry .ic { width:13px; height:13px; stroke:currentColor; fill:none; stroke-width:2; stroke-linecap:round; stroke-linejoin:round }
.entry .github { display:none; align-items:center; gap:3px; flex:none; max-width:45%; font-variant-numeric:tabular-nums }
.entry .issue { color:#245fa5 }
.entry .merge { color:#7846ae }
.entry[data-density=always] .github,.entry:is([aria-current],:hover,:focus-visible) .github { display:inline-flex }
.entry[aria-current] .github { order:1 }
.entry .action { display:flex; color:#575757; opacity:.58; transition:opacity .16s }
.entry .action .ic { width:15px; height:15px }
.entry:is(:hover,:focus-visible) .action { opacity:1 }
.entry[data-density=compact] { padding-block:3px; min-height:44px }
.entry[data-density=compact] .lines { gap:1px }
.entry[data-density=compact] .change { transition:opacity .15s }
.entry[data-density=compact] strong { transition:transform .18s var(--ease) }
.entry[data-density=compact]:not([data-part],[aria-current],:hover,:focus-visible) strong { transform:translateY(9px) }
.entry[data-density=compact]:not([data-part],[aria-current],:hover,:focus-visible) .change { opacity:0; pointer-events:none }
/* A folded branch uses the same 44px slot. Both names stay actionable. */
.entry[data-part][data-density=compact] { min-height:0; height:22px; padding-block:0; border-radius:6px }
.entry[data-part=parent] { align-items:flex-end }
.entry[data-part=parent] .change { display:none }
.entry[data-part=parent] .signal { align-self:center; margin-top:3px }
.entry[data-part=child] { gap:4px; background:transparent; color:#505050 }
.entry[data-part=child]::before { content:'↳'; width:15px; flex:none; text-align:center; font-size:14px }
.entry[data-part=child] .lines,.entry[data-part=child] .change { display:contents }
.entry[data-part=child] .signal,.entry[data-part=child] .slot { display:none }
.entry[data-part=child] strong { font-size:11.5px; font-weight:500; order:1; color:#373737 }
.entry[data-part=child] .github { order:2 }
.entry[data-part]:hover { background:#e2e2e2 }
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
    ['进行中',['running','']], ['待验收',['state','•']], ['已暂缓',['paused','Ⅱ']],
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
    return icon
  }

  // Keep the native button, listeners and focus stable during background changes.
  function update(button, {status,hint,lead,density,hideProject}) {
    if (density !== undefined) button.dataset.density = density
    if (lead === true) button.setAttribute('aria-current','true')
    if (lead === false) button.removeAttribute('aria-current')
    if (hideProject !== undefined) button.toggleAttribute('data-hide-project',hideProject)
    if (hideProject !== undefined || lead !== undefined) {
      const fallback = button.hasAttribute('aria-current') ? button.dataset.clients : ''
      button.querySelector('.project').textContent = button.hasAttribute('data-hide-project')
        ? '' : button.dataset.project || fallback
    }
    if (hint !== undefined) button.querySelector('.hint').textContent = hint
    const signal = button.querySelector('.signal')
    if (status !== undefined && status !== signal.title) {
      const [kind,symbol] = states.get(status) || ['other','…']
      button.classList.toggle('ready',signal.title === '进行中' && status === '待验收')
      signal.title = status
      signal.className = 'signal '+kind
      signal.textContent = symbol
    }
    const ref = button.querySelector('.github')
    const {project,clients} = button.dataset
    button.setAttribute('aria-label',[button.querySelector('strong').textContent,signal.title,
      project,clients,ref && ref.title+ref.textContent,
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
    button.innerHTML = '<i class="signal" aria-hidden="true"></i><span class="lines"><strong></strong><span class="change"><span class="slot"><small class="project"></small><small class="hint"></small></span></span></span>'
    button.querySelector('strong').textContent = title
    const slot = button.querySelector('.slot')
    for (const name of clients) slot.before(harness(name))
    if (issue || merge) slot.before(reference({issue,merge}))
    if (action) {
      const arrow = document.createElement('span')
      arrow.className = 'action'
      arrow.innerHTML = svg('<path d="M9 5l7 7-7 7"/>')
      button.append(arrow)
    }
    return update(button,{status,hint,lead,density,hideProject:false})
  }
  window.WorkTaskRow = {api:1,revision:'T8',css,create,update}
})()
