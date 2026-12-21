# P0-D · 交互体验与协调

## D7 · 左栏的会话与任务页签

[直接试用](workspace/index.html) · [14 秒左栏近景](workspace/tabs.mp4) · [页签与队列测试](workspace/check-director.cjs) · [#9](https://github.com/wht981/work/issues/9)

```sh
open -a "Google Chrome" /Users/hotan/.codex/worktrees/p0-d-experience/work/engineering/p0/D/workspace/index.html
```

本人用截图明确页签应放在既有左栏。这一版撤掉右侧浮窗，保留「新建会话」和「搜索」。两枚文件夹形页签共用原列表区域，选中项与内容连成一片。另一项露出图标，悬浮显示名称，移走收回。切换左栏不替换主区内容。窄窗先点左上角打开侧栏，可直接点小页签。

### 两条路线

1. 写半句草稿，选中几个字。悬停左栏「会话列表」旁的清单图标，移开再点它。悬停另一侧的会话图标，点回会话列表。两张列表各自记住滚动位置，按 Esc 继续写。也可用左右键切换已聚焦的页签。
2. 在「任务列表」点「模拟交付」，将鼠标停在队列上两秒后移开。新结果排到第二位，采纳首项后可见它前移。点「全部任务」再切到看板。快速查看队列时不用离开对话，打开完整看板多一次点击。

### 验证和接续

沿用 D6 复跑命令。`check-director.cjs`、`check.cjs` 在 1360×840、960×680、390×740 和 320×568 无头 Chrome 通过。验证页签归属、展开收回、悬浮不切换、列表位置和滚动、长标题、键盘、减少动态效果、草稿反向选区、队列延后插入、改序、暂缓、验收与看板。已检查桌面和窄窗截图，实录含页面内指针标记，已抽帧和完整解码。仅本地文件请求，已清理隔离的测试档案。保护和静默检查 41 + 2 项通过，`git work quality` 通过，未建根应用。

仅用本地合成数据，刷新重置。未测实体触屏、系统输入法、Safari 和真实 Agent。未调动其他三个会话，待独立审查与本人试用。下轮先看折叠页签是否容易发现。旧版实录保留，D5、D6 页面链接现指向 D7。

分支 `p0/9-d-experience`，任务基线 `e0341d11ca1b000a43853b5f1812c8a70ca1d73e`，从 D6 `a814eeb75474d45ebeba74e764a8d07df51a4cc4` 继续。使用离线规范快照 `7dcc048ee8a63c4d78b22356697fe04bcb8ca615`，与本机 main 及 origin/main 一致。修订 SHA 见交付回复。

---


## D6 · Director 浮动队列

[直接试用](workspace/index.html) · [21 秒操作实录](workspace/director.mp4) · [交互测试](workspace/check-director.cjs) · [#9](https://github.com/wht981/work/issues/9)

```sh
open -a "Google Chrome" /Users/hotan/.codex/worktrees/p0-d-experience/work/engineering/p0/D/workspace/index.html
```

### 两条试用路线

1. 在输入框写半句话，选中几个字。将鼠标依次悬停在右侧机器人脸下的两个图标上，移开再点 Session List。悬停查看长会话全名，滚动后切到 Task List，再切回来。点另一个会话，左上角后退可回到原来选中的文字。也可用 ⌥ / Alt + J、方向键和 Esc。
2. 打开 Task List，点底部「模拟交付」，把鼠标停在一行上约两秒。交付到达后移出列表，观察新结果如何插到首项之后。打开首项 WK-42，查看两份建议，采纳一份后按 Esc。WK-43 进入后台，刚到的结果前移。悬停其他行可把它提到最前，首项的时钟可暂缓，再从下方恢复。按 Esc 收回。

### 本轮取舍

根据本人反馈，只有列表类型占一个 Tab。Project 仍在原侧栏，原任务列表和看板保留。机器人脸可收放最近使用的列表。窄窗改为输入框上方的横向图标。名称随悬浮出现，点击才展开整份列表，避免路过就遮住正文。截断标题浮出全文，邻行位置不动。

Director 用同一批合成数据演示协调。首项优先呈现能解除依赖的选择，同一决定只占一行。新交付保留首项，进入第二位。人工调整可以改变顺序。指针或键盘焦点还在列表内时延后插入。下方独立展示后台运行和暂缓项，全部任务仍从看板检查。此排序只用于试验，没有真实调度、授权、跨项目数据访问或持久化，刷新重置。下一轮观察新结果固定排第二是否符合实际注意力分配。

### 复测与接续

从专属工作树根目录运行，沿用已有 Playwright 和 Chrome。

```sh
export WORK_MAIN="$(git work root)" WORK_QUIET=1 CI=1 PORT=0
export NODE_PATH="$(npm root -g)/@playwright/cli/node_modules"
cd engineering/p0/D/workspace
mkdir -p .tmp
export TMPDIR="$PWD/.tmp"
node --check director.js && node --check workspace.js && node check-director.cjs && node check.cjs
```

两套脚本在 1360×840、960×680、390×740、320×568 无头 Chrome 通过。覆盖名称展开和收回、图标位置、长标题、列表切换和滚动恢复、悬停延后插入、合并验收、解除阻塞、人工调整、暂缓及恢复、反向选区和焦点。960 宽的组件检查启用减少动态效果。原工作台回归包括看板、版本、退回、模拟中文组合输入和本地路由。已抽查截图，实录用页面内指针标记显示操作位置，抽帧和完整解码通过。仅本地文件请求，临时档案已隔离清理。

本轮未测真实 Agent、系统输入法、触屏设备、Safari 或长期队列，不代填本人验收和独立审查。只改 #9 及其交接，未调动另外三个会话。分支 `p0/9-d-experience`，任务基线 `e0341d11ca1b000a43853b5f1812c8a70ca1d73e`，从 D5 `f1847cc6211efab7badb47a5b599ffc95d776051` 继续。按主线缓存 `7dcc048ee8a63c4d78b22356697fe04bcb8ca615` 执行。`git work test` 41 项 Python 和 2 项 Node 通过。`git work quality` 通过，仓库未建根应用。D6 提交见交付回复，D5 入口已更新到 D6，原录屏保留。

---


## D5 · 方案 C，项目下展开会话，任务单独查看

[打开工作台](workspace/index.html) · [20 秒操作实录](workspace/tour.mp4) · [交互复测](workspace/check.cjs) · [#9](https://github.com/wht981/work/issues/9)

```sh
open -a "Google Chrome" /Users/hotan/.codex/worktrees/p0-d-experience/work/engineering/p0/D/workspace/index.html
```

### 两条试用路线

1. 在「交互体验与协调」输入一行草稿，选中几个字。点「确定输入框的回车行为」，从关联会话进入「长文本交互验证」。点左上角后退，直接继续写。展开 Atlas 可以浏览另一个项目的会话，不会挤走当前讨论。
2. 点侧栏「任务」，把全部项目切到 Work，点「看板」。打开 WK-42，比较两份建议和 B、C 两版，再采纳其中一份。按 Esc 回看板，WK-43 会移到「进行中」。再按一次 Esc 回原稿。也可以从「待我处理」暂缓或写意见退回。

### 改了什么

试用反馈集中在拆开的三个组件难以看出项目、会话和任务之间的关系。这一轮只在 #9 做一套可连贯操作的工作台。保留 D4 和第一轮协调稿，未调动其他会话，未整合或修改 #23、#24、#25 的成果。

- 项目展开只显示会话。会话可以独立存在，普通消息不生成任务。点输入框左下角的加号可创建任务，勾选同一项目中参与讨论的多个会话。一个会话也可关联多项任务。
- 任务入口默认显示全部项目，切换列表和看板沿用相同筛选。悬停或键盘聚焦项目行后，可直接进入该项目的任务。集中处理方便跨项目验收，单看某个项目多一步筛选。本轮用这个取舍检验默认入口是否顺手。
- 详情可以跳转到会话。只有会话路由选择器模拟切换 Agent、客户端和模型，不会改写旧消息和验收报告的来源。B 版报告即使迟到，也不能用于验收 C 版。采纳影响任务状态和依赖，原型本身的回车键仍用于预览消息。

### 复测和边界

在专属工作树根目录运行。页面直接从本地打开，不需端口或安装依赖。复测使用本机已有的 Chrome、Playwright 和隔离临时档案。

```sh
export WORK_MAIN="$(git work root)" WORK_QUIET=1 CI=1 PORT=0
export NODE_PATH="$(npm root -g)/@playwright/cli/node_modules"
cd engineering/p0/D/workspace
mkdir -p .tmp
export TMPDIR="$PWD/.tmp"
node --check examples.js && node --check workspace.js && node --check check.cjs && node check.cjs
```

无头 Chrome 在 1360×840、960×680、390×740、320×568 通过。检查了项目展开、会话跳转、草稿及反向选区、项目筛选、两种视图任务编号一致、版本和差异、采纳后解阻、暂缓和退回、多会话新建任务、新建项目和会话、模拟路由、中文组合输入模拟、换行、发送预览、搜索及刷新重置。仅请求本地文件，无页面异常。初测发现任务视图切换后键盘焦点丢失，修复后四档复跑通过。检查了桌面及窄窗截图，实录抽帧并完整解码通过。

全部示例、状态变更和回复均在本页内存中模拟，刷新重置。未连接 GitHub Issue、真实 Agent 或文件系统，未测跨应用接续、原生输入法、实体手机键盘和 Safari。旧原型未修改，本轮没有回归 D4。下一步先看从会话找到任务、从看板回到原稿是否顺手，再决定默认任务范围。没有代填独立审查或本人验收。

分支 `p0/9-d-experience`，任务基线 `e0341d11ca1b000a43853b5f1812c8a70ca1d73e`，从上一轮 `981cb5f0bdf369e0197766fa2e29678af9e296af` 继续。按本地规范快照 `7dcc048ee8a63c4d78b22356697fe04bcb8ca615` 执行，和本机 main、origin/main 一致。`git work test` 保护 41 项与静默 2 项通过，`git work quality` 通过，未建立根工程，未运行根应用检查。本轮提交 SHA 见交付回复。

---


## 组件协调 · 第一轮

[共同设计原则、组件关系与试验场景](COMPONENTS.md) · [D4 可试入口](face/index.html)

本人要求 #9 继续协调设计，分三个会话独立试验。已从 #9 的子工单列表核对 [Task #23](https://github.com/wht981/work/issues/23)、[Chat / Session #25](https://github.com/wht981/work/issues/25)、[Project / Files #24](https://github.com/wht981/work/issues/24)，创建时均为开放、P0、无阻塞、可领取。三个新模块分别在 `prototypes/task/`、`prototypes/chat-session/`、`prototypes/project-files/`，避免写入 #9 的固定范围。各自以 main `ea649bc5d8ef6cb7afd4c943bb3b995161a6e550` 启动，通过本地 Git 只读查看本轮设计稿。#9 仍基于下方 D4，既有原型未改。

本轮核对了相对链接、工单对应目录、GitHub 父子关系、里程碑和阻塞，保护测试 38 项、静默测试 2 项通过。只更新文档，D4 浏览器结果见下，未重测界面。三个组件的试用、跨组件互通与独立审查均待后续验证。下一步按共同场景核对各自交付的入口、实际 SHA、可见差异和恢复路径。独立验收与本人决定另记。

---

## D4 · 同一段对话，按需展开

[直接试用 Director](face/index.html) · [16 秒实录](face/director.mp4) · [原工作台](index.html) · [#9](https://github.com/wht981/work/issues/9)

```sh
open -a "Google Chrome" /Users/hotan/.codex/worktrees/p0-d-experience/work/engineering/p0/D/face/index.html
```

### 两条试用路线

1. 点「演示动效」，看小脸、缩略图、卡片、对话小窗、主页再收回。中途点一下就能接手。自己试时，点「插图」→ 缩略图 →「提修改意见」，在草稿里选几个字，点右上斜箭头进入主页。按两次 Esc 逐级退回，再点小脸，确认草稿和选区还在。点输入框左下的 Codex 可换模拟路由。
2. 选中正文按 `/`，写「为什么水纹先消失」，按 ⌘ 或 Ctrl 加回车。鼠标移到回复上，或用键盘聚焦回复，观察浅色的来源。通过右上调节按钮切换信息量，也能发送「只看重点」「显示全部」「恢复默认」。按 Esc 回原文，试试能否直接继续阅读。

### 反馈与取舍

本人希望 Director 能按注意力需要逐层展开，半 Chat 和完整会话复用主页。默认「按需」让深色文字承担主要内容，输入时露出快捷键，查看回复时补充路由。「精简」藏起说明和来源，「完整」常显来源、时间、Agent、客户端和模型。三档是这次试验的取值。正常到达只提示，只有手动演示会自行进入主页。窄窗里小窗会盖住一部分原文。

D3 的输入框已换成常驻的本地 [主页](index.html) 实例。小窗和主页共用同一个编辑器、会话记录、路由和发送逻辑。按样例及选中文字区分主对话草稿。正文摘录限前 240 字，相同摘录会共用草稿。切到看板或项目会话再缩回时，回到原先的 Director 主对话。项目、任务及会话关系沿用旧样例，本次未作定案。

所有正文、插图、消息、任务和回复均为合成样例，偏好短句用本地规则识别。刷新后清空。没有接入真实客户端、执行 CLI、训练偏好、发消息或生成新图。未测真实系统输入法、实体手机软键盘、Safari、跨应用悬浮、长期使用和不同阅读材料。尚无独立审查或本人验收。下一轮先看默认模式下路由出现的时机，以及小窗收回后能否不找位置就继续写。

### 复核记录

分支 `p0/9-d-experience`，工作树 `/Users/hotan/.codex/worktrees/p0-d-experience/work`。任务基线 `e0341d11ca1b000a43853b5f1812c8a70ca1d73e`，基于 D3 `e0114c9182c8dd0965b188de5f05643a250c28b5` 修订。D4 SHA 见交付回复。两次同步均使用离线规范快照 `ea649bc5d8ef6cb7afd4c943bb3b995161a6e550`，与本机 main 及 origin/main 一致。保留共享保护。

从专属工作树根目录复跑。使用已有 Playwright 与 Chrome，临时档案隔离，无需启动服务。

```sh
export WORK_MAIN="$(git work root)" WORK_QUIET=1 CI=1 PORT=0
export NODE_PATH="$(npm root -g)/@playwright/cli/node_modules"
cd engineering/p0/D
mkdir -p .tmp
export TMPDIR="$PWD/.tmp"
node --check work.js && node --check face/face.js
node check.cjs
node face/check.cjs
```

Chrome 159 无头实测通过，两个脚本均退出 0。组件覆盖 1440×900、1024×710、390×760、320×568。验证插图、进度、消息、专注、演示中断、减少动态效果、键盘切档与短句切档、模拟中文组合输入、OpenCode 与模型选择、放大缩回与重开、原文滚动、笔记焦点及反向选区。页面请求只指向本地文件。发现按需来源在键盘聚焦时仍透明、切完整档后最后一条回复被遮住、320 宽选择器截断模型名，已分别修复并复测，抽查截图。实录由静默浏览器按正常时间操作，已抽帧及完整解码。原主页回归覆盖 1440×900、900×640、390×740、320×568，包括版本、冲突、迟到交付及草稿恢复。

仓库检查使用 `git work doctor`、`git work test`、`git work quality`，38 项保护测试和 2 项静默测试通过，未建立根工程，未运行根应用检查。旧版记录与录屏保留在下方，D3 的入口现已更新到 D4。

---

## D3 交付版本与位置

[直接试用组件](face/index.html) · [9.5 秒动效实录](face/face.mp4) · [回归脚本](face/check.cjs)。原 D2 工作台保留在下方，两个入口独立。分支 `p0/9-d-experience`，工作树 `/Users/hotan/.codex/worktrees/p0-d-experience/work`，任务基线 `e0341d11ca1b000a43853b5f1812c8a70ca1d73e`。修订基于 D2 `39e75cf0cd5429490b33c559c49a9b93deea2a35`。D3 SHA 见交付回复。

```sh
open -a "Google Chrome" /Users/hotan/.codex/worktrees/p0-d-experience/work/engineering/p0/D/face/index.html
```

### 如何验收

1. 点顶部「演示动效」，看同一个白色外壳从两只眼睛展开成小图提示、插图卡片和输入框，最后收回。演示中可直接接手操作。点「插图」重新触发，点缩略图 → 提修改意见，写几个字，Esc 收起，再点小脸续写。⌘ / Ctrl + 回车只在本页显示模拟回执。
2. 在文末笔记中选择几个字，打开提示或小脸再按 Esc，直接续写。也可选中正文按 `/` 插问，Esc 恢复原选段。对比「后台任务」的短时进度环、「消息」的短句和「专注」下的小点。需要仔细核对的内容等人主动展开。

### 本人反馈与取舍

针对 D2，本人要求逐个组件验证。以人的理解和注意力连续性为先。D3 只验证小脸，沿用白色平面、轻外影与胶囊眼。正常到达不会自动展开大卡或聚焦，演示按钮可单独走完整链路。插图和消息约 10 秒后收起，进度约 5 秒后收起。鼠标停留或键盘进入时保留当前状态。这些时间、位置和尺寸均是待试参数。D3 未获本人验收，未作独立审查。

更一般的场景是人在主要材料中工作，临时处理一个旁支，再回原处。`readingHost` 负责返回点和主动选取的摘录，助手只负责提示、展开与草稿。正文插问只引用所选前 240 字。试验只使用合成文章、本地绘制的湖面插图和模拟消息。未读取外部文档或聊天，没有真实发送。刷新清空。多材料、博客、Tutor、侧栏和原文批注均未实现。跨材料接入时需再验证材料身份、版本、锚点、独立草稿与授权范围。

### 验证与交接

从专属工作树根执行。沿用 D2 已安装的 Playwright 和 Chrome，指定主工作树读取已核对的静默测试工具，未覆盖共享 Hooks 或合并分支。运行用临时档案，自动退出。无头检查命令如下。

```sh
cd engineering/p0/D/face
mkdir -p ../.tmp
export TMPDIR="$(cd ../.tmp && pwd)" WORK_MAIN=/Users/hotan/Repositories/work
export NODE_PATH="$(npm root -g)/@playwright/cli/node_modules"
WORK_QUIET=1 CI=1 PORT=0 node check.cjs
```

Chrome 在 1440×900、1024×710、390×760、320×568 检查出现、卡片、编辑、键盘提交、反向选区、笔记焦点、正文选段与滚动、专注静默、演示中断、减弱动效与零外部页面请求。初测发现输入层可见性延迟导致无法立即键盘提交，修正后复测。早期长时间测试在浏览器已退出后仍等待，终止了本轮残留的测试进程并清理专属档案。最终逐个尺寸使用独立浏览器，以 Playwright 时钟推进等待时间，全部输出 OK，退出码 0，临时档案已清理。实录由无头浏览器按正常时间截取组件区域，已抽帧并完整解码。任务分支保护测试 24 项、主线静默工具测试 2 项通过。旧分支 doctor 提示规则版本滞后，核对主线 5c40839 的 doctor 通过，使用现有保护。

未测系统中文输入法、实体手机键盘、Safari、外部窗口焦点和长期常驻。窄窗展开会覆盖一部分正文。独立复核优先试「读到一半完全忽略提示」和「插问后继续写」，观察是否仍要回找原句。无需要本人先决定才能继续的阻塞。下一轮只根据实际反馈调整组件。

---

## D2 多会话工作台与轮流验收

## 交付版本与位置

- [#9](https://github.com/wht981/work/issues/9) · D2 · `p0/9-d-experience`
- 工作树 `/Users/hotan/.codex/worktrees/p0-d-experience/work`，主线基线 `e0341d11ca1b000a43853b5f1812c8a70ca1d73e`，D2 提交见交付回复。
- [直接打开原型](index.html) · [20 秒实录](walkthrough.mp4) · [浏览器回归](check.cjs)。无需安装或启动服务。

```sh
open -a "Google Chrome" /Users/hotan/.codex/worktrees/p0-d-experience/work/engineering/p0/D/index.html
```

全部为合成场景。对话、任务、交付、测试与本人操作只在本页内存模拟，刷新清空。未读取历史聊天、连接 Harness、调用模型、创建真实工单或发送反馈。演示视频只录制本地原型画面。

## 两条试用路线

1. **主对话旁临时验收**　在主对话选「前端 / OpenCode」，发送一句模拟询问。切换到 Codex，写半句，按 ⌥ / Alt + 回车。看 WK-42 的差异，给一份报告提修改意见或退回，按 Esc 直接续写。再次打开后查 B 版迟到的英文测试，C 版仍没有自动测试。优点是原对话可见，代价是抽屉遮挡右侧内容。
2. **看板集中验收**　点「模拟交付」，看一张卡进入待验收。点「待我验收」，打开 WK-42，选「交互验证」并采纳，WK-43 解除阻塞。点「下一项」暂缓草稿提示，Esc 回到输入位置。再次点「待我验收」取消筛选，打开 Agent 全景核对负责人。优点是能同时看积压与依赖，代价是离开对话正文。

也可点「派任务」，选项目、Agent、Harness、模型，新卡出现在进行中。看板上的「模拟交付」推进当前项目范围最后加入的进行中任务，悬停可见目标。要指定某张卡，打开详情点「模拟 Agent 交付」。退回普通交付会重新进入进行中，下一次交付递增版本。WK-42 两份报告共用 C 版，一个退回不替另一份作决定。

## 本人反馈与设计取舍

D1 `20bb41b2019a03adfd78bf1a088bd9e80eb539b6` 未获本人认可。反馈指出缺少主对话的多 Harness 路由、项目会话、Agent 总览、类似 Multica 的工作看板和克制的动态反馈。D2 据此重做，用相同任务贯穿各视图。动画只跟随操作，可随系统减弱动效。没有调阅已归档或删除的对话。D2 待独立审查及本人试用。

- [Work 路由设计](../../HARNESS.md)区分 Agent、执行环境和模型。参考 [Orca](https://github.com/stablyai/orca) 的多客户端入口，每次模拟发送记录所选三项。只用本条消息，不迁移上下文。回复是预设任务摘要，模型菜单仅为示意。
- 参考 [Multica](https://github.com/multica-ai/multica) 的指派与验收方式，按 [Work 共同用语](../../../design/CONTEXT.md) 用任务做卡片。对话不自动上板。编号是本地模拟标识，不要求绑定 GitHub Issue。阻塞有具体依赖，失联单列未知，验收和执行结束分开。
- 为方便这轮比较，默认打开看板。建议先保留对话里的显式派发，避免闲聊变成积压。是否以看板为长期默认入口可等本人体验后再定，不阻塞后续独立复核。

## 验证与交接

从专属工作树根运行。使用本机预装 Node 25.5.0、Playwright 1.60.0-alpha-2026-04-14，临时档案隔离，原型无运行时依赖。

```sh
cd engineering/p0/D
mkdir -p .tmp
export TMPDIR="$PWD/.tmp"
export NODE_PATH="$(npm root -g)/@playwright/cli/node_modules"
node --check work.js && node check.cjs
```

- Chrome 159.0.8154.108 在 1440×900、900×640、390×740、320×568 全部输出 OK。实际检查桌面、窄窗和录屏。修正主对话误显示看板筛选器，增加回归断言。无页面外部请求或脚本错误。录屏 20.4 秒，已抽帧查看并完整解码。
- 验证主对话切换 Harness、同名项目独立草稿、普通消息不派工、派发与退回重交、采纳解阻、断线和旧版晚到、暂缓及恢复、键盘操作、反向选区、长文滚动、焦点与中文合成输入。仓库 24 项保护测试通过，quality.py 通过，根应用未创建。
- 未测实体手机、系统中文输入法候选窗、Safari、读屏、跨重启恢复及真实客户端。未比较真人处理速度。下一位请对本轮 SHA 复跑上述两条路线，尤其检查在不同项目间切换后的输入位置、版本和反馈对象。未推送或开 PR。
