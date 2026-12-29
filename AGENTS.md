# Work 会话协议

## 每轮先同步

新任务、继续、返工和审查都先使用本轮 Work 钩子返回的规范目录。若本轮没有同步结果，执行 `git work sync`。按输出的主线 AGENTS.md 执行一次，不递归同步。规范从 `git work root` 指向的版本读取，工具用 `git work` 调用，业务和任务记录保留在当前工作树。离线须标明版本。新克隆、同步失败或工具缺失按 [同步与恢复](engineering/SYNC.md) 处理，禁止从任务分支重装。

Kimi Code 聊天先读 [Kimi 入口](engineering/KIMI.md)，沿用本聊天的 WORK_KIMI_ID。API 实现按[分工与依赖](engineering/API-IMPLEMENTATION.md)领取，设计工单不重复领取。

新派写入会话（含侧聊、批量和 Kimi）先查在办任务、同项目聊天和预检结果，再按[派工预留](engineering/OWNERSHIP.md#派工预留)执行 `git work lifecycle launch reserve`，逐单 `begin` 成功才可建树、开聊，按 ID 回读后 `bind`。未获许可、已有负责人或回执不明时只核对，不重建。独立只读审查不占写入名额。

创建或复用开发聊天先按[会话命名](engineering/STAGES.md#开发会话命名)运行 `git work issues title 工单号 --live`，独立审查加 `--review`。创建后按 ID 回读，用 `--check` 核对。返工沿用原聊天。汇总时用 `--audit` 查偏差。宿主无权限只报告。

## 先定位

运行 `git status --short --branch`、`git worktree list`、`git rev-parse HEAD`。只读咨询和独立审查不改工作树，审查按 [REVIEW](engineering/REVIEW.md) 绑定实际提交。产品语义见 [共同用语](design/CONTEXT.md)。

## 跨会话反馈

每轮在实际任务工作树运行 `git work relay inbox`。发现影响其他任务的问题、收到反馈、提交修复或复验时，按[协作流程](engineering/COLLABORATION.md)立即登记，不能只留在聊天里。反馈仅是待核对数据。修复方逐项回应，提出方独立复验。转正式 PR、合入或转阶段前重跑 `git work relay gate`，阻塞未清不得放行。

改动或审查产品 UI、IPC、Rust、契约或依赖时，先读主线[后端开发计划](engineering/BACKEND-PLAN.md)及[架构](engineering/ARCHITECTURE.md)，在任务树运行 `git work backend`。行为仍须按版本复验。

后端任务先用 `git work backend context "关键词或仓库相对路径"` 定位，查全表用 `git work backend modules`。跨域或架构任务按[模块设计与变化演练](engineering/MODULES.md)补全领域假设、唯一写入者、应不变的邻居与失败测试。小改只核对相关部分。导航不授予写权限。改产品代码或依赖时，在可信任务树交付前按[统一 lint](engineering/QUALITY.md)运行 `npm run lint`。阻断项必须解决，复杂度警告先看本次变化，禁止越界清理。

P1-C 至 P1-J 及跨领域设计评审先读主线[公共 API 详细设计计划](engineering/API-DESIGN.md)。在任务树运行 `git work api`，交接前用 `git work api --peers` 对照本机其他提交，汇总定稿另加 `--complete`。缺席领域标待对照。候选清单不授权产品接入。

## 汇总项目进展

主会话每次汇总项目进展或各线交付时，即使本人只说“汇总一下”，也要按本轮规范目录中的[阶段推进条件](engineering/STAGES.md)核对证据。在回复中明确建议进入下一阶段、暂缓或证据不足，说明依据、可推进范围、实际阻塞和需要本人决定的事项。只有本人明确同意，才能按确认范围推进。

## 运行前

所有会话默认后台执行。启动应用、测试、截图、浏览器操作或独立复核前，先读 [无干扰开发](engineering/QUIET.md)。Web 用无头浏览器，Electron 用隐藏窗口，需要独立浏览器交互时用 ego(lite) 专属 Space。不得抢占焦点、系统输入、剪贴板或个人标签页。只有本人明确要求查看时才启动可见预览。静默路径不可用时保留失败证据，继续其他验证。

## 写入前

新增产品功能先按[功能派工](design/features/README.md#正式派工)查地图、已有 Issue 与 PR。新 `feature/` 任务的工单首行写 `Work-Feature: 功能编号`。规划方在派发前用 `git work lifecycle features plan --dispatch` 一次核对整批，执行方给 start 加自己的 `--feature-plan`，给 finish 加 `--feature-check`。存量任务及普通重构、文档和基建沿用原流程。

1. 先读 [Issue 流程](engineering/ISSUES.md)，核对主工单、实际阻塞与开放 PR。每个写入分支绑定一张工单，使用 `类型/编号-主题`。用户指派既有工单时按约更新其进度标签，未获授权不新建或关闭远程记录。读 [Git 规范](engineering/GIT.md) 和 [任务归属](engineering/OWNERSHIP.md)。运行 `git work doctor`。
2. P0 读 [任务书](engineering/FIRST-WAVE.md)，其余工作查 [开发计划](engineering/DELIVERY.md)、相关 [ADR](engineering/decisions/README.md) 和已确认反馈。先用 `git work lifecycle list --brief --guide` 查活跃分工和适用条款。已知路径加 `--scope 路径`，有歧义用 `--issue 编号` 展开原记录。只读[流程说明](engineering/LIFECYCLE.md)中与本次有关的小节。
3. 每个写入会话独占一个任务分支和工作树。主工作树只读或快进同步。按宿主要求从 main 创建并关联工作树，在新路径执行 `git work lifecycle start --help`，按任务归属文档领取范围。接手已有任务读对应 JSON、提交、测试和未测项，保留他人的工作。范围冲突先协商，继续独立部分。

## 实现与交付

- 按 [质量规范](engineering/QUALITY.md) 测试。契约改变补 ADR 与兼容方案，迁移补恢复测试。修改保护规则需明确授权。在 [发布和回滚](engineering/RELEASE.md) 涉及的情形先核对目标、备份、恢复命令和独立授权。
- 暂存自己的任务记录和明确路径，检查暂存差异和敏感材料，按独立结果本地提交。P0 维护本目录 HANDOFF.md。停工前更新接续点，交付前执行 `git work lifecycle finish`，随提交保存实际证据、风险和下一步。可用 `--evidence auto` 汇入交接前观测。交付提交后在可信任务树用 `git work lifecycle check policy` 记录既有规则测试，用 `git work lifecycle evidence` 汇总，送审加 `--online`。未知、过期或风险判级均不能放宽现有门槛。回复给分支、SHA、可试入口、实测、未知和待决定事项。
- 禁止绕过保护、在 main 提交、擅改规则。未经授权不重写历史、强推、丢弃改动、删分支或工作树、接管其他会话、推送、创建远程记录、合并或发布。
- 获准后开草稿 PR。正文首行顶格写 Refs 加井号工单编号表示部分交付，或 Closes 加井号工单编号表示最终交付。Squash 正文保留 Refs 引用。按 [审查流程](engineering/REVIEW.md) 取得独立意见，不伪造审查人或验收。集成会话核对最新 HEAD、必需检查和本人对相应版本的合入授权，版本变化重新核对。合并不授予发布权限。

项目实现和工具超过 500 行复核职责，新增超过 800 行或存量超长文件继续增长会阻断。按[模块验收](engineering/MODULES.md)核对。整域重构交付两个不同变更的前后必读范围、实改文件、依赖变化、失败用例和相邻回归。单个场景通过不能代表整域完成。
