;(() => {
  'use strict'
  const api = window.WorkSessionRow
  const sheet = new CSSStyleSheet()
  sheet.replaceSync(api.css)
  const $ = id => document.getElementById(id)
  const draft = $('draft'), rows = $('rows'), search = $('search')
  const toggle = $('toggle'), parent = $('parent'), group = $('delegates')
  const density = document.querySelector('select')
  const director = {id:'coord',identity:'Director',title:'交互体验与协调',clients:[],text:'如果两个会话都在等……',
    context:'Work　 /　 Director',messages:[
      ['我','把任务行、项目行和会话行分开试，先看哪一处需要我决定。'],
      ['Director','TaskRow 的原位展开已可试用，等你验收。ProjectRow 和 SessionRow 可以各自接着聊。']]}
  const agents = [
    {id:'task',title:'TaskRow',identity:'Codex',status:'待验收',text:'',
      messages:[['任务行 · Codex','T8 已把分任务放在原行下方。请试一下，收起后还能认出当前项吗？']]},
    {id:'project',title:'ProjectRow',identity:'OpenCode',status:'进行中',text:'',
      messages:[['项目行 · OpenCode','正在对照同名项目的辨认方式。']]},
    {id:'session',title:'SessionRow',identity:'Codex',status:'可接续',text:'切回对话时，',
      messages:[['会话行 · Codex','先看标题，移上去再显示执行环境和草稿。']]}
  ]
  const ime = {id:'ime',identity:'Codex',title:'复查中文输入法',clients:['Codex'],status:'进行中',hint:'候选词确认',
    context:'输入框 C 版　 /　 Codex · CX-45',text:'',messages:[['前端 · Codex','正在检查确认候选词的那次回车。']]}
  const recent = [
    {id:'enter',identity:'Director',title:'输入框的回车行为',clients:['Codex','OpenCode'],status:'待决定',
      context:'WK-42　 /　 输入框 C 版',text:'如果两个会话都在等……',
      messages:[['前端 · Codex · CX-42','候选词确认后，下一次回车可以发送。'],
        ['交互验证 · OpenCode · OC-42','长消息容易误发，建议回车换行。WK-43 在等你的决定。']]},
    ime,
    {id:'reading',title:'切换后找回阅读位置',clients:[],status:'未启动',text:'上次读到第',
      context:'设计笔记　 /　 本地草稿',messages:[['我','回来时，能不能直接接着上次选中的那句话写？']]},
    {id:'focus',identity:'OpenCode',title:'调查焦点丢失的原因',clients:['OpenCode'],status:'结果未知',
      context:'调查 R-41　 /　 OpenCode · OC-47',text:'',
      messages:[['本地记录','受理后断线，还没有结果。切换到这里不会重发。']]}
  ]
  const sessions = []
  let current = director, expanded = false, composing = false, serial = 0
  const nested = item=>agents.includes(item) && !item.pinned
  const query = ()=>search.value.trim().toLowerCase()

  function save() {
    current.selection = [draft.selectionStart,draft.selectionEnd,draft.selectionDirection]
    current.scroll = draft.scrollTop
    const wasDraft = !!current.text
    current.text = draft.value
    if (wasDraft !== !!current.text) api.update(current.row,{hasDraft:!!current.text})
  }

  function renderConversation() {
    $('context').textContent = current.context
    $('subject').textContent = current.title
    $('messages').replaceChildren(...current.messages.map(([name,text])=>{
      const p = document.createElement('p')
      const by = document.createElement('small')
      by.textContent = name
      p.append(by,text)
      return p
    }))
  }

  function select(item) {
    if (composing) return
    save()
    api.update(current.row,{current:false})
    current = item
    if (query()) {
      search.value = ''
      if (nested(item)) expanded = true
    }
    api.update(item.row,{current:true})
    syncList()
    renderConversation()
    draft.value = current.text
    draft.focus({preventScroll:true})
    draft.setSelectionRange(...(item.selection || [item.text.length,item.text.length,'none']))
    draft.scrollTop = item.scroll || 0
    draft.scrollIntoView({block:'nearest'})
    reveal(item)
  }

  function syncList() {
    const term = query()
    const matches = item=>[item.title,item.identity,...item.clients,item.status,item.text && '草稿']
      .filter(Boolean).join(' ').toLowerCase().includes(term)
    for (const item of sessions) item.line.hidden = !matches(item)
    const children = agents.filter(nested)
    const count = children.filter(item=>!item.line.hidden).length
    const open = term ? count>0 : expanded && count>0
    const folded = !term && !open && nested(current)
    const pending = children.filter(item=>item.status==='待验收').length
    $('branch').hidden = parent.hidden && !count
    parent.hidden = $('branch').hidden
    parent.classList.toggle('current',current===director)
    parent.classList.toggle('folded',folded)
    director.row.toggleAttribute('data-folded',folded)
    api.update(director.row,{status:pending ? pending+' 项待验收' : children.length ? '可接续' : '委托已固定'})
    $('resume').hidden = !folded
    $('resume').textContent = folded ? '↳ 当前 · '+current.title : ''
    toggle.hidden = !!term || !count
    toggle.querySelector('span').textContent = count+' 项'
    toggle.setAttribute('aria-expanded',String(open))
    toggle.setAttribute('aria-label',(open?'收起':'展开')+count+' 项委托，'+pending+' 项待验收')
    group.inert = !open
    $('empty').hidden = sessions.some(item=>!item.line.hidden)
  }

  // Only scroll the list. A sticky source row must not cover the returned child.
  function reveal(item) {
    const line = nested(item) && group.inert ? parent : item.line
    const box = rows.getBoundingClientRect(), rect = line.getBoundingClientRect()
    const top = box.top + (line !== parent && nested(item) ? 44 : 0)
    if (rect.top < top) rows.scrollTop += rect.top-top
    else if (rect.bottom > box.bottom) rows.scrollTop += rect.bottom-box.bottom
  }
  function focusRow(item) {
    item.row.focus({preventScroll:true})
    reveal(item)
  }
  function disclose(open,keyboard) {
    if (toggle.hidden) return
    expanded = open
    syncList()
    if (open && nested(current)) {
      if (keyboard) focusRow(current)
      else reveal(current)
    } else {
      if (keyboard) toggle.focus({preventScroll:true})
      reveal(director)
    }
  }
  group.ontransitionend = e=>{
    if (e.target===group && !group.inert && nested(current) && !query() &&
        (document.activeElement===draft || current.row.matches(':focus'))) reveal(current)
  }

  function pin(item) {
    const button = item.pin
    const restore = document.activeElement===button
    item.pinned = !item.pinned
    if (item.pinned) $('pinned').append(item.line)
    else {
      expanded = true
      const next = agents.slice(agents.indexOf(item)+1).find(nested)
      $('children').insertBefore(item.line,next?.line || null)
    }
    button.setAttribute('aria-pressed',String(item.pinned))
    button.title = item.pinned ? '取消固定，回到委托组' : '固定到主列表'
    syncList()
    if (restore) button.focus({preventScroll:true})
    reveal(item)
  }

  function mount(item,container) {
    const delegated = agents.includes(item)
    if (delegated) {
      item.clients = [item.identity]
      item.context = '来自「'+director.title+'」　/　'+item.identity
    }
    const line = item===director ? parent : document.createElement('div')
    if (line!==parent) line.className = 'line'
    line.dataset.key = item.id
    const host = document.createElement('div')
    host.className = 'host'
    const root = host.attachShadow({mode:'open',delegatesFocus:true})
    root.adoptedStyleSheets = [sheet]
    item.line = line
    item.row = api.create({...item,current:item===current,hasDraft:!!item.text,density:density.value})
    root.append(item.row)
    line.prepend(host)
    item.row.onclick = ()=>select(item)
    if (delegated) {
      const button = document.createElement('button')
      button.className = 'pin'
      button.title = '固定到主列表'
      button.setAttribute('aria-label','固定 '+item.title)
      button.setAttribute('aria-pressed','false')
      button.innerHTML = '<svg viewBox="0 0 20 20" aria-hidden="true"><path d="m11 2 7 7-4 1-3 5-6-6 5-3Zm-3 10-6 6"/></svg>'
      button.onclick = ()=>pin(item)
      button.onmousedown = e=>e.preventDefault()
      item.pin = button
      line.append(button)
    }
    if (container) container.append(line)
    sessions.push(item)
  }
  mount(director)
  agents.forEach(item=>mount(item,$('children')))
  recent.forEach(item=>mount(item,$('recent')))
  draft.value = current.text
  renderConversation()
  syncList()

  toggle.onmousedown = e=>e.preventDefault()
  toggle.onclick = e=>disclose(!expanded,e.detail===0 || group.contains(document.activeElement))
  $('resume').onclick = ()=>{ disclose(true,false); select(current) }
  function highlight() {
    director.row.toggleAttribute('data-reveal',parent.matches(':hover,:focus-within'))
  }
  for (const event of ['pointerenter','pointerleave','focusin','focusout']) parent.addEventListener(event,highlight)
  rows.onkeydown = e=>{
    const line = e.target.closest('[data-key]')
    const item = sessions.find(s=>s.line===line)
    if (!item || e.isComposing) return
    const list = [...rows.querySelectorAll('[data-key]')].filter(el=>!el.hidden && !el.closest('[inert]'))
    const i = list.indexOf(line)
    const index = {ArrowUp:i-1,ArrowDown:i+1,Home:0,End:list.length-1}[e.key]
    if (typeof index === 'number') {
      e.preventDefault()
      focusRow(sessions.find(s=>s.line===list[Math.max(0,Math.min(index,list.length-1))]))
    } else if (e.key==='ArrowRight' && item===director && !toggle.hidden) {
      e.preventDefault()
      if (expanded) focusRow(agents.find(nested))
      else disclose(true,true)
    } else if (['ArrowLeft','Escape'].includes(e.key) && !group.inert && (item===director || nested(item)) && !query()) {
      e.preventDefault()
      disclose(false,true)
    }
  }
  draft.oninput = save
  draft.onblur = save
  draft.addEventListener('compositionstart',()=>{composing=true})
  draft.addEventListener('compositionend',()=>{composing=false; save()})
  draft.onkeydown = e=>{
    if (e.key!=='Escape' || composing || e.isComposing || e.keyCode===229) return
    e.preventDefault()
    save()
    search.value = ''
    syncList()
    if (nested(current) && group.inert) $('resume').focus()
    else focusRow(current)
  }
  density.onchange = ()=>{
    for (const item of sessions) api.update(item.row,{density:density.value})
  }
  search.oninput = ()=>{ syncList(); rows.scrollTop=0 }
  search.onkeydown = e=>{
    if (e.isComposing || e.keyCode===229) return
    if (e.key==='Escape') { e.preventDefault(); search.value=''; syncList(); reveal(current) }
    if (e.key==='Enter' || e.key==='ArrowDown') {
      e.preventDefault()
      const found = [...rows.querySelectorAll('[data-key]')].find(line=>
        !line.hidden && !line.closest('[inert]') && (line!==parent || group.inert || !query()))
      if (found) {
        const item = sessions.find(s=>s.line===found)
        if (e.key==='Enter') select(item)
        else focusRow(item)
      }
    }
  }

  const choices = $('choices'), choose = $('choose')
  function menu(open) {
    choices.hidden = !open
    choose.setAttribute('aria-expanded',String(open))
    if (open) choices.firstElementChild.focus()
  }
  function create(identity) {
    menu(false)
    const item = {id:'new-'+(++serial),title:'新建对话 '+serial,identity,
      clients:identity==='Director'?[]:[identity],status:'未启动',text:'',
      context:'Work　 /　 '+identity,messages:[[identity,'新对话只保留本地草稿，尚未启动执行。']]}
    mount(item,$('created'))
    $('created').prepend(item.line)
    select(item)
  }
  $('new').onclick = ()=>create('Director')
  choose.onclick = ()=>menu(choices.hidden)
  for (const button of choices.children) button.onclick = ()=>create(button.textContent)
  choices.onkeydown = e=>{
    if (e.key==='Escape') { menu(false); choose.focus() }
    if (['ArrowUp','ArrowDown'].includes(e.key)) {
      e.preventDefault()
      const index = [...choices.children].indexOf(e.target)
      choices.children[(index+(e.key==='ArrowUp'?2:1))%3].focus()
    }
  }
  for (const type of ['focusin','pointerdown']) document.addEventListener(type,e=>{
    if (!e.target.closest('.create')) menu(false)
  })

  const simulate = $('simulate')
  simulate.onmousedown = e=>e.preventDefault()
  simulate.onclick = ()=>{
    if (simulate.getAttribute('aria-disabled')==='true') return
    simulate.setAttribute('aria-disabled','true')
    simulate.textContent = '等待回复…'
    setTimeout(()=>{
      ime.status = '已回复 · 仅 B 版通过'
      ime.hint = ''
      ime.messages = [['前端 · Codex','迟到的测试仅适用于 B 版，C 版仍待核实。']]
      api.update(ime.row,{status:ime.status,hint:ime.hint})
      if (current===ime) renderConversation()
      simulate.textContent = '复查已回复'
    },1800)
  }
})()
