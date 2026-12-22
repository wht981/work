;(() => {
  'use strict'
  const api = window.WorkSessionRow
  const sheet = new CSSStyleSheet()
  sheet.replaceSync(api.css)
  const $ = id => document.getElementById(id)
  const draft = $('draft')
  const sessions = [
    {id:'enter',title:'输入框的回车行为',clients:['Codex','OpenCode'],status:'待决定',
      context:'WK-42　 /　 输入框 C 版', text:'如果两个会话都在等……',
      messages:[['前端 · Codex · CX-42','候选词确认后，下一次回车可以发送。'],
        ['交互验证 · OpenCode · OC-42','长消息容易误发，建议回车换行。WK-43 在等你的决定。']]},
    {id:'ime',title:'复查中文输入法',clients:['Codex'],status:'进行中',hint:'候选词确认',
      context:'输入框 C 版　 /　 Codex · CX-45',text:'',
      messages:[['前端 · Codex','正在检查确认候选词的那次回车。']]},
    {id:'reading',title:'切换后找回阅读位置',clients:[],status:'未启动',text:'上次读到第',
      context:'设计笔记　 /　 本地草稿',messages:[['我','回来时，能不能直接接着上次选中的那句话写？']]},
    {id:'focus',title:'调查焦点丢失的原因',clients:['OpenCode'],status:'结果未知',
      context:'调查 R-41　 /　 OpenCode · OC-47',text:'',
      messages:[['本地记录','受理后断线，还没有结果。切换到这里不会重发。']]}
  ]
  let current = sessions[0]
  let composing = false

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
    api.update(item.row,{current:true})
    renderConversation()
    draft.value = current.text
    draft.focus({preventScroll:true})
    draft.setSelectionRange(...(item.selection || [item.text.length,item.text.length,'none']))
    draft.scrollTop = item.scroll || 0
    draft.scrollIntoView({block:'nearest'})
  }

  sessions.forEach((item,i)=>{
    const host = document.createElement('div')
    const root = host.attachShadow({mode:'open',delegatesFocus:true})
    root.adoptedStyleSheets = [sheet]
    item.row = api.create({...item,current:item===current,hasDraft:!!item.text})
    root.append(item.row)
    $('rows').append(host)
    item.row.onclick = ()=>select(item)
    item.row.onkeydown = e=>{
      const index = {ArrowUp:i-1,ArrowDown:i+1,Home:0,End:sessions.length-1}[e.key]
      if (typeof index === 'number') {
        e.preventDefault()
        sessions[Math.max(0,Math.min(index,sessions.length-1))].row.focus()
      }
    }
  })
  draft.value = current.text
  renderConversation()
  draft.oninput = save
  draft.onblur = save
  draft.addEventListener('compositionstart',()=>{composing=true})
  draft.addEventListener('compositionend',()=>{composing=false; save()})
  draft.onkeydown = e=>{
    if (e.key !== 'Escape' || composing || e.isComposing || e.keyCode === 229) return
    e.preventDefault()
    save()
    current.row.focus()
  }
  document.querySelector('select').onchange = e=>{
    for (const item of sessions) api.update(item.row,{density:e.target.value})
  }

  // An arrival changes only this row, never the ordering, active chat or editor.
  const simulate = $('simulate')
  simulate.onmousedown = e=>e.preventDefault()
  simulate.onclick = ()=>{
    if (simulate.getAttribute('aria-disabled') === 'true') return
    simulate.setAttribute('aria-disabled','true')
    simulate.textContent = '等待回复…'
    setTimeout(()=>{
      const item = sessions[1]
      item.status = '已回复 · 仅 B 版通过'
      item.hint = ''
      item.messages = [['前端 · Codex','迟到的测试仅适用于 B 版，C 版仍待核实。']]
      api.update(item.row,{status:item.status,hint:item.hint})
      if (current === item) renderConversation()
      simulate.textContent = '复查已回复'
    },1800)
  }
})()
