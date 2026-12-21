// Only this object is shared with the static page and the Node checks.
const ChatModel = (() => {
  const targets = {
    work: {
      label: 'Work / 前端', topic: 'WK-42 · 输入框 C 版',
      ref: {source: 'WK-42 · C 版报告 §2', text: '确认候选词时，回车不能同时发出消息。'},
      result: 'C 版还缺你的决定。前端建议回车发送，交互验证建议回车换行。WK-43 在等这一步。'
    },
    atlas: {
      label: 'Atlas / 前端', topic: '搜索页 A 版',
      ref: {source: 'Atlas · A 版报告 §1', text: '在搜索框里按回车，保留已选筛选条件。'},
      result: '搜索页 A 版已保留筛选条件，窄屏布局还没验证。'
    },
    paper: {
      label: '阅读助手', topic: '无项目 · 视觉认知',
      ref: {source: '视觉认知 · 第 3 版 §2.2', text: '当观察距离增加，原本能够区分的两道水纹可能逐渐合为一体。'},
      result: '离得越远，两道水纹在视野里靠得越近，眼睛就越难分开它们。'
    }
  }
  const entries = [
    ['work', 'Codex', 'CX-42', '前端方案 · C 版'],
    ['work', 'OpenCode', 'OC-44', '前端复查 · C 版'],
    ['atlas', 'Codex', 'CX-17', '搜索筛选 · A 版'],
    ['paper', 'OpenCode', 'OC-03', '阅读笔记 · 第 3 版']
  ]
  function routeFor(state, target, engine) {
    const last = state.sessions.find(s => s.target === target && s.engine === engine)
    return {target, engine, session: last?.id ?? 'new'}
  }
  function create() {
    const sessions = entries.map(([target,engine,id,title]) => ({target,engine,id,title}))
    const state = {sessions, chats: {}, runs: 0, network: 'online', late: false}
    for (const [key,title,engine] of [['work','输入框的回车行为','Codex'],['paper','水纹为什么会消失','OpenCode']]) {
      const route = routeFor(state,key,engine)
      const work = key === 'work'
      const initial = {...route, mode:'接续', refs: [{...targets[key].ref}],
        text: work ? '帮我看下中文输入法回车误发，只查原因，先别改。' : '这是什么意思？',
        reply: work ? '候选词还没确认时，回车也触发了发送。先让输入法处理这次按键。' : targets.paper.result,
        run: work ? 'R-40' : 'R-03', time: '昨天 16:20'}
      state.chats[key] = {key,title,route,history:[initial],refs:[],text:'',selection:[0,0,'none'],scroll:0,notice:''}
    }
    return state
  }

  function addRef(chat, ref) {
    if (!chat.refs.some(item => item.source === ref.source && item.text === ref.text)) {
      chat.refs.push({...ref})
    }
  }

  // The preview is an allowlist. It never copies a chat, material or previous grant.
  function plan(state, chat, route) {
    const {target,engine,session} = route
    if (!chat.text.trim()) throw Error('先写一句话')
    if (!targets[target] || (/前端/.test(chat.text) && target === 'paper')) throw Error('请先选择前端')
    if (!['Codex','OpenCode'].includes(engine)) throw Error('请选择执行环境')
    if (!['new','read'].includes(session) && !state.sessions.some(
      s => s.id === session && s.target === target && s.engine === engine
    )) throw Error('无法接续这个上下文')
    const refs = session === 'read' || target !== chat.key ? [] : chat.refs.map(ref => ({...ref}))
    return {text:chat.text, target, engine:session === 'read' ? null : engine, session,
      mode:session === 'read' ? '查看已有结果' : session === 'new' ? '新开' : '接续',
      refs}
  }

  function commit(state, chat, preview) {
    const {target,session,engine,text} = preview
    const current = plan(state,chat,{target,session,engine:engine || chat.route.engine})
    if (JSON.stringify(current) !== JSON.stringify(preview)) throw Error('草稿已变，请重新预览')
    const read = session === 'read'
    if (!read && state.network === 'offline') return false
    if (!read && Object.values(state.chats).some(c => c.history.some(
      m => m.unknown && m.target === target && (m.session === session || m.text.trim() === text.trim())
    ))) throw Error('上次已受理，结果未知。请先核实，未重复发送。')

    const message = {...current, time:'刚刚', reply:targets[target].result}
    if (!read) {
      const n = ++state.runs
      if (session === 'new') {
        message.session = (engine === 'Codex' ? 'CX-' : 'OC-') + (100+n)
        state.sessions.unshift({target,engine,id:message.session,title:text.slice(0,24)})
      }
      message.run = 'R-' + (100+n)
      message.unknown = state.network === 'lost'
      message.reply = message.unknown ? '已受理后断线，结果未知。请先核实，不会自动重发。'
        : target === 'paper' && /反方|明天/.test(text) ? '可以明天交一份反方研究对照。这里只保留提议，未创建任务或安排执行。'
        : target === 'paper' && message.refs.some(ref => ref.text === targets.paper.ref.text) ? targets.paper.result
        : '已收到这条消息' + (message.refs.length ? '和 ' + message.refs.length + ' 处选段' : '') + '。本次仅模拟回执，没有读取或修改文件。'
      if (target === chat.key && !/前端/.test(text)) chat.route = {target,engine,session:message.session}
    }
    chat.history.push(message)
    chat.text = ''
    chat.selection = [0,0,'none']
    if (message.refs.length) chat.refs = []
    return true
  }
  return {targets,create,routeFor,plan,commit,addRef}
})()
if (typeof module !== 'undefined') module.exports = ChatModel
