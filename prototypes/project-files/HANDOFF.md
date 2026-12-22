# Project / Files · D2 项目行

[直接试用 ProjectRow](row.html) · [来源记录](ui/ProjectRow.json) · [R2 材料与引用](index.html)

## D2 · ProjectRow 修订 P2

本人对 P1（`5954d32`）的反馈是间距过大、固定灰底容易认错当前项、应称 Project 列表，并希望靠近 Codex 侧栏，按需查看会话的 Harness 和关联任务或工单。以下调整仅对应 D2。本轮未改变 R2 入口，P2 待本人试用与独立审查。

1. 在 Work 下移过「输入框的回车行为」和「验证中文输入法」。时间分别换为 Codex · WK-42 和 OpenCode · #128。点击后灰底跟随会话，移开后恢复时间。Tab 或 Shift+Tab 也能逐行查看。
2. 点击 Work 收起再展开，保留所选会话。展开归属 Work 的「前端」，移过「输入框 C 版的两份意见」。空间不足时显示浮签，完整保留原题。项目的「材料」入口和收展互不触发，Esc 原位返回。

默认项目行从约 48 像素调至 32 像素，会话从约 34 像素调至 28 像素。文件夹旁的箭头只表示展开状态，项目名没有选中灰底。右上角可调整项目提示与材料入口的显示方式。子列表试样由 row.js 和 row.css 提供，只模拟选择与关联提示。未在本组件实现聊天或变更 D3。没有读取真实资料。

P2 保留 API 1 和下方的两个回调，脚本修订号为 P2。current 属性仍可用于宿主的语义标识，组件不再据此绘制灰底。#9 接入时请分别对照项目行和宿主子列表，单独加载 project-row.js 不会导入模拟会话。本轮 ui/ProjectRow.json 的 confirmation 仍为空，暂无阻塞决定。

静默测试先在旧版复现标题不符。首轮逐条检查发现最长的会话名需要 133 像素，行尾并排只余 120 像素，增加浮签后复测 11 条均可读。三档宽度检查行高、悬停切换、键鼠交替、单项选中与焦点，额外缩至 380 像素高检查滚动。截图目录 `/var/folders/vd/fl75jlcn239cvhx64534dzwh0000gn/T/work-visual-nh6r1x3m`，可对照 row-320-start.png、row-320-session.png 和 row-390-overflow.png。未测真实触控、系统输入法、读屏、其他浏览器和整体联试。

## 历史 · ProjectRow 修订 P1（5954d32）

本地直接打开 row.html。项目和会话均为合成样例，刷新重置。P1 是项目行的首次修订号。本轮仍属 P0-H / #24。

1. 点 Work 收起三条会话。移到同名「前端」的 Work 或 Atlas 上看提示，点击项目名只展开对应会话。点「材料」分别看到输入框和搜索页，Esc 或「返回列表」回到材料按钮，展开状态与滚动不变。
2. 用 Tab 找到末尾的长项目名，按 → 看完整标题与会话，再按 ← 收起。Enter、空格也可切换。Tab 到同一行的「材料」，回车打开，Esc 后继续 Tab，焦点应正常前进。

只打磨项目行。项目名与展开方向常显，同名增加简短归属。提示和按钮预留空间，避免悬停时挤动目标。代价是长标题较早截断，主动展开后可看全。精简时指针悬停或行内聚焦露出材料，非精细悬停设备保留按钮。当前项目由宿主指定，与哪些项目展开相互独立。暂无阻塞决定，待试用材料入口是否容易找到。

### #9 接入（P1 原始约定，P2 差异见上）

参考 D1 T6 实现 `e2d7ada`、局部确认记录 `9c32b40` 和 #9 `9237c7d`。按指定 T6 的 288 像素栏、13 / 11.5 像素字级、灰阶、间距与减少动效对照。D1 工作副本中的 T7 调整不在本次依据内。独立试样与后续宿主共用 [project-row.js](project-row.js)，无运行时依赖。#9 登记建议为 `root: prototypes/project-files`，`watch` 包含 row.html、row.js、row.css、project-row.js，`uses` 为空。登记、联试和稳定版由 #9 维护。

经典脚本可重复加载，导出 `window.WorkProjectRow = {api: 1, revision: 'P1', css, create}`。宿主可用 CSSStyleSheet.replaceSync(api.css) 后加入 ShadowRoot.adoptedStyleSheets，再把返回的 div 和独立会话列表放进同一根。示例调用如下。

```js
const row = window.WorkProjectRow.create({
  id: 'work-ui', title: '前端', scope: 'Work', hint: '输入框 · 2 个会话',
  expanded: false, current: false, density: 'compact', controls: sessions.id,
  onToggle(open, id, button) {
    sessions.hidden = !open
    button.setAttribute('aria-expanded', String(open))
  },
  onMaterials(id, button) { showMaterials(id, button) }
})
```

- id 为稳定项目标识，title、scope、hint 都是纯文本。scope 用来区分同名，空标题回退「未命名项目」。controls 可选，提供同一根内子列表 ID。按钮标识为 `data-action="toggle"` 与 `data-action="materials"`，互为同级。宿主不应给外层另绑整行切换。
- current 对应展开按钮的 aria-current，expanded 对应 aria-expanded。组件只发请求，宿主更新原按钮属性和列表可见性，无需重建节点。density 支持 compact（默认仅标题）、peek（显示提示）、always（常显材料），可原位更新 row.dataset.density。
- [试样宿主](row.js) 独立提供静态会话与材料。展开时仅按需滚动以露出会话。材料打开前聚焦触发按钮，利用原生 dialog 关闭时返回，避免异步回调抢走后续 Tab。打开材料不读取目录、不授予权限，未接入 D3。

### P1 证据与来源维护

下方复测命令现在先运行 [项目行检查](check-row.cjs) 再回归原 R2。项目行在无头 Chrome 1200×820、390×680（减少动效）、320×568 通过。空白页重复加载、独立 ShadowRoot、文本与回调隔离、键鼠、合成组合事件、同名、长标题、材料返回与滚动均通过。初测出现关闭后快速 Tab 被抢回、底部展开看不到第一项，已补回归并修复。R2 三项逻辑与四档界面通过，页面外部请求为零。规范版本 `9e88d9b`，原任务基线不变。仓库测试 41+2 项通过。截图位于 `/var/folders/vd/fl75jlcn239cvhx64534dzwh0000gn/T/work-visual-mf1wizex`，项目行文件以 row- 开头。未测真实触控、系统输入法、读屏、其他浏览器及 #9 整体联试。

每次改动随实现更新 ui/ProjectRow.json、脚本修订号、对应测试和此记录。变更后 confirmation 恢复 null，只有本人明确确认具体修订与范围后才单独记录。D1 的局部确认不延伸至 D2。待独立审查与本人验收。

## R2 · 材料与引用独立入口

[直接打开原型](index.html) · [工单 #24](https://github.com/wht981/work/issues/24) · [协调 #9](https://github.com/wht981/work/issues/9)

浏览器直接打开本目录的 index.html。材料、对话、更新和报告都是本页合成样例。无需服务和运行时安装，刷新会重置所有编辑、引用和版本。请勿输入真实材料。

## R2 · 同一来源的撤销按钮

#9 对首版 `a8afe3bd9fe0bdfb278d40ab52de7418dafaf73f` 的联试反馈指出，两份 C 版意见的撤销按钮同名。新回归在首版查到三项只有两个不同名称。R2 沿用现有预览，用出处、版本、句序和报告者区分按钮，聚焦时标出整条原句。

1. Work / 前端 → 勾选 C 版两句 → B 版迟到报告勾选第一句 → 预览。按三次 Tab 到 B 版，按 Enter 撤掉。焦点应回到 C 版的 OpenCode。
2. Shift+Tab 到 Codex，按空格撤掉。焦点应留在剩下的 OpenCode。带回对话，点「查看对话引用」，只应看到 C 版第 2 句「建议回车换行」。
3. 再撤掉最后一句，焦点应落在「继续选句」。按 Esc，点「取消并返回」，重开引用，仍应只有 OpenCode 原句。

四档无头测试均通过上述路径，验证了可访问名称、焦点、选中条目背景和复开后的内容。未用真实读屏软件试听。R2 待独立审查和本人验收。

## 两条试用路线

1. **项目内**。窄窗先点「查找材料」。在两个“前端”里选 Work 的输入框 C 版，点「查看 B 版迟到报告」→「回原处」。B 的通过记录只适用于 B，C 仍待核实。原稿选中“两个会话”，可立即续写。也可先选 Atlas，看到搜索页后按 Esc 改选。项目只筛选候选，目录始终未授权。
2. **无项目学习**。论文、博客各点一句 →「预览引用」→ 撤掉一项 →「带回对话」。原文选区恢复，页首显示引用数，可在下方「查看对话引用」复核唯一一句的来源、版本和位置。可撤至零。未选内容和其他场景的对话不会带入。

再试一次版本变化。在输入框 C 版点「模拟原稿更新」，再「回原处」。核对 v1 选区与 v2 高亮，主动定位或继续旧稿。选区为空、找不到或有多个匹配时只能回旧稿或从新版开头手动找。v2 是触发时给当前文字增加一段的独立快照，之后在 v1 的编辑仍留在 v1。切换两版不会合并文字。

按需档默认展开两份建议。切到完整档可查原话与失联调查，精简档仍保留版本风险。查询框内按下方向键、回车可打开首项。Esc 逐层退出预览、报告、详情和列表。「回原处」直接返回，改过勾选时「取消并返回」丢弃未带回的选择。切换两个场景分别保留草稿和选句。

## 取舍与下一步

先按句选取，每条引用带来源、版本、段落或报告内的位置及原句。这样撤掉一条时很容易看清还剩什么，代价是不能只取半句。建议本人先试论文与博客的对照，观察是否需要自由截取。暂无阻塞决定。跨组件交接可核对 [model.js](model.js) 的 excerpt 返回值，仅作示例。没有定义公共接口。

工作树 `/Users/hotan/.codex/worktrees/d-project-files/work`，分支 `research/24-project-files`，基线 `ea649bc5d8ef6cb7afd4c943bb3b995161a6e550`。共同情景和 D4 只读参照 #9 的 `981cb5f0bdf369e0197766fa2e29678af9e296af`。请按最终提交核对。

## 复测

在工作树根执行。依赖只用于测试，本机已离线安装。新环境需本机 Chrome，按模块锁文件安装依赖。

```sh
npm ci --prefix prototypes/project-files --ignore-scripts --no-audit --no-fund
git work quiet test --dir prototypes/project-files
git work quiet e2e --dir prototypes/project-files
git work quiet visual --dir prototypes/project-files
git work test
git work quality
```

- Node 25.5.0、Playwright 1.58.2、Chrome 159.0.8154.108。3 项逻辑测试通过。无头流程与截图均通过 1366×850、820×650、390×760、320×568。检查同名纠正、空结果恢复、键盘与合成组合事件、跨宽度切换、方向与滚动、草稿焦点、引用撤销及取消、B/C 并选警告、重新定位及拒绝歧义。重新加载恢复合成初值。
- 首轮长文样例在新增段落重复选句，按设计拒绝定位。改用唯一选句，另测重复时回旧稿。窄窗报告入口移到 C 版状态下方，自动检查入口位于底栏之上。
- [检查脚本](check.cjs) 使用仓库 withPage。每个尺寸新建无头非持久上下文，关闭后由静默执行器清理临时根。仅加载本地四个原型资源，未观察到页面外部请求，不监听端口，不读取用户材料。截图由 visual 单独留存，路径见执行输出。R2 历史本机证据 `/var/folders/vd/fl75jlcn239cvhx64534dzwh0000gn/T/work-visual-c5rfx043`，聚焦状态见各宽度的 same-source.png，可重跑生成。
- R2 重跑 git work test 通过 38+2 项，git work quality 通过，仓库尚无根应用。同步最初离线，送审前已在线复核主线仍为 ea649bc。
- 未测系统输入法、真实切窗、触屏设备、其他浏览器、持久化及真实授权。无目录访问、检索索引、真实会话、模型调用或发送能力。仅验证材料选择，未接入相邻组件。
