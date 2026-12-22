;(function () {
  'use strict'
  const revision = 'S2'
  if (window.WorkSessionRow?.api === 1 && window.WorkSessionRow.revision === revision) return

  const css = `
.session-row, .session-row * { box-sizing:border-box }
.session-row {
  appearance:none; cursor:pointer; display:flex; align-items:center; gap:8px; width:100%; min-width:0;
  height:44px; padding:3px 8px; background:transparent; border:0; border-radius:10px; box-shadow:none;
  text-align:left; color:#393939; transition:background .16s;
  font:400 13px/1.45 -apple-system,BlinkMacSystemFont,"PingFang SC","Microsoft YaHei",sans-serif
}
.session-row[hidden] { display:none }
.session-row:hover { background:#f1f1f1 }
.session-row:focus-visible { outline:2px solid #777; outline-offset:-2px }
.session-row[aria-current=true] { background:#e9e9e9 }
.session-row[aria-current=true] strong { color:#161616; font-weight:570 }
.session-row .signal { flex:none; display:grid; place-items:center; width:15px; height:15px; color:#616161 }
.session-row .signal svg { width:15px; height:15px; stroke:currentColor; stroke-width:1.65; fill:none; stroke-linejoin:round }
.session-row .running::before {
  content:""; box-sizing:border-box; width:12px; height:12px; border:1.5px solid;
  border-color:#636363 #d9d9d9 #d9d9d9 #636363; border-radius:50%; animation:session-spin 2s linear infinite
}
@keyframes session-spin { to { transform:rotate(360deg) } }
.session-row .unknown { border:1px dashed #777; border-radius:50%; font:550 11px/1 system-ui }
.session-row .lines { display:flex; flex-direction:column; gap:1px; min-width:0; flex:1 }
.session-row strong, .session-row small { white-space:nowrap; overflow:hidden; text-overflow:ellipsis }
.session-row strong { font-size:13px; font-weight:460 }
.session-row small { font-size:11.5px; color:#606060 }
.session-row .meta { min-height:17px; display:flex; gap:5px; align-items:center; color:#696969 }
.session-row .status { flex-shrink:0; max-width:56% }
.session-row .meta small:empty { display:none }
.session-row .marks { display:flex; flex:none; gap:4px }
.session-row .marks:empty { display:none }
.session-row .marks svg { width:16px; height:16px }

.session-row[data-density=compact] .meta { transition:opacity .15s }
.session-row[data-density=compact] strong { transition:transform .18s cubic-bezier(.2,.77,.24,1) }
.session-row[data-density=compact]:not([aria-current=true],:hover,:focus-visible,[data-risk],[data-reveal]) strong { transform:translateY(9px) }
.session-row[data-density=compact]:not([aria-current=true],:hover,:focus-visible,[data-risk],[data-reveal]) .meta { opacity:0; pointer-events:none }
.session-row:not([data-density=always],:hover,:focus-visible) .detail { display:none }
.session-row:not([aria-current=true],[data-density=always],:hover,:focus-visible)[data-risk] .marks,
.session-row:not([aria-current=true],[data-density=always],:hover,:focus-visible)[data-risk] .clients { display:none }
.session-row[data-identity] .marks { display:none }
.session-row[data-identity] .signal { color:#585858 }
.session-row .identity svg { stroke:none; width:16px; height:16px }
.session-row[data-waiting] strong::after { content:''; display:inline-block; width:5px; height:5px; margin:0 0 3px 6px; border-radius:50%; background:#555 }
.session-row[data-folded] { height:22px; padding-block:0; border-radius:6px }
.session-row[data-folded] strong { transform:none!important }
.session-row[data-folded] .meta { display:none }
.session-row[data-reveal] { background:#f1f1f1 }
.session-row[aria-current=true] { background:#e9e9e9 }
@media(prefers-reduced-motion:reduce) {
  .session-row, .session-row *,.session-row .running::before { transition:none!important; animation:none!important }
}
`
  // T6's two monochrome client marks. Only these fixed paths enter the markup.
  const clientMarks = {
    Codex: '<path d="M5 17a4.8 4.8 0 0 1-.3-9.2A7 7 0 0 1 18 7a5.2 5.2 0 0 1 .7 10.3H5Z" fill="none" stroke="currentColor" stroke-linejoin="round" stroke-width="1.9"/><path d="m8 9 2.6 2.5L8 14m5-.1h3" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/>',
    OpenCode: '<path stroke="none" fill="currentColor" fill-rule="evenodd" d="M3 2h18v20H3zm4 4v12h10V6z"/><path fill="currentColor" opacity=".5" d="M7 10h7v8H7z"/>'
  }
  const identities = {...clientMarks, Director:'<circle cx="12" cy="12" r="11" fill="currentColor"/><path d="M9 9v6m6-6v6" stroke="white" stroke-linecap="round" stroke-width="2.2"/>'}
  const records = new WeakMap()

  function update(button, patch) {
    const data = records.get(button)
    Object.assign(data,patch)
    const {title,clients,current,status,hasDraft,hint,density,identity} = data
    const risk = /未知|失联|离线|断线|失败/.test(status)
    const names = [...new Set(clients.filter(Boolean))]
    const label = names.join(' / ') || (identity === 'Director' ? 'Director' : '无执行环境')
    const known = Object.hasOwn(identities,identity)
    button.toggleAttribute('data-identity',known)
    button.toggleAttribute('data-waiting',status === '待验收')
    const detail = [hasDraft && '草稿',hint].filter(Boolean).join(' · ')
    button.dataset.density = density
    button.toggleAttribute('data-risk',risk)
    if (current) button.setAttribute('aria-current','true')
    else button.removeAttribute('aria-current')
    button.querySelector('strong').textContent = title
    const signal = button.querySelector('.signal')
    const kind = risk ? 'unknown' : /进行中|运行中/.test(status) ? 'running' : 'chat'
    if (known) {
      if (signal.dataset.name !== identity) {
        signal.dataset.name = identity
        signal.className = 'signal identity'
        signal.innerHTML = '<svg viewBox="0 0 24 24">'+identities[identity]+'</svg>'
      }
    } else if (!signal.classList.contains(kind)) {
      delete signal.dataset.name
      signal.className = 'signal ' + kind
      signal.innerHTML = kind === 'chat'
        ? '<svg viewBox="0 0 20 20"><path d="M5 3h10a3 3 0 0 1 3 3v6a3 3 0 0 1-3 3H9l-5 3v-3a3 3 0 0 1-2-3V6a3 3 0 0 1 3-3Z"/></svg>'
        : risk ? '?' : ''
    }
    const marks = button.querySelector('.marks')
    if (patch.clients !== undefined) {
      marks.innerHTML = names.slice(0,2).map(name=>Object.hasOwn(clientMarks,name)
        ? '<svg viewBox="0 0 24 24">'+clientMarks[name]+'</svg>' : '').join('')
    }
    button.querySelector('.clients').textContent = label
    button.querySelector('.status').textContent = status
    button.querySelector('.detail').textContent = detail
    const description = [title,identity && identity!==label && identity,label,status,detail].filter(Boolean).join('，')
    button.setAttribute('aria-label',description)
    button.title = description
    return button
  }

  function create({id='',title='',identity='',clients=[],status='',hasDraft=false,current=false,hint='',density='compact'}={}) {
    const row = document.createElement('button')
    row.type = 'button'
    row.className = 'session-row'
    if (id) row.id = id
    row.innerHTML = '<span class="signal" aria-hidden="true"></span><span class="lines"><strong></strong>' +
      '<span class="meta"><span class="marks" aria-hidden="true"></span><small class="clients"></small>' +
      '<small class="status"></small><small class="detail"></small></span></span>'
    records.set(row,{})
    return update(row,{title,identity,clients,status,hasDraft,current,hint,density})
  }

  window.WorkSessionRow = {api:1,revision,css,create,update}
})()
