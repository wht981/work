# core/src/project · 项目、任务与多对多关联（#67 / P2-F）

## 模块边界

- 稳定约束 项目和任务的关系由本域登记，执行授权和参与资格分别归派发与协作。
- 当前实现 任务关系的增删和版本核对走 domain.rs，存储保留关系修订。
- 演化条件 若加一种关系要同时修改多个写入口，核实是否需要独立的关系规则模块。
- 入口 `domain.rs#set_task_link`
- 反例 `tests.rs#set_task_link_noop_stale_replay_reused`

设计依据 #44（`design/api/domains/project/`），公共类型复用
`handoff::api::project`（ADR 0009），不另建公共类型。

## 覆盖

实现 `contract.json` 全部 14 个动作：ReadProject、CreateProject、
ChangeProject、SetProjectLink、ReadTask、CreateGoal、CreateTask、
SetTaskDependency、ChangeTask、ReadTaskLinks、SetTaskLink、
TransferTaskLink、PreviewRemoval、ConfirmRemoval，以及 ProjectChanged、
GoalCreated、TaskChanged、TaskLinkChanged 四类事件（存于
`project_events`，`ProjectDomain::events()` 供 #73 投影与本模块测试）。

## 运行测试

```sh
sh core/src/project/run_tests.sh
```

脚本备份 `core/src/lib.rs`（mktemp + trap 恢复，开头非干净则拒绝），
临时追加 `pub mod project;` 后执行
`sh app/cargo.sh test --locked --offline -p records`。

## 边界与接线（#74 核对）

- 存储：`init(&Connection)` 幂等 DDL，全部表以 `project_` 前缀；不开
  第二个数据库文件或连接，集成时在 Core 的同一连接、接入事务内调用。
  方法不嵌套事务，写动作各自一个事务，由档案唯一核心串行调用。
- 权限端口：`EndpointAccessPort` 核对 TaskLink 端点（Chat/User/Bot）
  的可见/可写，缺省 `DenyAllAccess` 全拒；权限事实归 #70/#71。
- 目标端口：`TargetCatalogPort` 核对 Chat/Source 的存在、修订与可用
  状态（Task 目标本地核对），缺省 `NullTargetCatalog` 查不到即 denied；
  事实归 #66/#68。
- 验收端口：`DeliveryEvidencePort`（F4/F 行）核对交付、任务归属、
  版本、标准、有效决定及各自修订。缺省 `NoDeliveryEvidence` 一律
  Unsupported：提交、完成、退回写入拒绝，任务停留在原阶段，绝不标记
  完成。#74 用 #72 的 delivery 接口实现该端口。
- 参与关系：User/Bot × Project 由协调域 `SetParticipation` 唯一维护
  （relay 44-45-project-membership），`SetProjectLink` 拒绝 User/Bot
  目标（invalid）。项目成员视图由 #71 投影提供，ReadProject 不含成员。
- Bot/Director 协作业务逻辑归 #71，本模块不实现。

## 错误名语义映射（ADR 0009 errorMapping）

`Failure::candidate()` 是项目域 README 原文候选名，`canonical()` 给
canonical 线上码：项目域 `conflict` = 旧修订 → `revision_mismatch`，
`reused` = 同号换参 → `request_mismatch`（与 chat/coordination 语义
互换，按含义映射）；`ambiguous` → `target_mismatch`，`cycle` →
`invalid`，`unsupported` → `capability_missing`，`unavailable` →
`temporarily_unavailable`，`denied` → `not_permitted`，
`interrupted`/`unknown` → `outcome_uncertain`。`basis`/`paused`/
`blocked` 是等待类提示（nonErrorCandidates），`canonical()` 返回
None，接入层按等待状态展示，不作为错误。

## 语义要点

- 修订幂等：同号同参重放返回首次提交结果，同号换参报 reused，旧修订
  即使同值也报 conflict；同值新请求零副作用（无修订推进、无事件）。
  权限核对先于去重，撤权后重放不披露原结果。
- 关联双端：TaskLink 唯一键 (taskId, targetKind, targetId)，解除保留
  递增修订防止旧窗口重建；解除后同请求重放不复活，新建是新修订。
  TransferTaskLink 一笔完成两端（原端降相关、新端设负责），两条事件
  共用 changeId、各有独立修订与 eventId，任一端冲突整笔回滚。
  关系变化不推进任务阶段修订。项目关系修订取该次项目修订。
- 状态机：pending/active/review/completed/cancelled 按 README 表迁移；
  退回（returned）仅在 review 可接手；退回后取消不能直接 start
  （invalid），须显式 reopen 清旧依据（保留归档位）再凭新依据接手；
  终态重复操作拒绝且零写入（relay 50-44-cancelled-restart）。
- 移除：PreviewRemoval 返回短期 previewId（默认 300 秒，绑定修订与
  影响快照）；ConfirmRemoval 重查修订与影响，过期/变化报 conflict，
  未处置阻塞项报 blocked。移除项目只结束组织关联；删除任务先处置
  子任务与被依赖项，关系失效逐对给事件。
- PreviewRemoval 契约分类 read/read 但会登记预览行：与 events 域
  `events-read-mutates` 同类，状态变化限于视图派生，不写业务事实。

## #74 集成后状态（2026-12-25 补充）

- 12 张表全部以 `project_` 前缀命名：原 7 张无前缀表改为 `project_projects`、`project_tasks`、`project_goals`、`project_task_goals`、`project_task_dependencies`、`project_task_links`、`project_task_link_history`，不再与 `002.sql` 的 `projects`/`tasks` 撞名。新 `Project.id` 为 `prj-N`、`Task.id` 为 `task-N`，初始不导入 `002.sql` 旧种子行；ID/交付关联口径见 `compose/README.md` 第 2 节。DDL 已并入 `core/migrations/004.sql`，模块已正式根注册。
- 窄端口接线：`DeliveryEvidencePort` → `compose::DeliveryEvidenceAdapter`（调 `DeliveryApi` 不开事务只读 helper，在 project 写事务内可用）；`TargetCatalogPort` → `chat_chats`（含墓碑过滤）与 `files_sources`；`EndpointAccessPort` → 当前会话权限绑定的 `ProjectAccessAdapter`（不共享可变 actor 槽）。
- 非阻塞修复与口径固定：`ConfirmRemoval` 预览过期/归属核对移入 `self.write` 的 `requestId` 去重**之后**（同号重放在预览过期后仍返回首次结果，新请求号报 `conflict`）；`read_project` 的关联列表与 `PreviewRemoval`/快照 `references` 按 `EndpointAccessPort.visible` 过滤；撤写权限后 `SetTaskLink` 同号重放因权限检查先于去重而拒绝。归档未包含且显式按 id 精查时：`read_project` 返回 `Failure::Denied`（不提供存在性细节），`read_task` 返回空列表 `Ok(vec![])`——两者均不泄露被过滤内容，口径已用测试固定。
