'use strict';
// All names, activity, reports and times are local examples.
const projects = [
  {id:1,name:'Work'}, {id:2,name:'Atlas'}, {id:3,name:'论文阅读'}, {id:4,name:'个人博客'}
];
const clients = {
  'Codex':['GPT-5','GPT-5 mini'], 'OpenCode':['Qwen3','DeepSeek V3'], 'Claude Code':['Sonnet','Opus']
};
const agents = ['Director','前端','交互验证','平台工程','研究助手','编辑'];
const sessions = [];
function session(project,title,agent=0,client='Codex',time='刚刚',question='',answer='') {
  const item = {id:sessions.length+1,project,title,agent,client,model:clients[client][0],time,
    draft:'',range:[0,0,'none'],scroll:0,messages:[]};
  if (question) item.messages.push({question,answer,agent,client,model:item.model,time});
  sessions.push(item);
  return item;
}
session(1,'交互体验与协调',0,'Codex','10:32',
  '工作台这边，还有哪些地方需要我确认？','有两个交互细节等你确认。建议先看输入框的回车行为，快捷键说明还在等这个决定。');
session(1,'输入框与快捷键',1,'Codex','10:24',
  '帮我看下中文输入法回车误发，只查原因，先别改。','候选词确认和消息发送共用了回车键。我建议选词期间只确认文字，其他时候回车发送，Shift + 回车换行。');
session(1,'长文本交互验证',2,'OpenCode','10:18',
  '长段落也适合回车发送吗？','试写两段笔记时，第一段末尾容易误发。我建议回车换行，⌘ / Ctrl + 回车发送。两种方案都要先处理中文选词。');
session(1,'草稿与光标恢复',1,'Claude Code','09:56',
  '切回来时怎么知道草稿还在？','草稿和光标都会原样保留。可以在会话名旁显示一支小铅笔，等发送后再隐藏。');
session(1,'桌面端连接排查',3,'Codex','昨天',
  '再核对一次输入法的事件顺序。','调查已经受理，随后连接中断。还没有结果，也没有自动重试。');
session(1,'组件视觉规范与窄窗口下的多会话切换、草稿恢复和键盘操作',2,'OpenCode','昨天',
  '窄窗口里怎么展示任务？','优先保留任务名和状态。次要信息放进详情，横向滑动可以浏览看板的其他列。');
session(2,'搜索页与筛选条件',1,'OpenCode','10:05',
  '提交搜索后条件还在吗？','A 版已经保留筛选条件。窄屏布局正在验证。');
session(2,'移动端导航',2,'Codex','昨天',
  '导航层级可以再浅一点吗？','我把收藏和最近访问合并到同一页，等你试用。');
session(3,'注意力与视觉感知',4,'OpenCode','昨天',
  '为什么远处的水纹先消失？','距离增加时，相邻的水纹在视野里更难分开，轮廓更大的白帆仍然清晰。');
session(3,'主动回忆的实验设计',4,'Codex','周一',
  '帮我找反方研究，明天给我对照。','先对照两组的练习时间和延迟测验，再比较记忆与迁移效果。');
session(4,'文章目录与排版',5,'Claude Code','周一',
  '把长文目录移到哪里合适？','桌面放在右侧，窄窗折叠到标题下。');
session(0,'周末的阅读清单',4,'Codex','昨天','这周想读点什么？','接着上次的问题，可以先读视觉和注意力的研究笔记。');
session(0,'关于个人知识库',0,'Codex','周一','怎么找回以前的思路？','先保留当时的问题和材料位置，之后再决定如何分类。');

const states = ['待开始','进行中','待验收','阻塞','已完成'];
const jobs = [];
function job(id,project,title,status,links,owner,body) {
  const item = {id, project,title,status,links,owner,body,held:false,history:[],rev:1};
  jobs.push(item);
  return item;
}
// One stable navigation key; the selected report supplies the visible task ID.
const HANDOFF_ID='manual-enter';
job(HANDOFF_ID,1,'确定输入框的回车行为',2,[1,2,3],1,'前端和交互验证对同一版提出不同建议。两份报告只需要你做一个决定。');
job('WK-45',1,'确认草稿提示样式',2,[1,4],2,'切换会话后，有草稿的会话在标题旁显示铅笔。发送后标记消失。');
job('DEMO-43',1,'更新快捷键说明',3,[2],5,'等待确定回车行为，再同步帮助文档。');
job('WK-44',1,'核对中文输入法事件',3,[5,2],3,'已受理后失联，运行结果未知。没有自动重发。');
job('WK-46',1,'适配窄窗任务布局',1,[6],1,'正在检查小屏滚动和操作按钮的可见性。');
job('WK-47',1,'整理深色模式色板',0,[6],2,'检查正文和辅助信息的对比度。');
job('WK-41',1,'恢复会话光标位置',4,[4],1,'切换会话时保留反向选区和输入位置。');
job('AT-18',2,'在搜索结果和详情之间切换时保留筛选条件',1,[7],1,'提交搜索后保留项目、日期和类型筛选。');
job('AT-19',2,'精简移动端导航',2,[8],2,'收藏和最近访问已合并，请核对新布局。');
job('RD-06',3,'对照主动回忆研究',1,[10],4,'比较两项实验的样本和延迟测验。');
job('BL-02',4,'检查长文目录',0,[11],5,'为不同屏幕选择合适的目录位置。');
job('RD-05',3,'标注空间频率示例',4,[9],4,'已标明低频轮廓和高频细节。');
const reports = [
  {author:1,choice:'回车发送',proof:'单行消息输入“收到”后，回车即可发送。换行使用 Shift + 回车。',diff:'Enter → 发送　Shift + Enter → 换行'},
  {author:2,choice:'回车换行',proof:'试写两段笔记时，第一段末尾容易误发。将发送改为组合键。',diff:'Enter → 换行　⌘ / Ctrl + Enter → 发送'}
];
