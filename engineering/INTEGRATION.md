# P0 证据与 P1 设计怎么一起看

本人满意的范围仅为**侧栏列表的视觉表现**。当时看到的版本尚未锁定。普通对话底部输入框 ChatComposer 仍由 #9 打磨。预览、菜单、阅读区和整页均需分别试用。设计文档可按候选资料审查，产品采纳看具体行为和实际版本。已确认的架构取舍以 [ADR 0002](decisions/0002-local-handoff.md) 为准。

## 组件验收与局部复验

按[三层计划](DELIVERY.md)从[复验索引](../ui/acceptance/INDEX.md)找到试用入口。工单号标出样例来源，待分工的样例不授予写权。#13 桌面产品沿用 D13，#9 的 D29–D31 是另一套原型。先按工单和完整提交找回当时的入口，再比较相同操作。每次保留一组现状和候选、各自正常和中断路径、实际结果及一个需要本人判断的取舍。

在 #50 工作树根目录执行。首条命令和单元测试已接入 `ui/check.cjs`，由本地与 CI 的 `npm test` 执行。干净检出只校验随库登记、依赖及生成结果，不读取其他分支。

```sh
python3 -I -B ui/acceptance/check.py
python3 -I -B ui/acceptance/check.py --changed TaskRow
python3 -I -B ui/acceptance/check.py --sources --pending
git work quiet visual --dir .
```

- `registry.json` 保存标识、来源、入口、场景、例外、观察文件、使用关系、技术结果与独立复核。改动前用 `--changed` 预查影响。TaskRow 只连带 TaskBrowse，ChatComposer 只连带 ChatSwitch。共享规则变更沿实际使用关系展开。
- `sources.json` 固定来源提交和 Git 文件对象。仅本地用 `--sources` 检查对象、#9 组件来源和 #23、#24 契约，并与本机分支已提交版本比较。缺对象、锁定内容不符或观察文件变化时要求核对。它看不到未提交或尚未获取的更新。先到 #9 根目录运行 `python3 -B engineering/p0/D/sync/sync_ui.py --check`，核对 UI-INBOX、TaskRow.json 和 ProjectRow.json。来源有变先复测，再手工按 `git rev-parse 提交:文件路径` 更新记录，不自动追认。
- `--pending` 读取登记关联的 relay 反馈。只列待复验范围，不代原提出方签回。新增跨会话问题按[协作流程](COLLABORATION.md)登记并绑定组件。原方须对目标实际 HEAD 复验，正式放行仍用 `git work relay gate`。#23 的 Esc 路径单独保留。
- `decisions.json` 只追加本人原话、适用范围、决定和可核对的版本。无法定位时保留空版本。通过必须另有明确依据，不允许用技术测试替代。共享规则还需第二场景实测及本人对推广范围的确认。只用 `python3 -I -B ui/acceptance/check.py --render > ui/acceptance/INDEX.md` 重建索引，复查差异。脚本不更新决定或认可截图。

### 本地无头对照

先按[无干扰规范](QUIET.md)准备 Chrome 和本树锁定的 Playwright 依赖。确认本机有可信的 #9、#23、#24 提交后，在 #50 根目录执行 `WORK_QUIET=1 CI=1 node ui/acceptance/sidebar.cjs`。脚本在临时目录内分别还原固定版本与本机分支版本，禁用外部请求，在同一浏览器、浅色、减少动态效果下比较项目下六条会话行。宽度为 1240、390 和 320。尺寸须一致，不得横向溢出。圆角抗锯齿偶见 10 个像素相差一级，容许最多 32 个像素、每通道差值最多 1。差异留在新目录。相同提交的比较只验证可重复性。

另按 #9 的 HANDOFF.md 在原工作树运行 workspace 下的 check-lists、check-preview、check-composer、check-scenarios 和 check-same-chat 五个 .cjs 脚本。分别核对键盘与 Esc、预览中断、合成组字和反向选区、草稿与权限、迟到回执和未知不重发。真实输入法、读屏和本人试用另记。技术对照未验证外部服务或真实派发。

## 从原型走到产品前要验证什么

| P0 场景 | P1 候选领域 | 判断依据与产品边界 |
| --- | --- | --- |
| D31 在同一对话 A → B → A，旧目录和回执一起到达 | #41 对话、#42 环境、#43 执行、#48 事件 | 旧目录不能恢复旧选择或发送权。只更新原消息和尝试，保留新草稿。原型做过离线演练，桌面 v1 没有普通消息发送命令 |
| C3 未订阅端也能追加输入，E5 与 E6 的共享条件不同 | #42 环境、#43 执行、#45 协调 | 读历史、订阅、恢复、单写和进程存活分别核实。核对交还按 requestId、returnId 和修订。运行已受理不能证明原工具收到。未知不补发 |
| D 的会话与任务列表、G 的退回和重开 | #38 总体、#44 项目、#45 协调 | 任务和对话可多对多。列表分组不能推出从属或授权。退回后取消须显式重开。G 的 Esc 问题另按 #23 处理 |
| B 的版本与 F 的迟到报告，H 的同名材料 | #46 材料、#47 交付、#48 事件 | 同名或同版号不能代替来源和对象身份。旧报告只读，处理结果只归当时的版本。真实文件换版和删除待 #15 |
| D20 至 D25 列表行预览 | #13 本地工作台、#50 候选补丁 | 只从已读取的本地报告显示详情。验证键盘、窄窗和原位返回。排版、触发方式和页面是否采纳由本人另判 |

## 按版本取回研究和演练

在仓库根目录用 `git show 提交:路径` 读取固定文件。首次克隆如缺对象，先从同名远端分支获取。下表保留来源，不把实验二进制或脚本接入应用构建。取用时从对应目录的 HANDOFF.md 核对复跑、隔离与未测项。

| 任务 | 来源分支和提交 | 目录与用途 |
| --- | --- | --- |
| #6 | p0/6-a-desktop · 4b01461 | engineering/p0/A，桌面宿主、内嵌核心、固定布局对照，动态池尚未实现 |
| #7 | p0/7-b-records · bd1d96b | engineering/p0/B，SQLite 证据与重开 |
| #8 | p0/8-c-codex · 72d4545 | engineering/p0/C，真实二进制与模拟模型、审批归属 |
| #9 | p0/9-d-experience · 6b79d1a | engineering/p0/D，workspace/trial.html 是列表试验，scenarios.html 是十情景，same-chat.html 是 D31 |
| #10 | p0/10-e-references · e01ef70 | engineering/p0/E，参考项目与跨客户端实验 |
| #11 | p0/11-f-validation · 631daf0 | engineering/p0/F，故障与独立回归 |
| #23 | research/23-task · 73f6f98 | prototypes/task，行预览 Esc 尚未通过 |
| #24 | research/24-project-files · 9cbd889 | prototypes/project-files，项目与材料定位 |
| #25 | research/25-chat-session · 3057c1e | prototypes/chat-session，延期保留，不恢复开发 |

## 分开记录本人反馈

每条记录写清入口和提交、原操作、期望、实际结果及本人结论。改变布局或焦点时只复核相关页面。涉及归属、授权、保存、失联或副作用时，向对应领域登记可复现案例，并由原提出方复验。见[跨会话反馈](COLLABORATION.md)和[阶段条件](STAGES.md)。设计合入、体验通过、开放真实接口与进入 P2 分开决定。
