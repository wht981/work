# core/src/coordination · Bot、Director 与跨环境协作（#71 / P2-J）

设计依据 #45（`design/api/domains/coordination/README.md`、`contract.json`、`check.py`）及
`design/api/v0.1/` 的 COORDINATION、MESSAGING、OBJECTS、LIFECYCLE、CAPABILITIES、
COMPATIBILITY。公共类型全部复用 `handoff::api::coordination`、`handoff::api::execution`
（仅引用 `Run` / `ToolReturn` / `ReturnToolResult` / `ReconcileToolReturn`）与
`handoff::api::ApiError`，**不另建公共契约类型、不改 `contracts/`、不改 `core/src/lib.rs`、
不改 `core/Cargo.toml`、不改 `core/migrations/`**（ADR 0009）。

## 覆盖的契约动作与事件

10 个动作（effect/permission 严格为 `ReadCoordination = read/read`，其余 9 个均为
`write/write`）：

| 动作 | 领域实现与关键守卫 | 发出事件 |
| --- | --- | --- |
| `ReadCoordination` | 7 个 view：`participants`、`config`、`memory`、`impact`、`director`、`proposals`、`invitations`；权限先于对象读取。`config` 按 `can_read_bot_config`（默认 `object_visible(actor,"Bot",id)`，可由 #74 覆写叠加范围策略）裁剪，`targetRef` 不可见与不存在返回完全同形的 `not_permitted`，删除 Bot 仅返回不透明 id/修订/状态出处（`name`/`ownerId` 置空、不返回任何 `BotConfig` 版本或历史）；`proposals` 按 `proposal_readable`（`can_read_scope` + `object_visible(actor,"CoordinationProposal",id)`）过滤并裁剪越权 `evidenceRefs` 与不可读/撤权步骤 `inputRefs`（记 `evidence-trimmed`/`input-refs-trimmed` 缺口，不改库内原行）；`allowed` 按当前 view 与细粒度端口（`can_create_bot`/`can_write_scope`/`can_manage_bot`/`can_write_memory`/本人限制等）计算，不再只凭 coarse `write` 列全部写动作。分页按 `(updated_ms, stable_key)` + `updated_seq` 水位排序，游标为**服务端随机 token**（SQLite `randomblob(16)` 生成 `pc1-<32hex>`，存于 `coordination_page_cursor`，无客户端可编码的过期时间或位置字段），查无 token、跨 view/scope/target 不符或超过服务端 `expires_ms` 一律返回 `revision_mismatch` 要求重读。无外查 | 无业务事件（impact 预览与游标写入为派生视图状态，见 N6 说明） |
| `SaveBot` | 创建 `bot_id=None, expectedRevision=0`，`ownerId` 由核心绑定主体；修改核 `can_manage_bot`；配置草案解析并核 `duty` 非空、模型在 `harnessId` 下可归属（`BotConfigDraft` 为不绑定特定 Bot 的已核实配置模板，`configRef` 本身不含 botId，故不做 botId 归属绑定；跨 Bot 归属绑定用于 `MemoryDraft`）；内容变更追加不可变 `(botId, version)` 并推进 `configVersion`，仅改名不动配置版；同名/同模型不合并身份；配置变更使旧配置版本提议失效 | `ParticipantChanged(kind="bot")`（无变化不发） |
| `ChangeBotState` | `enabled` / `disabled` / `deleted`；停用暂停 Director（推进席位修订使旧角色修订失效）、提议转 stale、列出缺接手任务与在途 Run、保留在途 Run；重新启用重验配置与 `can_enable_bot`、沿用身份、旧提议不复活、不补发积压；删除须先停用、有效未过期 `impactRef` 预览且影响修订/指纹未变、已解除所有 Director 席位、无未处理责任与自动化、**无在途 Run（`inflight` 非空时 `can_delete=false`，新鲜预览报 `write_lock_held`，预览后新增在途等依据变化报 `revision_mismatch`）**；终态 `deleted` 不可变回 `enabled` 或 `disabled`，不可复活，配置与记忆内容不可再读出 | `ParticipantChanged`（bot/memory/participation）、`DirectorChanged`、`CoordinationChanged` |
| `SaveTeam` | 创建绑定 `ownerId=actor.userId`，改名核 `can_manage_team` 与修订 | `ParticipantChanged(kind="team")`（无变化不发） |
| `SetParticipation` | 仅 `User/Bot × Team/Chat/Project` 六种组合；分别比较 `containerRevision` 与关系 `expectedRevision`；`present=false` 保留行与修订防旧窗口重入；同值不重复建边；不写 `TaskLink` | `ParticipantChanged(kind="participation", targetRef="SK:SID\|CK:CID")` |
| `ChangeBotMemory` | `save`（省 `memoryId`）/ `correct`（必填 `memoryId`+`draftRef`）/ `delete`（必填 `memoryId`、禁传 `draftRef`）；`MemoryDraft.bot_id` 必须非空且等于目标 `req.bot_id`（跨 Bot 草稿或不完整绑定直接拒绝、零写入）；校验版本化未撤回且可读的 `sourceRef`、范围/用途交集、到期瞬间失效；删除与撤源立即置 `contentRef=None` 并清 `coordination_memory_cache` | `ParticipantChanged(kind="memory")` |
| `SetDirector` | `(userId, scopeRef)` 唯一键，仅本人（`actorKind="user"`）且 `userId=actor.userId`；任命须启用中 Bot + 有效未来截止；退出同时清空 `botId`/`expiresAt` 且已有席位修订存续；**首次空缺→空缺（无席位行、`expectedRevision=0`、`botId=None`）幂等返回 `revision=0` 视图、不写行、不发事件、仍记 `requestId` 去重**；换任/解除使旧角色修订失效并将依赖该角色的 open/selected 提议原子转 stale；范围精确匹配不自动扩大 | `DirectorChanged`（无变化不发）、`CoordinationChanged` |
| `ProposeCoordination` | `originKind ∈ {tool,director,flow,local}`，`originRef` 必须经 `verify_origin` 可信核实；`botId` 与 `configVersion` 成对且等于当前版；依赖 Director 时核 `directorRevision`、Bot、服务对象 `(userId, scopeRef)` 与未到期席位；`chatId`/`taskId` 独立保存互不推导；`reason`/`impact` 非空；`inputRefs` 仅获准版本化可读引用；步骤期限不超提议且 `after` 限同草稿、拒绝缺失/自指/环（拓扑排序）；`uncertainty` 非空可存 open 但停在澄清；只存建议不建 Task、不启模型；`supersedesId` 取代时同一事务将旧 open 提议转 stale 并保留全部历史 | `CoordinationChanged`（新提议及被取代提议） |
| `SelectCoordination` | 仅本人；`open → selected` 或 `open/selected → withdrawn`；终态/已 stale 不可再变；过期或角色/配置快照失效时**先原子提交 `state=stale`、修订+1 与一条 `CoordinationChanged`** 再返回 `revision_mismatch`（首次落账失效发一次事件）；`select` 前复核无 uncertainty、具体目标与版本（不能凭受理回执填产物）、版本化可读输入（按库内原始 `inputRefs` 全量核权，视图裁剪不影响执行前守卫）、逐步与全链额度 `remaining>0`、有效交还范围——禁发时整笔回滚保持 `open` 零事件；不派发、不取消已派发尝试 | `CoordinationChanged` |
| `SetInvitation` | `(proposalId, actor.userId)` 本人修订，`expectedRevision` 对邀请修订（首次 0）；`notBefore` 合法时间戳；静音/最早提醒/未 open/已过期/暂缓或积压（端口）时显示“此刻无需打扰”；`record_invitation_prompt` 记录已提示的提议修订而不增邀请修订、不发事件，同一提议修订不反复打断；不动提议决定与草稿 | `InvitationChanged`（无变化不发） |

事件存于 `coordination_event`，同事务与事实/去重台账提交，含独立 `eventId`、`revision`、`at`，
无正文、理由或记忆内容。四类事件字段与 `handoff` 结构完全一致（`at` 沿用 #63 已登记的
事件信封偏差，不编造 `occurredAt`）。`events(db)` 遇到表内未知 `kind` 返回错误，绝不输出未知类型。

**提议可见性与 `Select` 口径（N-r2-2）**：`Select` 是提议本人动作，核 `user_id == actor.user_id` 与
`can_read_scope`；`proposals` 视图与 `link` 额外受 `object_visible("CoordinationProposal", id)` 约束；
#74 适配 `object_visible` 时对本提议 owner 本人应为 true，使视图/Select 口径一致。此外，本地交还去重
重放只重核 `read` 权限与 `can_read_scope`（N-r2-3）：纯本地镜像重放不重新查 `disclose` grant 或
`return_scope_allows`（与 #70 原生重放会重核 `disclose` 有差异，#74 如需对齐可在重放前加严）；项目成员
投影 `project_participation_projection` 调 `can_read_scope(actor, project_id)`（N-r2-4），#74 适配
`can_read_scope` 时须支持 Project `container_id` 形式的 scope 查询。

## 错误模型映射（ADR 0009 canonical 蛇形码）

| 语义 | canonical `code` |
| --- | --- |
| 身份未核实 / 宿主会话无效 | `sender`（零副作用） |
| `denied`（无权、不可见、目标不存在不区分） | `not_permitted` |
| `invalid`（字段/组合/状态迁移/自指/环/删除态变更） | `invalid` |
| `stale`（`expectedRevision` / `containerRevision` / 预览过期或变化 / 提议失效 / 游标不存在、过期或不匹配） | `revision_mismatch` |
| `conflict`（同 `requestId` 换参、换主体、跨操作同号、重复交还/跨步骤 `(runId,callId)` 重复交还） | `request_mismatch` |
| `clarify`（引用缺失或歧义、`impactRef` 缺/错、跨 Bot 草稿、交还目标绑定/原通道不符、缺具体版本/限额禁发） | `target_mismatch`（缺必填目标时 `target_missing`） |
| `expired`（时间到期瞬间失效） | `authorization_expired` |
| 来源撤回 | `authorization_withdrawn` |
| 未处理责任、自动化或在途 Run 占用 | `write_lock_held` |
| 交还、原 Run 未知或不可核实（禁止接管/补送） | `outcome_uncertain` |
| 持久化失败（整笔回滚） | `temporarily_unavailable` |

## 连接所有权、safe Rust 桥接与窄端口（#74 接线）

### `CoordinationDomain` 不持有连接引用（消除 E0502）

`CoordinationDomain::new(&facts)` **只保存 `&dyn CoordinationFactsPort` 与分页/预览 TTL 配置，不保存
`&Connection`**。所有本地方法显式以 `db: &Connection` 参数做**短借用**。对需要调用 #70 写桥接的
三个动作提供显式三段式 API。所有公开计划结构（`LinkStepRunPlan`、`ReturnOriginReady`、
`ReconcileReturnQueryPlan`）的字段均为**模块外不可见的全私有字段**（外部 crate 与 crate 内其他模块都
不能字面量构造或改字段），并通过内部拥有所有权的 `req`/`principal_key` 把预检批准的请求与主体冻结在
计划里；调用方跨阶段**无法传入替换的 `req`**（`run_bridge`/`commit` 根本没有外部 `req` 参数）：

**精确公开签名列表**（供 #74 与审查探针按此适配）：

```text
// LinkStepRunPlan getters（全私有字段）:
//   proposal_id(&self) -> &str, step_id(&self) -> &str,
//   child_run_id(&self) -> &str, parent_run_id(&self) -> Option<&str>
LinkStepRunPlan::apply_bridge(&self, exec: &mut dyn ExecutionCoordinationPort) -> CoordResult<()>
CoordinationDomain::link_step_run_precheck(&self, db: &Connection, actor: &ActorContext, now: &str, proposal_id: &str, step_id: &str, child_run_id: &str, exec: &dyn ExecutionCoordinationPort) -> CoordResult<LinkStepRunPlan>
CoordinationDomain::link_step_run_commit(&self, db: &Connection, actor: &ActorContext, now: &str, plan: &LinkStepRunPlan) -> CoordResult<StepRunLinkView>

// ReturnOriginReady getters: request_id(&self) -> &str, proposal_id(&self) -> &str, step_id(&self) -> &str
ReturnOriginReady::run_bridge(&self, actor: &ActorContext, now: &str, exec: &mut dyn ExecutionCoordinationPort) -> CoordResult<ToolReturn>
// ReturnOriginPlan = { Replay(StepReturnView), Ready(ReturnOriginReady) }（字段私有，仅可持有 precheck 产出）
CoordinationDomain::return_to_origin_precheck(&self, db: &Connection, actor: &ActorContext, now: &str, step_id: &str, req: &ReturnToolResult) -> CoordResult<ReturnOriginPlan>
CoordinationDomain::return_to_origin_commit(&self, db: &Connection, actor: &ActorContext, now: &str, ready: &ReturnOriginReady, tool_return: &ToolReturn) -> CoordResult<StepReturnView>

// ReconcileReturnQueryPlan getters: request_id(&self) -> &str, return_id(&self) -> &str
ReconcileReturnQueryPlan::run_bridge(&self, actor: &ActorContext, now: &str, exec: &mut dyn ExecutionCoordinationPort) -> CoordResult<ReturnReconcileOutcome>
// ReconcileReturnPlan = { Replay(ReconcileReturnView), Query(ReconcileReturnQueryPlan) }
CoordinationDomain::reconcile_tool_return_precheck(&self, db: &Connection, actor: &ActorContext, now: &str, req: &ReconcileToolReturn) -> CoordResult<ReconcileReturnPlan>
CoordinationDomain::reconcile_tool_return_commit(&self, db: &Connection, actor: &ActorContext, now: &str, plan: &ReconcileReturnQueryPlan, outcome: &ReturnReconcileOutcome) -> CoordResult<ReconcileReturnView>
```

调用顺序与不变量：

1. **precheck**（短借 `&core.db`）：权限/可见性/去重/冻结绑定/目标与版本检查（`link_step_run_precheck`
   另用只读 `exec.run` 做父链环检查），返回冻结了 `req` 与 `principal_key` 的拥有所有权计划（`precheck`
   返回后 `&core.db` 借用立即结束）。命中本地台账时直接返回 `Replay` 变体，调用方不调 bridge/commit。
2. **bridge**（完全不接触 `Connection` 引用，也不接收外部 `req`）：短块内创建持有 `&mut Core` 的桥接器，
   调 `plan.apply_bridge(&mut bridge)` / `ready.run_bridge(actor, now, &mut bridge)` /
   `query.run_bridge(actor, now, &mut bridge)`。`run_bridge` 第一行先核 `principal_key(actor)` 与计划冻结
   主体一致且主体 `verified`、含所需本地权限（`read`），不符立即返回 `not_permitted` 且桥接零调用；随后
   只用内置 `&self.req` 调桥接，并在返回后核对五元组（交还的 `runId`/`callId`/`reviewRunId`/`deliveryId`/
   `version`）或 `returnId`+`runId`+`callId`（核对）一致，不符在本地写之前报错。`apply_bridge` 保留
   `already_linked` 幂等短路，只用计划冻结的 `(child_run_id, parent_run_id)` 参数顺序调 `link_run_origin`。
3. **commit**（重新短借 `&core.db`）：第一行同样核当前 `actor` 与计划 `principal_key` 一致、有效权限与
   返回目标五元组/`returnId+runId+callId` 与冻结 `req` 一致（不满足直接拒绝，0 行写入、台账不污染）；
   随后在一个 SQLite 写事务内校验归属与 CAS（`link_step_run_commit` 核 `step` 存在、`step.proposal_id
   == plan.proposal_id`、提议存在及 `child_run_id` CAS；`return` 核 `return_by_call` CAS；`reconcile` 核
   `params`/指纹一致）后，用冻结 `self.req.request_id` 与 `self.params` 写入台账（键与哈希同源，绝不
   错位），冲突或重复提交按 `replayed=true` 幂等处理。若桥接在 #70 已成功而本地 commit 失败回滚，原
   `requestId` 重试经 #70 自身 `dispatch_request` 去重返回原 `ToolReturn`（不二次外发），`commit` 幂等补齐。

同时保留一键便利方法（`link_step_run` / `return_to_origin` / `reconcile_tool_return`，参数含 `db` 与
`exec`，签名未变），内部顺序复用同一三段式（`ready.run_bridge`/`commit` 内部自动用冻结 `req`），供不引用
同一 `Core` 的桥接器使用；对持有 `&mut Core` 的桥接器按上述三段式在纯 safe Rust 下编译运行、无 E0502。
`ExecutionCoordinationPort` 方法签名与首轮一致（`run` 仍返回 `Option<Run>`），`CoordinationFactsPort`
仅新增带默认实现的 `can_read_bot_config`（默认调用既有 `object_visible`），既有端口实现无需改签名；
`MemoryDraft` 含必填 `bot_id: String`。

### `ActorContext` 与受信内部缝边界（#74 必须遵守，对应审查 N6）

- `ActorContext` 必须由受信宿主会话构造并注入当前有效权限集合（撤权即移除权限字符串），`verified`、
  `actor_kind` 与 `permissions` 都是宿主信任声明。**#74 绝不能从页面 IPC 直接 serde 反序列化
  `ActorContext`**。`actor_kind == "user"` 时另经 `facts.verified_user(user_id)` 核实本地身份。
- `invalidate_source(db, now, source_ref)` 无 `actor` 参数即可清空来源记忆正文与缓存，是**受信内部缝**，
  #74 只能接在 #68/来源管理域已核实的撤源事件之后调用，**不得暴露为页面直接命令**。本地另在
  `coordination_meta` 记录 `revoked-source:<source>` 墓碑，防止目录缓存尚未刷新时再次新增。
- `ReadCoordination(view="impact")` 会写派生预览表 `coordination_impact_preview` 并分配预览 id；创建下一页
  游标时会写 `coordination_page_cursor` 并清理过期 token。这些写入只属本地派生视图状态：不改业务事实、
  不发事实事件、无外部副作用（同类张力如 #63 已登记的 `events-read-mutates`）。普通列表视图只读查询
  与翻页解析本身不修改业务对象。`SelectCoordination` 与 `SetInvitation` 按候选“本人操作”只要求
  `can_read_scope` + `proposal.user_id == actor.user_id`（`Select` 另核状态与步骤禁发条件），不额外要求
  scope 的 `write` 权限——若宿主对 scope 写权另有口径，由 #74 在 `can_read_scope`/`ActorContext.permissions`
  注入策略中统一。

### `CoordinationFactsPort`（领域事实与细粒度权限）

- `verified_user`（宿主已核实身份）、`can_create_bot`/`can_manage_bot`/`can_enable_bot`/`can_manage_team`/
  `can_manage_participation`（管理权与来源读、披露、执行、核对互不授予）、`can_read_bot_config`（默认
  `object_visible(actor,"Bot",id)`，#74 可覆写加入范围归属）。
- `can_read_scope`/`can_write_scope`/`object_visible`（含 `CoordinationProposal` 对象可见性）/`can_propose_for`
  （#44/#41 可见与写权；不可见统一 `not_permitted`）。
- `container_fact`/`in_scope`/`scope_contains`（容器修订与删除事实；`project_participation_projection`
  严格要求 `can_read_scope(actor, project_id)`，不做自比较兜底）。Team 修订取本地 `coordination_team`。
- `bot_config_draft`/`model_in_harness`（配置模板与模型归属）；`memory_draft`（`bot_id`+来源+范围+期限+
  内容引用）/`source_access`/`can_read_memory`/`can_write_memory`。
- `proposal_draft`/`verify_origin`/`origin_run_id`（可信工具调用/Run/规则触发来源；缺失或不可信拒绝）；
  `evidence_readable`/`input_ref_version`/`limit_fact`/`target_fact`/`return_scope_valid`/`return_scope_allows`；
  `step_delivery`（必须 `verified=true` 且版本非空，受理回执不算产物）/`delivery_version`/`rule_authorized`/
  `bot_inflight_runs`/`bot_unhandled_tasks`/`bot_automations`/`proposal_reminder_blocked`。

### `ExecutionCoordinationPort`（桥接 #70 `dispatch`）

trait 方法保持不变：`run(&self, run_id) -> Option<Run>`、`link_run_origin`、`return_tool_result`、
`reconcile_tool_return`。`run` 的 `None` 统一表示 **Run 不存在、当前无 `read` 权限或读取失败**——协调域
遇到 `None` 一律按原尝试不可核实 fail-closed，绝不推断为已结束。#74 桥接时传带 `read` 权限的
`DispatchCaller` 调 `Core::execution_read_run`，把 `Err` 映射为 `None`；`link_run_origin` 桥接到
`Core::execution_link_run_origin(child, parent, None)`（`retry_of` 固定 `None`；#71 本地已做父链环检查）；
`return_tool_result` 桥接到 `Core::execution_return_tool_result`（`DispatchCaller.actor_id` 与等待 Run
主体一致，`disclose` 许可/原等待调用/连接代次/唯一交还位由 #70 判定）；`reconcile_tool_return` 桥接到
`Core::execution_reconcile_tool_return`（`external_read`、独立 `read_grant`、每 Q 先登记再至多查一次、
六项证明匹配与修订递增由 #70 判定）。缺桥接时默认 `NoExecutionBridge` 返回 `capability_missing` /
`not_permitted` fail-closed。

## 跨域/原尝试关联语义

- `link_step_run`（及三段式）：已 `selected` 提议、未过期、步骤就绪、前置 `after` 全部有 `verified=true`
  已核实交付版本（非受理回执）才允许关联已登记的 Run；`coordination_step_run` 以 `child_run_id` 为主键
  防一个 Run 被两个步骤认领。tool/director 链定父为 `origin_run_id`，flow/local 为 `parent=None`。
- `return_to_origin`（F2/F4/M5）：
  - **F2 绑定**：`origin_kind` 只允许 `tool`/`director`（`local`/`flow` 无原工具通道直接拒绝）；强制
    `origin_run_id(origin_ref).as_deref() == Some(req.run_id.as_str())`（映射缺失或不符即拒）；
    强制 `coordination_step_run` 中存在 `child_run_id == req.review_run_id` 且属于本 `step_id` 与本
    `proposal_id` 的行（必须先经 `link_step_run` 绑定，`reviewRunId` 是本步骤关联的复核 Run）；
    再核 `return_scope_allows`、`delivery_version == req.version` 与本地重复槽位。全部通过才进桥接，
    预检拒绝时桥接调用计数为 0、#70 外部交还 0 次。
  - **去重与 M5**：本地 `coordination_return` 同时以 `step_id` 主键、`UNIQUE(run_id, call_id)` 去重，
    即使换 `requestId`、跨不同步骤也拒绝同一原 `(runId, callId)` 的第二次交还；同 `requestId` 重放走台账。
  - **F4 重放不倒退**：命中本地交还去重后，重读 `coordination_return` 当前镜像，核对冻结字段一致后用
    较新的 `state`/`revision` 刷新返回视图（如已核对到 `received` rev2 则返回 `received` rev2），保持
    `replayed=true` 且零桥接调用、零外部发送。
- `reconcile_tool_return`（N7）：本地先核 `read` 权限与本人可见性；命中本地 `coordination_request` 台账
  时**不再进入桥接**，直接反序列化台账存的完整 `ReconcileReturnView`（合并当前镜像的单调状态、置
  `replayed=true`、`queried=false`）返回；未命中才返回 `Query` 计划调用桥接。`return_to_origin` 与
  `reconcile_tool_return` 不派生子号，各自把调用方给的 `request_id` 原样传给 #70；调用方/#74 须为每个
  动作提供独立稳定 `requestId`，跨动作复用同一字符串会在本地台账（按 `action` 比对）和 #70
  `dispatch_request` 分别报 `request_mismatch`。
- `evaluate_followup` / `propose_followup_analysis`（F3/M9）：仅原调用已结束（非 `accepted`/`unknown`）、
  `exec.run` 能读到原 Run、交还既非 `unknown` 也非 `received`（确知未交还），且触发为本人（人类
  `actor_kind == "user"`）`user` 触发或已授权 `rule` 且交付版本匹配时，才生成新 open 提议（`local`/`flow`
  来源，无直接父 Run）。tool/director 提议缺 `origin_run_id` 映射（`wait_run_id=None`）、原 Run `None`（不可读/不存在/读取出错）或原 Run `unknown` 一律
  `unknown_blocked=true`、`takeover_allowed=false`，`propose_followup_analysis` 返回 `outcome_uncertain`、
  零新提议。非人类 actor 使用 `user` 触发返回 `not_permitted`（评估视图 `allowed=false`）。`coordination_followup`
  以 `trigger_ref` 主键保证同一规则触发重放只回已有提议、换版本冲突。本人未决的接管与最少留存裁定
  未放宽（`takeover_allowed` 恒 false）。

## 单一存储、DDL 与 #74 集成核对清单

所有表都在调用方传入的同一条 Core SQLite `Connection` 上，`init(&Connection)` 幂等执行
`CREATE TABLE / INDEX IF NOT EXISTS`，**不 bump `PRAGMA user_version`、不开第二个连接或文件、
不写 `core/migrations/`**。18 张表（全部 `coordination_` 前缀）：

`coordination_meta`、`coordination_team`、`coordination_bot`、`coordination_bot_config`、
`coordination_participation`、`coordination_memory`、`coordination_director`、
`coordination_proposal`、`coordination_step`、`coordination_invitation`、
`coordination_impact_preview`、`coordination_request`、`coordination_event`、
`coordination_return`、`coordination_step_run`、`coordination_memory_cache`、`coordination_followup`、
`coordination_page_cursor`。

#74 总装须处理：

1. **正式迁移**：把上述幂等 DDL 折入 `core/migrations/` 下一编号迁移，统一 `user_version`，补旧库升级、
   `.vN.bak` 备份、迁移中断回滚与恢复后重读测试；`core/src/lib.rs` 注册 `pub mod coordination;`。
2. **项目参与单一写入点**：`coordination_participation` 是 User/Bot × Team/Chat/Project 唯一写入表；#67
   `SetProjectLink` 已拒绝 `User/Bot`。**#67 当前 `read_project` 尚未读取 Participation 成员投影**——#74
   必须让项目成员视图只读投影 `coordination_participation`（或经 `project_participation_projection`），
   不得另建成员表双写。`Team` 的 `scope_ref` 归属需 #74 经 `facts.in_scope` 明确映射。
3. **并行账本与去重命名空间**：`coordination_request`（含 `principal_key`）与 #70 `dispatch_request`、
   #66 `chat_*`、#13 `requests` 分表并行。#74 若要跨表全局唯一命名空间需统一台账或加表前缀。`coordination_return`
   是协调侧步骤关联与状态镜像（由 reconcile/commit 刷新、重放取最新镜像），真实交还事实以 #70
   `dispatch_tool_return` 为准。`coordination_memory_cache` 仅派生缓存可清空重建；`coordination_page_cursor`
   为服务端游标状态，过期行可随新页创建清理。`coordination_impact_preview` 与游标行均属派生视图数据。
4. **端口与桥接装配**：#74 用真实核心事实实现 `CoordinationFactsPort`（`can_read_bot_config` 覆写加入 Bot
   范围/对象读策略），`ExecutionCoordinationPort` 桥接 #70 并按上述三段式在短块内持有 `&mut Core`（无需
   裸指针/unsafe，也不得为桥接另开第二条 SQLite 文件连接）。#70 已知非阻塞项（`execution_link_run_origin`
   的 `retryOf` 覆盖与跨来源校验——本模块固定传 `retry_of=None` 并本地做父链环检查）由 #74 一并核对。
5. **事件同步**：`at` 时间字段偏差已在 #63 登记；`ParticipantChanged.kind` 取值为 `bot`/`team`/`participation`/`memory`，
   #73/#14 按此投影；撤权后停止推送与补读，订阅不启动执行。

## 契约缺口汇总（给 #74 / #63）

- **动作返回形状未在 `contract.json` 规定**：模块返回 `BotSaveResult`、`ReadCoordinationResult` 等视图适配结构
  （内嵌 `handoff` 公共对象，附 `replayed`/`gaps`/`allowed`/`notices` 等），未复制第二套对象字段。
- **`CoordinationStep` 无 `revision` 字段**：步骤行创建后不可变，修改须经 `supersedesId` 新提议 id 与新步骤 id。
- **自由 string 枚举缺口**：`ParticipantChanged.kind`（固定 `bot`/`team`/`participation`/`memory`）、`choice`
  （`select|withdraw`）、`operation`（`save|correct|delete`）、7 种 `view`、`originKind`（`tool|director|flow|local`）
  在契约中是 `string`，闭合集在 README/模块常量固定，属 #63 README-only 枚举同类缺口。
- **`ChangeBotState` 删除成功路径无单独 BotDeleted 事件**：用 `ParticipantChanged(kind="bot", revision=删除后修订)` 表达。
- **Bot 删除后元数据口径**：`ReadCoordination` 的删除 Bot `Bot` 视图保留不透明 `id`、`state="deleted"`、`revision`、
  `config_version` 出处，`name` 与 `ownerId` 置空字符串，`BotConfig` 及历史版本一律不返回，记忆 `contentRef` 置空。
- **待本人决定项**：跨环境最少内容留存范围/期限、未知尝试何时可由其他执行方接管均沿用 #38 未决状态，当前保守禁止。

## 独立测试与格式化

```sh
sh core/src/coordination/run_tests.sh
sh core/src/coordination/run_core_bridge_check.sh
python3 -I -B design/api/domains/coordination/check.py
python3 -I -B design/api/domains/coordination/check.py --sources
```

- `run_tests.sh`：核对 `lib.rs` 相对 HEAD 干净且未含 `pub mod coordination;`（否则退出不覆盖），`mktemp -d`
  备份并 `trap` 恢复；临时追加挂载后执行 `sh app/cargo.sh test --locked --offline -p records` **重定向到临时
  日志文件再取真实 `$?`**（不依赖 `tee`/`pipefail`），再 `cat` 输出日志，核对 `test result: ok`、无 FAILED 且
  `coordination::tests::` 测试数 ≥25（当前 57 个 `t01..t57` 测试，加 `time` 单测共 58 个 coordination 测试、
  `records` 库测试合计 84 passed、集成测试 2 passed，0 编译 warning）。
- `run_core_bridge_check.sh`：在 `/tmp` 隔离副本同时挂载 `pub mod coordination;` 与 `pub mod dispatch;`，把
  `core_bridge_tests.rs` 追加进 `tests` 模块并跑完整 `records` 测试。全部 Rust 测试与桥接器均为纯 safe Rust
  （代码内零 `unsafe` 关键字），桥接器持有 `&mut crate::Core` 调真实 #70 方法。6 个 `real_core_safe_bridge_*`
  测试覆盖：真实关联 T2 后拒绝向 T3 交还且外部 0 发送；交还 unknown→真实核对 received rev2 后重放原交还
  requestId 返回 received rev2 且外发计数仍 1（F4）与 Q 重放不进桥接（N7）；撤桥接主体 `read` 权限后
  `execution_read_run` Err → `run()` None → 接续 fail-closed 拒绝（F3）；本地提交触发器注入失败回滚后删
  触发器重试，由 #70 去重保证外部交还计数始终为 1 且本地记录补齐；以及 F8 新增的冻结 `req` 不可替换/
  换主体桥接零调用/commit 五元组校验与 `link` commit 步骤归属校验（共 6 个）。两模块共存时 `records` 库测试
  **121 passed**（57 `t` + 6 真实桥接 + 1 时间 + 31 个 #70 dispatch 测试 + 26 个其他既有 records 测试）。
  脚本随后还在 `/tmp` 副本自动执行外部 crate（`core/tests/` 集成测试视角）验证：
  - 正向公开签名与 getter 测试 `cargo test --test ext_three_phase_api` **exit 0**（1 passed）；
  - 反向私有字段字面量构造检查 `cargo check --test ext_neg_private` **预期非零退出**（实测 exit 101，3 个 `E0451` 私有字段错误）；
  - 反向给 `run_bridge` 传外部替换 `req` 检查 `cargo check --test ext_neg_arity` **预期非零退出**（实测 exit 101，2 个 `E0061` 参数个数错误）。
  所有外部临时测试文件只在 `/tmp` 副本生成，随 `trap` 删除；工作树 `lib.rs` 全程零改动。

## 可独立变化的职责与需保留事务（供 #89 后续评估，当前不拆分）

针对 #90 的体积参考值提示（`relay` `90-71-coordination-size`）：当前保留单文件职责集中，未新增转发层。
后续若 #89 按职责拆分，下列块可独立搬移但**必须保留既有事务边界**：

- 可独立变化的内部职责块（在 `domain.rs` 内边界清晰）：Bot 配置版本与状态机（含 `impact` 预览计算与删除
  守卫）、Participation 与容器清理、BotMemory 与来源撤源墓碑、Director 席位与角色快照失效、Proposal/Step
  草稿验证与 DAG、Invitation 与提醒条件、Read 视图过滤/裁剪/分页 token 与 `allowed` 计算、三段式桥接
  计划守卫；`store.rs` 内按表分组的行映射与 CRUD 可随各块对应迁移（均为私有 `store` 模块）。
- 不可拆开的原子事务（每块必须在**同一 SQLite 写事务**内一次提交或回滚）：事实行变更 + `coordination_event`
  事件写入 + `coordination_request` 去重台账写入；`ProposeCoordination` 取代时旧提议 `stale` 与新提议/
  新步骤写入同一事务；`ChangeBotState` 停用/启停/删除时 Bot 行、Director 席位修订、受影响提议 `stale`、
  记忆墓碑与缓存清理及事件同一事务；三段式 `commit` 内的归属/ CAS 校验 + 镜像写入 + 去重写入同一事务。
  任何三段式 `precheck → bridge → commit` 切分都不得把桥接外调用包进本地 SQLite 事务（避免与 #70 同连接事务冲突）。

测试全部使用合成数据与纯模拟 `ExecutionPort`/`ReconcilePort`/外部执行端口，无网络、无真实账户、无模型
调用、无子进程。`rustfmt --edition 2021 core/src/coordination/*.rs` 格式化。

## 兼容与回退

不修改桌面 v1 四命令、`contracts/` 或旧存储表；旧核心不读 `coordination_*` 表，配旧端只读既有桌面交接，
协调写入入口在 #74 接入前由能力协商隐藏或返回只读降级。回退时先停止新增协调提议/选择/交还发起，保留
`coordination_request` 去重键、提议修订、Run 关联与交还状态供按原标识对账，禁止重放或跨 Chat 共写。

## #74 集成后状态（2026-12-25 补充）

- 18 张 `coordination_*` 表（含服务端随机 token 游标表 `coordination_page_cursor`）已全部并入 `core/migrations/004.sql`（`store::apply`/`init` 保持幂等兼容）；模块已在 `core/src/lib.rs` 正式 `pub mod coordination;` 注册，`CoordinationDomain` 不持有 `Connection` 的设计使 `Core` 三段式桥接可在纯 safe Rust 下运行。`core_bridge_tests.rs` 通过 `tests.rs` 的 `#[path]` 子模块正式纳入常规 `cargo test`（`use super::*` 共享导入），`run_tests.sh` 与 `run_core_bridge_check.sh` 检测根注册后直接运行，不再与根注册冲突，脚本退出后 `lib.rs` 零变化。
- **窄端口装配（`crate::compose`）**：`CoordFactsAdapter` 实现 `CoordinationFactsPort`（绑定当前会话 `SessionPrincipal` 并核对 `ActorContext` 一致性；`verified_user` 来自宿主核实用户表/会话本人；`container_fact` 读 `project_projects`/`chat_chats`（含墓碑）；`can_read_scope` 对 Project 容器严格看有效 `present=1` Participation 或会话直接绑定该 scope；`object_visible` 对提议 owner 本人为 `true` 以对齐 N-r2-2，并覆写 `can_read_bot_config`；`origin_run_id` 查 `dispatch_run` 的 `id`/`native_run_id`；`limit_fact` 读 `dispatch_budget_pool`/`dispatch_scope_limit`；`delivery_version` 读 `dapi_deliveries.version`；`bot_inflight_runs`/`bot_unhandled_tasks` 查真实 Run 与 TaskLink 未结任务；宿主草稿/规则表经 `CoordHostInputs` 注入，`MemoryDraft.bot_id` 必须由宿主填草稿真实归属 Bot）。`CoreExecutionBridge` 实现 `ExecutionCoordinationPort`：`run()` 把 `execution_read_run` 的 `Err`、撤读权和未命中精确 id 统一映射为 `None`；`link_run_origin` 接 `execution_link_run_origin`；`return_tool_result`/`reconcile_tool_return` 为 #70 派生 `:return`/`:reconcile-return` 子请求号避免跨动作撞 `dispatch_request`。
- **Core 三段式门面**：`Core::compose_coord_link_step_run`、`compose_coord_return_to_origin`、`compose_coord_reconcile_tool_return` 按 `precheck(&self.db)` → 计划 `apply_bridge`/`run_bridge`（不借 `&core.db`）→ `commit(&self.db, ...)` 执行，传入同一会话主体的 `ActorContext`。`Run.chatId/sessionId` 等由 `execution_bind_run_context` 从 NULL 一次性绑定。项目成员只读投影入口为 `Core::compose_project_members`（调 `project_participation_projection` 过 `can_read_scope`），`project` 不建第二张成员表。
