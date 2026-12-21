// 本轮只处理内置的合成快照。位置以来源版本内的段落和句子为单位。
const materials = {
  work: {
    project: 'Work', title: '输入框', version: 'C', task: 'WK-42', section: '回车行为',
    lines: [
      ['前端 · Codex', '建议回车发送，用 Shift + 回车换行。'],
      ['交互验证 · OpenCode', '建议回车换行，用发送按钮提交，减少误发。']
    ]
  },
  atlas: {
    project: 'Atlas', title: '搜索页', version: 'A', task: 'AT-18', section: '搜索建议',
    lines: [
      ['前端 · 搜索页', '输入关键词时，显示最近使用过的搜索条件。'],
      ['键盘操作', '用方向键选择建议，按回车打开搜索结果。']
    ]
  },
  late: {
    project: 'Work', title: '输入框自动测试', version: 'B', task: 'WK-42', section: '迟到报告',
    lines: [
      ['自动测试 · 昨天运行，今天送达', 'B 版的发送与换行用例均已通过。'],
      ['覆盖范围', '本次未覆盖中文输入法的候选词确认。']
    ]
  },
  paper: {
    title: '提取与记忆', version: '2', section: '论文 · 第 3 段',
    lines: [
      ['实验结果', '隔天回忆时，先尝试默写的一组记住了更多概念。'],
      ['实验条件', '两组的总学习时间相同，测试只考查概念名称。']
    ]
  },
  blog: {
    title: '理解先于回忆', version: '1', section: '博客 · 第 5 段',
    lines: [
      ['课堂观察', '遇到陌生问题时，先读例题的学生更容易解释解题步骤。'],
      ['观察条件', '这次练习允许查阅笔记，没有安排延迟测试。']
    ]
  }
}

function find(query, project = '') {
  return ['work', 'atlas'].filter(key => {
    const m = materials[key]
    const terms = [m.project, '前端', m.title, m.version + ' 版', m.task, m.section].join(' ').toLowerCase()
    return (!project || m.project === project) &&
      query.toLowerCase().trim().split(/\s+/).every(word => terms.includes(word))
  })
}

function excerpt(key, index) {
  const m = materials[key]
  return {
    id: key + '-' + m.version + '-' + index,
    source: [m.project, m.task, m.title].filter(Boolean).join(' / '),
    version: m.version,
    position: m.section + ' · 第 ' + (index + 1) + ' 句' + (m.project ? ' · ' + m.lines[index][0] : ''),
    text: m.lines[index][1]
  }
}

// 与 textarea 一致，使用 UTF-16 偏移。只建议候选，是否移动由人决定。
function locate(value, word) {
  const start = value.indexOf(word)
  if (!word.trim() || start < 0 || start !== value.lastIndexOf(word)) return null
  return [start, start + word.length]
}

if (typeof module !== 'undefined') module.exports = { find, excerpt, locate }
