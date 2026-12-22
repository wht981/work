;(function () {
  'use strict'
  const revision = 'P4'
  if (window.WorkProjectRow?.api === 1 && window.WorkProjectRow.revision === revision) return

  const css = `
.work-project, .work-project * { box-sizing:border-box }
.work-project {
  display:flex; align-items:center; width:100%; min-width:0; border-radius:7px;
  font:400 13px/18px -apple-system,BlinkMacSystemFont,"PingFang SC","Microsoft YaHei",sans-serif;
  color:#262626; transition:background .12s;
}
.work-project[hidden] { display:none }
.work-project:hover { background:rgb(0 0 0 / 4%) }
.work-project button {
  appearance:none; cursor:pointer; background:transparent; box-shadow:none; border:0;
  font:inherit; color:inherit; border-radius:7px; margin:0;
}
.work-project button:focus-visible { outline:2px solid #777; outline-offset:-2px }
.work-project [data-action=toggle] {
  display:flex; align-items:center; gap:3px; padding:5px 3px; min-height:32px;
  flex:1; min-width:0; text-align:left;
}
.work-project svg {
  flex:none; fill:none; stroke:currentColor; color:#646464;
  stroke-linejoin:round; stroke-linecap:round;
}
.work-project .chevron { width:10px; height:12px; stroke-width:2.25; transition:transform .14s }
.work-project [aria-expanded=true] .chevron { transform:rotate(90deg) }
.work-project .folder { width:15px; height:16px; margin-right:1px; stroke-width:1.6 }
.work-project .lines { display:grid; min-width:0; flex:1; gap:1px }
.work-project .identity { display:flex; align-items:baseline; gap:7px; min-width:0 }
.work-project strong, .work-project small { overflow:hidden; text-overflow:ellipsis; white-space:nowrap }
.work-project strong { font-size:13px; font-weight:520 }
.work-project [aria-expanded=true] strong { white-space:normal; overflow-wrap:anywhere }
.work-project small { font-size:11.5px; color:#686868; font-weight:400 }
.work-project .scope { flex:none; max-width:45% }
.work-project[data-density=compact] .hint,.work-project .hint:empty { display:none }
.work-project [data-action=materials] {
  flex:none; margin-right:3px; min-height:26px; padding:3px 6px;
  font-size:12px; color:#515151; border-radius:5px; transition:opacity .12s,background .12s;
}
.work-project [data-action=materials]:hover { background:#ddd; color:#161616 }
@media (hover:hover) and (pointer:fine) {
  .work-project:not(:hover,:has(:focus-visible),[data-density=always]) [data-action=materials] {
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
        <svg class="chevron" aria-hidden="true" viewBox="0 0 24 24"><path d="m8 5 7 7-7 7"/></svg>
        <svg class="folder" aria-hidden="true" viewBox="0 0 24 24"><path d="M2.5 6.5a2 2 0 0 1 2-2H9l2.5 3h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-15a2 2 0 0 1-2-2Z"/></svg>
        <span class="lines"><span class="identity"><strong></strong></span><small class="hint"></small></span>
      </button>
      <button type="button" data-action="materials">查看材料</button>`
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
    toggle.title = [identity, hint].filter(Boolean).join(' · ')
    toggle.setAttribute('aria-label', [identity, hint].filter(Boolean).join('，'))
    toggle.setAttribute('aria-expanded', String(expanded))
    if (controls) toggle.setAttribute('aria-controls', controls)
    if (current) toggle.setAttribute('aria-current','true')
    materials.setAttribute('aria-label', '查看材料，' + identity)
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
