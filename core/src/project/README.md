# core/src/project · 项目、任务与多对多关联（#67 / P2-F）

## 模块边界

- 稳定约束 项目和任务的关系由本域登记，执行授权和参与资格分别归派发与协作。
- 当前实现 domain.rs 核对关系修订，links.rs 保存关联，dependency.rs 独占前置图，plan.rs 和 readiness.rs 复用该图。
- 演化条件 若加一种关系需要改前置图，或调整等待条件需要理解交付验收，先复核是否混用了两种修订。
- 入口 `domain.rs#set_task_link`
- 反例 `tests/guards.rs#removed_pair_cannot_be_revived_by_a_stale_writer`

设计依据 #44（`design/api/domains/project/`），公共类型复用
`handoff::api::project`（ADR 0009），不另建公共类型。

## 从改动定位

| 需要修改的规则 | 先读 | 复验 |
| --- | --- | --- |
| 一对端点解除后重新关联、转移责任 | [domain.rs](domain.rs) 的 set_task_link、transfer_task_link | [失效修订与回滚](tests/guards.rs)、[双向查询](tests/links.rs) |
| 关联存取、变更历史与任务删除后的失效 | [links.rs](domain/links.rs) 的 Pair 与 Change | [双端转移](tests/transfer.rs)、[移除](tests/removal.rs) |
| 前置图、等待条件与任务移除阻塞 | [dependency.rs](domain/dependency.rs) | [前置成环](tests/dependency.rs)、[旧前置修订](tests/guards.rs) |
| 确认后整批拆分、加前置与防旧写 | [plan.rs](domain/plan.rs)、[dependency.rs](domain/dependency.rs) | [回边、双写和末笔回滚](tests/plan.rs) |
| 按范围读取可接手任务与阻塞原因 | [readiness.rs](domain/readiness.rs)、[transition.rs](domain/transition.rs) | [菱形、撤回验收与失败分支](tests/readiness.rs) |
| 项目、任务树与阶段 | [projects.rs](domain/projects.rs)、[tasks.rs](domain/tasks.rs)、[transition.rs](domain/transition.rs) | 项目参与身份和验收事实只读[端口](domain/ports.rs) |
| 预览和最终移除 | [removal.rs](domain/removal.rs) | 复核快照和阻塞条件，检查同号重放 |

所有命令沿用 [命令提交约定](domain/README.md)，由 journal.rs 提供单一写事务和请求去重。[records.rs](domain/records.rs) 只处理项目和任务行。关系修订属于端点对，依赖变更核对两个任务的修订，二者不能互换。

改动前后从哪里读、怎样注入故障及回退，见[两次变化演练](LOCALITY.md)。

## 覆盖

实现 `contract.json` 全部 14 个动作：ReadProject、CreateProject、
ChangeProject、SetProjectLink、ReadTask、CreateGoal、CreateTask、
SetTaskDependency、ChangeTask、ReadTaskLinks、SetTaskLink、
TransferTaskLink、PreviewRemoval、ConfirmRemoval，以及 ProjectChanged、
GoalCreated、TaskChanged、TaskLinkChanged 四类事件（存于
`project_events`，`ProjectDomain::events()` 供 #73 投影与本模块测试）。

## 运行测试

```sh
sh core/src/project/run_tests.sh --lib project::
```

当前主线已注册本域，脚本直接离线运行 records，未注册的历史版本仅在临时副本补注册。

## 手动拆分和就绪快照（#162）

从仓库根运行以下两组内存 SQLite 测试。第一组经原有单边接口建图，第二组用已确认的手工草案验证批量写入。

```sh
sh app/cargo.sh test --locked --offline -p records --lib project::tests::readiness
sh app/cargo.sh test --locked --offline -p records --lib project::tests::plan
```

1. 可信调用方先限定可读任务 ID 和步骤范围。`ready_tasks(ids, scope)` 返回图修订、去重并按 ID 排序的就绪集合和每个受阻任务的原因。空集合可只取修订。图修订取同一档案中最后一条 TaskChanged 的 seq，初始为 0。单边编辑、阶段、拆分和移除都会使旧图失效，其他独立任务的变动也可能要求重新预检。
2. 用 `ProjectDomain::task_plan(request_id, graph_revision)` 准备增量。已有任务用真实 ID 列入 existing。drafts 复用 CreateTask，其中 request_id 只作批内稳定键，同名任务各自保留。兄弟草案引用同一个现有父项和同一初始修订。父子树只表示拆分，等待父项完成须显式加边。`require(前置键, 后继键, scope, condition)` 只添加前置，解除沿用 set_task_dependency。
3. `validate_plan` 只读。可信宿主核对主体、写权限及本人对整份草案的确认后，调用 `apply_plan(actor, confirmed_ref, plan)`。确认引用用于回查，不能由客户端自报。提交在 journal 的同一笔事务中重查图修订、任务、目标、父项和所有范围的路径。缺节点、过期或成环在分配 ID 前拒绝，环路不暴露路径。任务、边、修订、事件和回执一起提交。回放返回首次键到 ID 的映射及当时修订，换参拒绝。出错先核对原请求，过期则重读、重新确认。
4. 成功后按真实 ID 重读就绪。自动候选限未暂停、未归档且可接手的任务（pending 或已退回的 review）。仅同一 scope 的直接前置阻塞该步骤。condition 保留解除条件描述，沿用已验证完成的判断，不执行文本。前置完成后每次读取仍经 DeliveryEvidencePort 复核交付或有效验收，撤回、换版或无法核实均继续等待，保留原阶段。证据可能单独变化，图修订相同也须重新查询。

以上是项目域本地方法，未增加 v0.1 动作、表或生产接线。D1 负责可信确认、可见范围和公共入口，D2 负责跨域场景。就绪不产生授权、占用、分派或 Chat 关联。停用自动消费后可继续使用手工建任务、编辑依赖和查询等待，已保存的图不需迁移。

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
