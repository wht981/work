;(function () {
  'use strict'
  const revision = 'P1'
  if (window.WorkProjectRow?.api === 1 && window.WorkProjectRow.revision === revision) return

  const css = `
.work-project, .work-project * { box-sizing:border-box }
.work-project {
  --ease:cubic-bezier(.2,.77,.24,1);
  display:flex; align-items:center; min-width:0; width:100%; border-radius:10px;
  font:400 13px/1.45 -apple-system,BlinkMacSystemFont,"PingFang SC","Microsoft YaHei",sans-serif;
  color:#333; transition:background .16s;
}
.work-project[hidden] { display:none }
.work-project:hover { background:#f1f1f1 }
.work-project:has([aria-current=true]) { background:#e9e9e9 }
.work-project button {
  appearance:none; cursor:pointer; background:transparent; box-shadow:none; border:0;
  font:inherit; color:inherit; border-radius:10px; margin:0;
}
.work-project button:focus-visible { outline:2px solid #777; outline-offset:-2px }
.work-project [data-action=toggle] {
  display:flex; align-items:center; gap:8px; padding:10px 8px;
  flex:1; min-width:0; text-align:left;
}
.work-project svg {
  flex:none; width:15px; height:15px; fill:none; stroke:#616161; stroke-width:1.8;
  stroke-linejoin:round; stroke-linecap:round; transition:transform .18s var(--ease);
}
.work-project [aria-expanded=true] svg { transform:rotate(90deg) }
.work-project .lines { display:flex; flex-direction:column; gap:3px; min-width:0; flex:1 }
.work-project .identity { display:flex; align-items:baseline; min-width:0; gap:6px }
.work-project strong, .work-project small { overflow:hidden; text-overflow:ellipsis; white-space:nowrap }
.work-project strong { color:#393939; font-weight:460; font-size:13px }
.work-project [aria-current=true] strong { color:#161616; font-weight:570 }
.work-project [aria-expanded=true] strong { white-space:normal; overflow-wrap:anywhere }
.work-project small { font-size:11.5px; color:#606060; font-weight:400 }
.work-project .scope { flex:none; max-width:45% }
.work-project .hint { min-height:17px; transition:opacity .15s }
.work-project[data-density=compact] [data-action=toggle] { padding-block:5px }
.work-project[data-density=compact] .lines { gap:2px }
.work-project[data-density=compact] .identity { transition:transform .18s var(--ease) }
.work-project[data-density=compact]:not(:hover,:focus-within) .identity,
.work-project:has(.hint:empty) .identity { transform:translateY(9.5px) }
.work-project[data-density=compact]:not(:hover,:focus-within) .hint { opacity:0 }
.work-project [data-action=materials] {
  flex:none; margin-right:4px; min-height:36px; padding:6px 9px;
  font-size:12px; color:#575757; border-radius:8px; transition:opacity .15s,background .16s;
}
.work-project [data-action=materials]:hover { background:#dedede; color:#161616 }
@media (hover:hover) and (pointer:fine) {
  .work-project:not(:hover,:focus-within,[data-density=always]) [data-action=materials] {
    opacity:0; pointer-events:none;
  }
}
@media (prefers-reduced-motion:reduce) {
  .work-project, .work-project * { transition:none!important }
}
`

  // The host owns expansion, the sibling list and the materials surface.
  function create({id, title, scope='', current=false, expanded=false, hint='', density='compact',
    controls, onToggle, onMaterials}) {
    const row = document.createElement('div')
    row.className = 'work-project'
    row.dataset.key = id
    row.dataset.density = density
    row.innerHTML = `
      <button type="button" data-action="toggle">
        <svg aria-hidden="true" viewBox="0 0 24 24"><path d="m9 5 7 7-7 7"/></svg>
        <span class="lines"><span class="identity"><strong></strong></span><small class="hint"></small></span>
      </button>
      <button type="button" data-action="materials">材料</button>`
    const [toggle, materials] = row.children
    const name = title || '未命名项目'
    const identity = [name, scope].filter(Boolean).join('，')
    row.querySelector('strong').textContent = name
    if (scope) {
      const label = document.createElement('small')
      label.className = 'scope'
      label.textContent = scope
      row.querySelector('.identity').append(label)
    }
    row.querySelector('.hint').textContent = hint
    toggle.title = identity
    toggle.setAttribute('aria-label', [identity, hint].filter(Boolean).join('，'))
    toggle.setAttribute('aria-expanded', String(expanded))
    if (controls) toggle.setAttribute('aria-controls', controls)
    if (current) toggle.setAttribute('aria-current','true')
    materials.setAttribute('aria-label', '材料，' + identity)
    toggle.addEventListener('click', () => {
      onToggle?.(toggle.getAttribute('aria-expanded') !== 'true', id, toggle)
    })
    toggle.addEventListener('keydown', event => {
      if (event.isComposing || event.keyCode === 229 || event.altKey || event.ctrlKey ||
          event.metaKey || event.shiftKey || !['ArrowRight','ArrowLeft'].includes(event.key)) return
      event.preventDefault()
      event.stopPropagation()
      const open = event.key === 'ArrowRight'
      if (String(open) !== toggle.getAttribute('aria-expanded')) onToggle?.(open, id, toggle)
    })
    materials.addEventListener('click', () => onMaterials?.(id, materials))
    return row
  }

  window.WorkProjectRow = {api:1, revision, css, create}
})()
