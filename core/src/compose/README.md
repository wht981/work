# #74 八域接入核心与跨域接线说明（compose）

## 模块边界

- 稳定约束 接线层维护会话主体与共享事务，领域规则由各自模块裁决，禁止另建写入账本。
- 当前实现 mod.rs 持有受信身份，各域入口绑定当前调用所需的端口。项目读写共用 with_project，材料共用 with_materials。
- 演化条件 若接入一个领域需要改动无关端口或重复权限判断，按域复核接线职责。
- 入口 `project.rs#compose_create_project`
- 反例 `tests/seams.rs#read_only_actor_cannot_consume_a_create_request`

从 [端口映射](ports/README.md) 查找授权与核对路径。[拆分与复验](LOCALITY.md) 记录两处可以独立演练的变化。

本目录是 Epic #62 唯一集成点（工单 #74，ADR [0010](../../../engineering/decisions/0010-api-core-integration-v01.md)）的窄端口适配层与受信会话门面。八个公共 API 模块全部在 `core/src/lib.rs` 正式注册，共用 Core 的**同一个 SQLite `Connection` 与文件**，不开第二套数据库或连接。公共执行域目录是 `core/src/dispatch/`（Rust 模块 `dispatch`），原内部模块 `mod execution;`（#13 的 `Outcome`/`Core::dispatch`）保持私有路径不变。

## 1. 实际读改范围与不变的邻居

- **读取**：根 `AGENTS.md`、`engineering/`（API-IMPLEMENTATION、ISSUES、GIT、OWNERSHIP、COLLABORATION、REVIEW、QUALITY、QUIET、ARCHITECTURE、BACKEND-PLAN、STAGES、KIMI、decisions 0007–0009/README）、八个模块 README/源码/测试、`design/api/domains/*`（只读 `contract.json`/`check.py`/`README.md`）、`design/api/v0.1/`、两套离线模拟器。
- **写入**：`core/`（根注册、`storage.rs`、`ledger.rs`、`migrations/004.sql`、`compose/`、八个模块及必要回归测试）、`contracts/src/api/`（仅 `nonErrorCandidates` 增 `events.paused` 与测试）及对应的 v0.1 自动生成物（`contracts/api.v0.1.schema.json`、`contracts/API-v0.1.md`）、`engineering/decisions/`（ADR 0010 与索引）及本分支任务 JSON。
- **应不变且已验证未变的邻居**：`ui/`、`app/`、`adapters/`、`runtime/`、`design/`、根 `Cargo.toml`/`Cargo.lock`、`.github/`、保护规则、#89–#91 工单范围、桌面 IPC v1 schema 与生成物（`contracts/desktop.d.ts`、`contracts/desktop.schema.json`、`contracts/API.md`）。`node contracts/generate.cjs --check` 输出 `IPC compatible with v1`。
- **局部反例（修复前 → 修复后实测）**：
  1. 同写者 #13 已持活写权时 #70 `SubmitRun` 原先成功 → 现在返回 `write_lock_held` 且端口 0 调用（反向 #13 返回 `Busy`）。
  2. 只撤 `harness` 读权后 dispatch 核对原先仍外查 → 现在两侧同时拒绝且外查 `lookup` 0 次；再授权新读权后旧 closed 订阅仍不复活。
  3. chat 先耗许可后 submit 失败原先 `dispatch_run` 0 行 → 现在耗许可与建 Run 同在 `execution_submit_run` 单事务；提交前失败许可不耗、恢复目标版本后可换新 requestId 重试成功。
  4. 来源修订前进后重放同一 `ProjectChanged` 原先误 `Quarantined` → 现在 `Replayed`；`CheckpointSaved` 纯契约载荷原先 `Unsupported` → 现在 `Applied`。
  5. 默认 `row_permitted` 原先放行且跨 anchor 行泄露 → 现在默认 `false` 且 `view_visible` 强制核对 `anchor_id`/`scope_id`。
  6. `DeliveryEvidencePort` 原先嵌套事务失败 → 现在纯 `SELECT` helper 在 project 写事务内直接可用；已替代交付上的旧证据不能验收新版本。
  7. 授权检查 `Err` 原先可能漏释放已 acquire 租约 → 现在闭包后统一 `release`（探针断言 `release_calls == 1`、`send_calls == 0`）。

## 2. 迁移、`user_version` 与 ID/种子桥接口径

- **迁移链**：`001`（reading）→ `002`（桌面交接 8 表 + `one_writer`）→ `003`（材料/墓碑/提议）→ `004.sql`（124 张新表：`chat` 19、`project` 12、`files` 17（含多来源关联表 `files_repository_sources`）、`harness` 12、`delivery` 11、`events` 15、`dispatch` 17（含共享额度池 `dispatch_budget_pool`/`dispatch_scope_pool`）、`coordination` 18、compose 绑定 3 表）。全库共 136 张非 `sqlite_%` 用户表（12 旧 + 124 新）。
- **`004.sql` 约束**：纯 SQL、所有 `CREATE TABLE/INDEX IF NOT EXISTS`、不含模块 `init` 调用、不改 `001–003`、不新增 SQL 外键（与模块原设计一致，避免跨域写入顺序与历史孤儿行问题）；末尾 `PRAGMA user_version=4;` 随外层 `Immediate` 事务原子提交/回滚。各表 DDL 列名/类型/列序与模块常量逐字一致（测试逐表比对 `PRAGMA table_info`），保住所有不带列名位置 `INSERT` 的列序（含 `dispatch_receipt` 第 12 列 `native_run_id`、`files_lookups` 第 8 列 `source_id`、27 列 `dispatch_run`）。
- **兼容懒建表**：模块原有 `init`/`store::ensure` 全部 `IF NOT EXISTS`，在 004 之后调用无副作用（集成测试实测）；官方升级路径只从 `user_version ∈ 0..=3` 推进。预发布实验库若曾懒建过缺 `native_run_id` 的旧草稿表，不在官方升级承诺内。
- **备份、回滚与旧核心拒绝**：升级 `step >= 1` 前做 `integrity_check` 并用 `db.backup` 写临时 `.pending` 校验后 rename 为 `path.with_extension("v3.bak")`（例如 `work.sqlite` → `work.v3.bak`）。注入 `PRAGMA max_page_count` 磁盘满故障实测：004 整笔回滚、`user_version` 保持 3、`chat_chats` 未建、`.v3.bak` 保持 v3；拷回备份或原库重试均升级成功。v5 库被当前核心以 `unsupported schema` 拒绝且文件 `user_version` 不变；`0..=3` 旧核心打开 v4 同样拒绝。整库回退到 v3 的运维步骤：停止写者 → 将 `.v3.bak` 恢复为数据库文件（连同清理 WAL/SHM 残留）→ 运行旧核心。
- **ID 与种子桥接口径（明确不混写）**：
  - `002.sql` 旧表 `projects`（2 列，`id='work'/'atlas'`）与 `tasks`（5 列，`id='WK-42'` 等，`current_version`、`state`）原样保留，供桌面 v1 报告/判断/#15 读取；种子行不自动导入新表。
  - #67 新表使用 `project_projects`/`project_tasks`（5/16 列，`removed`/`phase` 等完整列），`Project.id = prj-N`、`Task.id = task-N`，由模块计数器分配。改名后新表初始为空，不把 `WK-42` 隐式映射成某个 `task-N`。
  - `dapi_deliveries.task_ids` 在新 API 流程中保存 #67 `Task.id`（`task-N`）；`DeliveryEvidenceAdapter` 严格核对 `task_ids` 包含目标 `task_id`，绝不把 `task-N` 与旧 `tasks.id`（如 `WK-42`）互换。若宿主需要让交付关联旧交接任务，由宿主在显式桥接表中维护对应关系，不在核心自动猜测。
  - `ExecutionScope.target_id`/`target_version` 对应 `dispatch_target.current_version`；可信入口 `execution_set_target_version(target_id, version)` 在同一事务写 `dispatch_target` 并在 `target_id` 恰好等于旧 `tasks.id` 时同步更新 `tasks.current_version`（同时保护 #13 `dispatch` 与 `reports`/`judgment` 的 `current_version` 读取一致）。`dispatch::store::target_version` 在 `dispatch_target` 无记录时回退读旧 `tasks.current_version`（先查 `sqlite_master` 确认表存在，裸内存模块库无 `tasks` 表时不报 SQL 错误）。

## 3. 统一账本与窄端口接线对照

| 概念 | 唯一权威事实源 | 适配/写入口 | 同步、撤回与失败语义 |
| --- | --- | --- | --- |
| 单次执行许可 | `dispatch_grant`（`spent_by`、`revoked`、`expires_at_ms`） | `Core::execution_submit_run` 单事务核销并建 `dispatch_run`；helper `execution_spend_grant_in_tx(&Transaction, ...)` 供调用方事务内复用 | 单次许可只耗一次；核销与 Run 同事务生共死；`not_sent` 也有 Run 和回执，写权释放但许可不自动返还 |
| chat 许可快照与键映射 | `compose_grant_binding`（持久 `GrantKey→(grant_id,scope_id)`）+ `compose_key_reservation`（本次提交预留） | `Core::compose_bind_chat_grant` 只绑定**已批准**的 `dispatch_grant`；`ChatHarnessAdapter` 在调用方 `tx` 写预留 | 不用内存猜测 `GrantKey→grant_id`；`spend_grant` 不提前烧 `dispatch_grant`，`exec.submit` 调 `execution_submit_run` 单点核销；无 Run 的失败不耗许可 |
| 逻辑写者单写 | `crate::ledger::cross_writer_busy(_excluding)` 联合查 `attempts`/`chat_attempts`/`dispatch_run` | #13 `Core::dispatch`、#70 `SubmitRun`、chat `send_message` 均在各自 `Immediate` 写事务内查询 | 三键候选集合统一在 `ledger.rs` 生成：原始候选 `raws = 去重{thread, extra_route}`（`route_ref` 调用方同时作为 `thread` 候选传入）；`attempts.writer` 与 `chat_attempts.thread` 比 `writer_key(source,account,profile,raw)`（活状态 `unknown`/`accepted` 且 `writer=1`），`chat_attempts.route_id` 比裸 `raw` 且按 `frozen` camelCase `sourceId/accountId/profileId` 限定同主体防跨账户同串误伤，`dispatch_run.route_ref` 比 `raw` 且限定 `source_id/account_id/profile_id` 与 `writer_held=1` 活状态；因此 `route_id`、`route_ref`、`req.thread` 三种别名互堵，跨账户同字符串不互堵，`not_sent`/终态行不锁写权；chat→dispatch 内部桥只排除本笔 `chat_attempts.request_id` |
| chat 尝试 ↔ Run | `chat_attempts`（chat 侧去重与展示状态）+ `dispatch_run`（执行域 Run 事实） | `execution_submit_run_for_chat` 在登记 `dispatch_run` 与核销 `dispatch_grant` 的**同一个事务**内写 `chat_id/message_id/harness_id` 并插入 `compose_attempt_link(chat_request_id ↔ run_id, dispatch_request_id)` | `compose_attempt_link` 已存在不同 `run_id` 时返回 `request_mismatch` 整笔回滚（同值幂等，无 `DO UPDATE` 覆盖）；link 写入失败触发器注入实测许可未耗、Run/link/去重请求全回滚且 0 外调；`NotSent` 两边同步 `not_sent`；未知经 `reconcile` 拉取 `dispatch_receipt` 后由 `chat.apply_receipt` 按冻结归属核对入账 |
| 外部只读/核对读权 | `dispatch_read_grant` 与 `harness_read_grant`（同事务镜像，内容一致） | `execution_register_read_grant`/`harness_register_read_grant` 双写；两侧按 id 撤权 + 按主体全撤接口（`execution_revoke_read_grants_for_subject`/`harness_revoke_read_grants_for_subject`） | 按 id 撤单条只影响该 grant id（其他独立有效 grant 仍生效）；按主体全撤使两表全部行 `revoked=1`。选权 `grant_effective`/`read_grant_effective` 先取有效行，不让撤回/过期长 TTL 行遮蔽有效许可。harness 外查、dispatch 核对、events 读门控共享这一状态 |
| 连接/实例代次 | `harness_env.generation` 与 `dispatch_generation` | `Core::compose_advance_harness_generation` 顺序推进两者（各自单事务提交；调用方串行持有核心） | 旧代次路由在 `ChatHarnessAdapter::route` 返回 `None`（chat 零外调零核销）；dispatch 发送前/发前两次 authority check 比对冻结代次，不符拒绝或 `not_sent`/`unknown` 不重发 |
| 目录/材料访问授权 | 会话有效权限 `SessionPrincipal`（宿主信任边界）+ 按 `(permission, scope/target)` 过滤的 `dispatch_grant` 细粒度行 | `MaterialsAccessAdapter`（实现 `materials::AccessPort`）、`MaterialsScopeAdapter`（实现 `ScopeAccessPort`，按宿主提供的 `ScopeGrantFact` 列表核对 `scope/host/root/directory`） | `request.actor` 必须等于会话 `actor_id` 且会话含 `request.permission`，否则 `Denied`；先按同 `permission` 与同 `account/profile/actor_id` 查 grant，再按 `request.scope_id`（匹配 `s.id`/`s.route_ref`/`s.limits_ref`）与目标（`object_id` 优先、无则 `source_id`，匹配 `s.target_id`）过滤：有匹配行时存在 live 行→`Granted`，无 live 但有 `revoked` 行→`Revoked`（**绝不回退 coarse 会话放行**），否则 `Expired`；无匹配细粒度行时回退会话 coarse 权限给 `Granted`（这是明确的宿主会话信任边界：宿主只对已核实 coarse 权限范围给会话授权，细粒度 `dispatch_grant` 用于显式撤回收窄） |
| 项目交付/验收/退回证据 | `dapi_deliveries`/`dapi_points`/`dapi_decisions` | `DeliveryEvidenceAdapter` 调 `DeliveryApi` 的 `evidence_*`（纯 `SELECT`、不开事务、接收当前 `&Connection`） | 核对 `delivery_revision`、`Delivery.version`、`task_ids`、未替代态；验收覆盖任务 `criteria` 与交付 `criteria` 全部点且每点均有当前未替代决定；`accepted` 仅当 `point_state='accepted'` 且 `action='accept'`（`adopt` 仍开放不算验收）；退回核对当前生效决定未被替代且 `action='return'`、`state='returned'` |
| Project 成员/参与 | `coordination_participation`（#71 唯一写点） | 写：`compose_set_participation`（#71 `SetParticipation`）；只读投影：`Core::compose_project_members` 调 #71 `project_participation_projection`（按 `can_read_scope` 鉴权） | `can_manage_participation` 必须先有会话 `write`，再满足显式管理资格之一：① `CoordHostInputs.manageable_containers` 含 `container_id`（宿主信任字段：只能由宿主按真实管理权填充，绝非请求参数或 coarse scope 字符串清单）；② 非空 `container_id == session.scope` 且容器存在未删；③ `Team` 的 `owner_id == actor.user_id`。仅 coarse `write` 加任意 project id **不能**放行；`in_scope` 只认 `container_id == scope_ref` 或宿主 `container_scope_bindings` 映射，不再含 `scope_ref == session.scope` 恒真项。Project 成员**读取**只看有效 Participation（`manageable_containers` 不自动给读权）。`SetProjectLink` 对 `User`/`Bot` 仍返回 `invalid` 且零写入；项目删除后孤立参与按 `container_fact.deleted` 隐藏并记 `container-deleted` 缺口 |
| Project 端点可见/可写 | `chat_chats`（含 `chat_tombstones`）、`coordination_bot.state`、当前会话 `read`/`write` 权限 | `ProjectAccessAdapter`（每次按当前会话构造短实例，不共享可变 actor 槽） | `Bot` `deleted` 不可见不可写；`disabled` 可见不可写（保留既有关系可读）；`Chat` 写需 `active` 且可见；同一 `requestId` 在权限撤回后重放仍先查端口拒绝，不回放缓存结果 |
| TaskLink 精确对重读 | `project_task_link_history` + `project_task_links`（同事务写入） | `EventsSnapshotsAdapter::read_link_pair` | 精确三元组无历史行 → `PairRead::Missing`（绝不乱回 `ConfirmedAbsent`）；最新历史 `linked=0` 且修订 ≥ `min_revision` → `ConfirmedAbsent`；`linked=1` → `Present`（带真实 `mark`）；历史修订落后 `min_revision` → `Stale`（触发 reset 而非误删） |

其余窄端口归属（保持模块自身边界，由 `compose` 装配或宿主按次注入）：

- `materials::SelectionPort`（手选快照登记处）与真实 `SourceReadPort`/`GitReadPort`/`GitRunPort`/`DisclosePort`：由宿主侧按会话注入；本次 `compose` 提供 `AccessPort`/`ScopeAccessPort` 真实权限适配，测试用纯内存桩验证零真实 IO。
- `harness::HarnessPort`、`dispatch::ExecutionPort`/`ReconcilePort`：每次调用参数注入，接口属于 #16（Codex 原生协议）/#26（进程池）实现范围；#74 不在核心内启动进程、子进程或网络。
- `delivery::EvidenceSource`/`Clock`：由宿主可信证据核实器与时钟注入；`Access` 由 `SessionPrincipal::delivery_access()` 按会话有效权限构造，绝不对外部请求用 `Access::owner`。记录交付决定额外要求会话为本人 `user`（`actor_kind == "user"` 且 `actor_id == user_id`），Bot/Director 不能代批。

- **N6-r `MessageSaved` 快照臂与 helper 往返**：`EventsSnapshotsAdapter::row_for_event` 补齐 `("chat", "MessageSaved")` 臂（按 `chatId`/`messageId` 查真实 `chat_messages` 且核对 `chat_tombstones` 未删，产出 `row_id = Message:{messageId}`、`anchor_id = chat_id`、`scope_id = session.scope`、`modes = ["progress"]` 的行；Chat 锚点权限走 `anchor_permitted` 与 `row_permitted`，授权会话 ingest `Applied` 并在该 Chat 锚点 `progress` 查询可见，其他 Project 锚点不可见，撤 `read` 会话 `Denied`）。4 个公开 `*_to_incoming` helper 的代表 kind（`ProjectChanged`、`RunChanged`、`ParticipantChanged`、chat 的 `ChatChanged`/`MessageSaved`/`CheckpointSaved`）均有真实 `compose_ingest_events` 往返 `Applied` 测试；宿主直投其他未在快照适配器接线的 kind 时模块仍 fail-closed 返回 `Unsupported`/`reset`，不产生半批脏写。
- **N4 外部可达构造器与 materials 门面**：外部 crate（如 `app/`）不能访问 `Core.db`，因此 compose 适配器提供 `pub fn for_core(&Core, &SessionPrincipal, ...)`（`DeliveryEvidenceAdapter`、`MaterialsAccessAdapter`、`EventsAccessAdapter`、`EventsSnapshotsAdapter`、`CoordFactsAdapter`、`ProjectFactAdapter`）与 `MaterialsScopeAdapter::new(&SessionPrincipal, &[ScopeGrantFact])`（字段保持私有/`pub(crate)`，`SessionPrincipal` 不可 `Deserialize` 只能由宿主构造）。`Core` 另提供 13 个公开 `compose_materials_*` 门面（Browse/Register/SelectReference/RemoveReference/PreviewReference/RevokeSource/ReadGit/PreviewGit/SubmitGit/DiscloseReference/InspectLocation/ReadMaterial/InspectGit），外部 IO 端口由参数注入且默认 fail-closed，`inspect_location` 默认装配真实 `ProjectFactAdapter`（核对 `project_links` 中 `target_kind='Source', linked=1` 与 `project_projects` 未删修订，返回真实 `Linked`/`NotLinked` 而非 `project_port=None` 的 `Unavailable`）。

## 4. 可信身份、`requestId` 命名空间与 Run 溯源

- `SessionPrincipal` 由宿主从已核实会话构造（不实现 `Deserialize`，字段私有），统一派生 `ChatAuth`（真实 `account_id`/`profile_id`/`dispose`/`external_read`，绝不使用空 account 的 `ChatAuth::full`）、`DispatchCaller`、`delivery::Access`（权限缺失时映射非 Live 并先做 `session.require` 返回 `not_permitted`）、`ActorContext`、`Reader`。
- 会话撤权由宿主在调用前移除 `permissions` 中对应能力字符串（或撤销读许可行）传入新的 `SessionPrincipal`；各门面与端口每次调用重新检查当前有效权限。
- **`requestId` 命名空间**（`dispatch_request`、`chat_requests`、`dapi_requests`、`coordination_request` 均为单表去重）：

| 业务动作 | 去重台账 key | 映射关系 |
| --- | --- | --- |
| chat 发送业务请求 | `chat_requests`/`chat_attempts` 用原 `requestId` | 原样保留，回执按 `FrozenSend` 比对归属 |
| chat 桥接的 `SubmitRun` | `<requestId>:submit` | 存 `compose_attempt_link.dispatch_request_id`，`compose_attempt_link` 映射回原 chat `request_id` |
| chat 主动核对 `ReconcileRun` | `<requestId>:reconcile:<queryId>` | 每个 Q 独立子号，绝不复用 `SubmitRun` 请求号；chat 自身 `chat_queries` 以 `query_id` 去重 |
| 执行范围审批/批准 | `<scopeId>:approve`、`<scopeId>:decide` | 由宿主显式审批步骤生成，不由 chat 自动批准 |
| coordination `ReturnToolResult` 桥 | `<requestId>:return` | 协调域本地台账仍存原 `req.request_id`；#70 用子号避免与其他动作撞号 |
| coordination `ReconcileToolReturn` 桥 | `<requestId>:reconcile-return` | 与 `:return`、`:submit` 互不冲突 |
| `ProjectDomain` 请求 | `project_requests(actor, request_id)` | `actor` 由门面绑定为 `session.actor_id()`，不可客户端自报 |

- **Run 溯源绑定**：`execution_bind_run_context(run_id, &RunContext)` 只允许从 `NULL` 写入一次；同值重放幂等，异值（含改绑 `chatId/sessionId/messageId/harnessId/botId/deliveryIds`）返回 `target_mismatch` 且原值不变；不修改 Run `state` 或 `revision`。`execution_link_run_origin` 校验父/重试来源同 `source/account/profile`、`retry_of` 不可改写为不同值（`None` 保留原值）、父链与 `retry_of` 链均防环。
- **`reconcile` 结果读取权限**：`ExecutionCoordinationPort` 桥接器 `run()` 用当前会话构造带 `read` 的 caller 调 `execution_read_run`，把 `Err`、撤读许可、`runs` 中无该 id（`ReadRun` 还会返回 follow-up runs，桥按 `r.id == run_id` 精确筛选）统一映射为 `None`；#71 对 `None` fail-closed 报 `outcome_uncertain`/`clarify`，绝不推断已结束。

## 5. `events` 行为与错误矩阵收口

- **不可变指纹**：`immutable_fingerprint = content_fingerprint(n.content)`（`n.content` 含事件类型、`eventId`、声明版本、时间戳与完整 `payload`）。来源快照重读仅用于生成当前投影行，不再混入去重指纹——同一事件在来源修订前进后重放返回 `Replayed`；同 `eventId` 换 `intent`/`changeId`/`occurredAt` 等任意载荷字段仍进 `same-event-different-content` 隔离。指纹仍是非密码学哈希（32 hex），用于冲突检测而非保密，隔离表不存正文。
- **无 `revision` 事件**：`envelope_mapping` 收录的事件中仅 `CheckpointSaved` 契约无 `revision`，`normalize_event` 对其取 `draftRevision`（≥0 整数），绝不要求往载荷塞契约外 `revision`。其他事件仍要求非负 `revision`；信封校验失败的批次在写事务前拒绝，整批零写入。
- **行级裁剪与撤权**：`ViewAccessPort::row_permitted` 默认 `false`（`AllowAllAccess` 仅测试/显式骨架显式覆写 `true`）。`RowFact` 带可选 `anchor_id`/`scope_id`（`#[serde(default)]`，本地端口结构体新增字段不破坏旧 JSON），`view_visible` **严格相等匹配**：`row.anchor_id.as_deref() == Some(query.anchor_id)` 且 `row.scope_id.as_deref() == Some(query.scope_id)`——`None` 绝不是通配符（无归属/跨项目未关联行不会出现在任何具体项目 anchor 或 scope 下）。TaskLink 的 `LinkFact` 带 `anchor_ids: Vec<String>` 与 `scope_id: Option<String>`，每个归属锚点生成**恒定** `row_id = "{base}@{anchor}"`（`base = link_key = TaskLink|task|kind|target`，**单锚点也带 `@anchor` 后缀**，绝不用裸 `base`；`row.source_id = base`），`link_fact_row`、增量 ingest、快照 `row_for_event` 与 `read_projection` 共用同一对 `link_key`/`link_anchor_row_key` helper，保证重建与增量键空间一致。`Reader.principal` 绑定 `session.actor_id`，`grant` 核对 `archive`（身份未核实 `identity_verified=false` 零副作用拒绝）及 `account`/`scope`/`purpose`（不匹配则 `allowed=false` 触发 #73 关流规则）。
- **anchor 权限纵深防御（B3）**：`project_participation_present` 在项目不存在/已删除时 fail-closed 返回 `false`（删除原 `!exists → true` 分支）。`anchor_permitted` 只放行：① 存在未删 Project 且会话主体 `user_id` 有 `present=1` Participation；② 存在未删 Chat 且会话有 `read` 权限。未知/不存在的 anchor id 一律拒绝（`grant` 返回 `allowed=false` 或查询返回 `Denied`/空集，绝不返回他人行）。`row_permitted` **无论 `row.anchor_id` 是 `Some` 还是 `None`** 都独立核对会话主体、`read` 权限、读许可存活（`read_grant_live`）与 `row.scope_id` 匹配，并要求 `row.anchor_id` 通过 `anchor_permitted`；对 `TaskLink`/`Task` 行还按 `task_id`（或 `source_id`）反查 `project_links` 中归属 Project 集合，校验 `row.anchor_id` 确属该集合，非参与者在任何 anchor 下都拿不到行。读者被撤销 Participation（`SetParticipation present=false`）后同查询立即拒绝/过滤。
- **快照语义与宿主信封转换说明（N6）**：`EventsSnapshotsAdapter::row_for_event`/`read_projection` 对部分对象类型读取的是来源**当前最新行**状态，因此投影内容反映当前行状态而非历史冻结快照；由于去重指纹只基于事件不可变 `n.content`（不含重读快照），来源修订前进后重放原事件仍返回 `Replayed` 不误隔离。各域存储事件到 `compose_ingest_events` 输入的信封转换由宿主负责（模块 ingest 已 fail-closed 校验 source/kind/revision），compose 另提供公开只读转换 helper：`project_event_to_incoming`、`chat_event_to_incoming`（`CheckpointSaved` 只带契约 `draftRevision` 不带 `revision`）、`execution_event_to_incoming`（`source="execution"`）、`coordination_event_to_incoming`（`source="coordination"` 且 `kind` 为事件名而非 `payload.kind`）。
- **TaskLink 投影键全生命周期与解绑/锚点收缩清理（F-R2-1）**：`TaskLinkChanged` 先过 `eventId` 去重与不可变指纹判断（重放 `Replayed` 直接 `continue`，不进入清理），再在同一 ingest 写事务计划内计算目标键集合与现存旧键集合：
  - 目标集合：`PairRead::Present` 为 `anchor_ids`（非空去重排序）对应的 `"{base}@{anchor}"` 行集合；若 `anchor_ids` 为空（任务当前未关联任何 Project），目标集合为**空集**——即无项目归属的链接不产项目视图行，同时清理该链接先前的锚点行，不留不可见孤儿。`PairRead::ConfirmedAbsent` 目标集合同样为空集。
  - 旧键发现：查 `events_projection` 与 `events_current`（并合并本批缓存中已暂存的键），SQL 用精确等值或 `instr(row_id, base||'@')=1`（`instr` 非 LIKE，绝不把 `_`/`%` 当通配），并在 Rust 侧以行内 `fact.source_id == base` 精确核对关联归属（避免 `target_id` 含 `@` 时前缀误伤其他关联）。
  - 清理写入：对所有“现存但不在目标键集合”的旧键生成 `deleted=true`、保留原 `row_id`/`anchor_id`/`scope_id` 的墓碑（`updated_at` 取事件时间戳，允许 `None`），从 `events_projection` 删除并同步清理 `events_query_snapshots`、向 `events_log` 写 `new_fact=None` 删除记录以触发 `ViewChanged(op="remove", row_id=原行键, value_id=None)`，同时把墓碑写入 `events_current`（单调防旧修订复活；被墓碑覆盖的键后续从当前权威快照 `Present` 重新进入目标集合时，即使链接修订号未变也正常 upsert 回投影）。只要有键被删或增就返回 `Applied` 且写 `events_seen`。
- **活行过滤与 `remove` 通知分离**：`EventsAccessAdapter::row_permitted` 对 `TaskLink` 除核对任务经 `project_links` 归属该 anchor 外，还核对 `project_task_links` 中精确 `(task_id, target_kind, target_id)` 当前 `mark IS NOT NULL`（已解绑行绝不在 `query_view` 活行中出现）。新增带默认实现的 `ViewAccessPort::row_permitted_for_removal`（默认委托 `row_permitted`，其他端口实现者无破坏），`EventsDomain::change_for_log` 仅在处理删除日志的 `old_fact` 可见性时使用它；`EventsAccessAdapter` 覆写为跳过“当前 `mark` 仍有效”这一项（仍核对会话主体/读许可/scope/anchor 参与权限），因此已授权订阅者能收到解绑或锚点收缩的 `remove`，而越权者收不到也不泄露。

- **撤权/参与变化后的订阅与旧缓存**：撤读许可后 `EventsAccessAdapter.grant` 返回 `allowed=false` 且 `identity_verified=true`，`precheck_reader` 关闭该读者订阅并返回 `Denied`；重新发放新读许可后旧 `closed` 订阅/游标仍返回错误不可达（测试断言）。撤销 `Participation(present=false)` 后 `grant(Some(query))` 对该项目 `anchorId` 拒绝并关闭该查询订阅，`row_permitted` 同时拒绝该项目行。旧 `events_batches` 内部行按 #73 规则不被已关闭订阅读取，响应路径仍逐行按当前权限过滤（不在关闭瞬间物理擦除历史日志行，保留窗口由 `prune_before` 清理）。

### `events` 候选结果/错误映射对照

| 模块内名称/变体 | 模块 `candidate()` | `canonical()`（v0.1 线上码） | 分类与 #63 登记 |
| --- | --- | --- | --- |
| `Failure::Paused`（断线暂停） | `paused` | `None` | 生命周期非错误；已补入 `nonErrorCandidates`（`events.paused`） |
| `Failure::Reset(_)` | `reset` | `None` | 生命周期；已在 `nonErrorCandidates`（重取/重建） |
| `Failure::Closed` | `closed` | `None` | 生命周期；已在 `nonErrorCandidates`（终态旧句柄不可恢复） |
| `clarify`（README 提及的多义/歧义） | 无独立变体 | 上游歧义用 `invalid` 或 `target_mismatch` | 不设非错误项；README 与 ADR 0010 记录该口径 |
| `Failure::ForeignArchive` | `foreign-archive` | `invalid` | 跨档案事件入口拒绝、不进本地去重空间（非 nonError） |
| `Failure::TargetMissing(_)` | `target_missing` | `target_missing` | 真正错误码（非 nonError） |
| `Failure::Conflict(_)` | `conflict` | `request_mismatch` | 同号异参错误 |

## 6. 三套闭环与 #71 预留点测试索引

用例在 `core/src/compose/tests/`，共享夹具在 `tests.rs`（纯合成数据、内存/临时 SQLite、模拟端口，零真实模型/账户/子进程/外网）：

| 验收路径 | 测试函数 | 覆盖的关键断言 |
| --- | --- | --- |
| 闭环 1：普通聊天草稿→授权→尝试→回执→查询/事件同步、断线重放 | `e2e_loop1_chat_draft_grant_attempt_receipt_replay_and_events_query` | 草稿打开；单许可核销一次且有 `dispatch_run`；`Run.messageId/chatId` 绑定；关闭重开 Core 后同 `requestId` 重放 0 外调；reconcile 用独立请求号只查一次、`accepted` 不再查；终态回执 `apply_receipt` 更新尝试且释放写权；真实 `chat` 事件进 `events` 并可 `query_view` |
| 闭环 2：材料版本/工作位置→交付证据→版本验收、旧版不符、撤权 | `e2e_loop2_material_version_delivery_acceptance_version_rules_and_revoke` | 真实 `register_material` + `inspect_location` + `observe_material_version`；交付版本/任务/修订核对在 project 写事务内无嵌套错误；空决定不能完成；`adopt` 不算验收、`accept` 后才可 `complete`；`version` 不符拒绝；被替代交付拒绝旧证据验收；撤读/写会话权限后项目与交付读拒绝 |
| 闭环 3：撤权、代次换代、未发/未知、跨环境隔离 | `e2e_loop3_revocation_unknown_no_resend_generation_advance_cross_env_isolation` | acquire 失败 `not_sent` 无租约误释放且重放 0 外调；`start` 后撤 grant 保持 `unknown`、`writer_held=1`、不发送且释放租约；撤读许可后 reconcile 拒绝且 0 lookup；harness+dispatch 代次同步前进后旧路由零核销拒绝；跨 source/account/profile 读不到也核不了他人 Run |
| 迁移与 DDL 一致性 | `migration_v4_fresh_vs_v3_upgrade_schema_and_legacy_intact`、`module_lazy_init_column_order_matches_004`（另有 `storage::tests` 的 v3→v4 DiskFull 回滚/`.v3.bak` 恢复重试/v5 拒绝测试） | v4 全新与 v3 升级全表列序一致、旧 `projects`/`tasks` 与种子原样、外键检查 0、幂等重跑、模块懒建表 DDL 与 004 列序一致 |
| 跨账本写权与读权统一 | `cross_ledger_single_writer_v1_dispatch_chat_mutual_exclusion`、`unified_read_grant_revoke_syncs_harness_dispatch_events_both_directions` | #13↔#70 双向互斥、chat 活跃写者阻塞 #70；两侧各自登记/撤权均同步到两个读口与 events |
| `events` 三缺陷与权限/M7/链接对/候选映射 | `events_checkpoint_saved_and_replay_after_source_advance`、`events_row_permitted_default_false`、`view_visible_enforces_row_anchor_and_scope_bindings`（在 `events/tests.rs`）、`m7_context_and_revoked_read_grant_closes_subscriptions_and_nonerror_mapping`、`participation_row_permission_revocation_and_tasklink_pair_and_coord_events`、`archived_read_consistency_and_old_closed_subscription_not_revived_by_regrant` | 见上节全部断言 |
| #66/#67/#68/#69/#70/#72 非阻塞回归 | `chat_r1_...`、`project_confirm_expired_replay_...`、`dispatch_retry_origin_...`、`lease_released_on_authority_err_...`、`harness_advance_generation_port_none_...`、`materials_access_idempotency_...`、`delivery_superseded_actions_...`、`send_mode_zero_send_and_observed_accept_...` | 见第 7 节 |
| #71 预留点 1–8 与三段式桥接 | `participation_row_permission_revocation_...`、`coord_removal_orphan_participation_hidden_and_points_5_6_8`、`coord_three_phase_link_return_reconcile_bridge_on_real_core`、`dispatch_retry_origin_rules_context_once_binding_and_manager_guards` | 覆盖第 5 节报告列出的 8 个预留点：参与唯一写/项目容器修订、端点权限、删除孤立参与隐藏与 `Blocked`、Run 父子/重试与上下文绑定、Select 不自批不派发与共享额度池、7 视图零外查与越权裁剪、4 协调事件 `kind` 用事件名 ingest 与精确 link 对重读/原子回滚、manager/Bot 不代批代执行与 Participation 撤权行级失效 |

## 6.1 R1 独立审查返工回归测试索引（Review-By kimi-review-74-r1 阻塞项与非阻塞项）

- 外部 crate 纯公开 API 反例（`core/tests/r1_security_regressions.rs`，零 `rusqlite`/SQL 插参，外部端口纯内存计数）：
  - B1：`b1_untrusted_actor_cannot_self_join_add_victim_or_remove_member_public_only`（attacker 仅有 coarse `write` 且 `manageable_containers` 为空，自加/加受害者/移除均被 `not_permitted` 拒绝且成员列表仍拒绝/不变；前置成员列表对非参与者拒绝）；`b1_explicit_manager_and_container_scope_binding_can_manage_without_tasklink_side_effects`（正向 manager/显式容器 scope 绑定可加人减人且不产生 TaskLink/`project_links` 写入）。
  - B2：`b2_chat_live_on_route_id_blocks_dispatch_submit_by_route_ref_alias`（chat 在 `route_id=R`、`req.thread=T≠R` 持 `unknown` 活写，`scope.route_ref=R` 提交 #70 Run 返回 `write_lock_held` 且 `acquire/start/send` 为 0）；`b2_dispatch_unknown_route_ref_blocks_chat_on_route_id_with_different_thread`（#70 以 `route_ref=R` 占 `unknown`，chat 在 `route_id=R` 但不同 `req.thread` 发送被拒且 chat `send` 0 次）；`b2_cross_account_route_string_not_false_busy_and_not_sent_releases_writer`（跨账户同 `route_ref` 字符串不误锁，`not_sent` 释放后可再提交、`unknown` 仍阻塞）。
  - B3：`b3_query_view_and_rebuild_view_no_cross_anchor_or_unanchored_leak_with_positive_views`（P2 的 links/`RebuildView` 不含 P1 的 TaskLink/T1 或无归属 `t_unl`，非参与者 user-2 查 P1 拒绝，查不存在 `prj-does-not-exist` 拒绝且无 P1 行，P1/P2 合法参与者正向视图均非空）；`b3_participation_revoke_hides_project_rows_and_helpers_preserve_envelopes`（撤销 Participation 后同 `query_view` 拒绝，信封转换 helper 保持契约字段）。
  - N1/N5/N4：`n1_dispatch_reconcile_uses_effective_read_grant_live_over_revoked_long_ttl`（长 TTL 已撤行与短 TTL 有效行并存时 reconcile 外查 1 次成功，主体全撤后 0 外查并返回撤权码）；`n5_subscribe_view_rejects_mismatched_query_spec`（匹配 spec 订阅成功，同 `queryId` 改 `limit` 或改 `query.id` 拒绝 `invalid`）；`n4_external_can_construct_public_adapters_without_raw_connection`。
- 外部 crate materials 门面与真实 `ProjectFactPort`（`core/tests/materials_facade.rs`）：`external_materials_facade_register_browse_revoke_and_permission_denial`、`external_materials_inspect_location_uses_real_project_fact_port_and_zero_calls_on_revoke`（关联 P1 成功外查 1 次、未关联 P2 由真实 `ProjectFactPort` 返回 `Range` 而非 `Unavailable` 且 0 外查、撤源后 `Revoked` 且 0 外查、撤会话 `external_read` 后 `Denied` 且 0 外查）。
- 内部故障注入与细粒度权限测试（`tests/rollback.rs` 和 `tests/scope.rs`）：`n2_chat_link_trigger_failure_rolls_back_spend_run_and_link`（SQLite `RAISE(FAIL)` 触发器注入 link 失败 → `temporarily_unavailable`、0 Run、0 link、`spent_by IS NULL`、0 `acquire/send`；删触发器后**同一 requestId 同一许可**提交成功且 `chat_id/message_id/harness_id` 同事务落库）；`n2_chat_link_conflicting_run_rejected_and_rolls_back`（不同 Run 争同一 `chat_request_id` 返回 `request_mismatch` 且第二许可未耗、Run 未建、原 link 不变）；`n3_materials_access_scope_target_isolation_and_revoke_no_global_poison`；`n6_repeat_revoke_keeps_revision_and_envelope_helpers_preserve_contract_fields`。

### R2 复验窄修回归测试索引（F-R2-1、N6-r、Mut2a/Mut2b/Mut3）

- 外部纯公开 API 测试（`core/tests/r1_security_regressions.rs`，零 `rusqlite`/SQL 写库）：
  - `r2_f_r2_1_multi_anchor_unlink_cleans_projection_and_sends_remove`（双项目归属链接解绑后 ingest 为 `Applied` 非 `Unchanged`，P1/P2 新查询均 0 行，`RebuildView` 0 行，订阅收到恰好 1 条匹配已知 `row_id` 的 `remove`，同 `eventId` 重放返回 `Replayed` 且不重复发 remove）。
  - `r2_f_r2_1_single_multi_single_lifecycle_mark_and_rebuild_parity_custom_scope`（非默认 `scope-custom-r2` 会话下：单锚点行键即 `base@P1`；单→多+改 `assigned` 后 P1/P2 各 1 行且无旧键重复；项目归属缩回 P1 后 P2 为 0 行、P1 为 1 行；再扩回 P1+P2 后各恰好 1 行；各步增量行键集合与 `RebuildView` 行键集合一致，已重建查询快照同步收缩/扩展）。
  - `n6r_envelope_helpers_all_supported_kinds_roundtrip_ingest`（6 个代表 kind 真实往返 `Applied`；`Message` 行只出现在其 Chat 锚点 `progress` 视图而不出现在其他 Project 锚点，无 `read` 权限会话读取被拒）。
  - Mut2a：`b1_manageable_containers_other_container_only_cannot_manage_target`（`manageable_containers` 非空但只含另一项目时对目标项目自加/加人/移除均 `not_permitted`，对自身可管理项目正向成功）。
  - Mut2b：`b1_in_scope_and_participants_view_require_binding_not_scope_wildcard`（`in_scope` 直接断言与 `participants` 视图在无绑定时按 `session.scope` 收缩、有显式绑定且种类精确匹配时正确返回）。
  - Mut3：`core/src/events/tests.rs` 的 `view_visible_enforces_row_anchor_and_scope_bindings` 新增 `row.anchor_id=None`、`row.scope_id=None`、两者同 `None` 对 `Some` 查询恒 `false` 断言。
- 内部残留与端口纵深测试（`tests/projection.rs`）：`r2_f_r2_1_internal_events_projection_zero_residue_and_current_tombstones`（直接核对 `events_projection` 无该链接残留行，并用内存 `RowFact` 断言解绑后旧活行 `row_permitted=false` 而 `row_permitted_for_removal=true`）。

## 7. 非阻塞项处理与公共契约取舍

- **dispatch**：`execution_link_run_origin` 补 `retryOf` 主体校验/不可覆盖不同已冻结值（同值幂等、None 保留原值）/父子与重试链防环；租约在 authority check `Err` 时由闭包后统一释放；`execution_set_target_version` 同步 `tasks.current_version`（存在该 ID 时），`target_version` 回退查 `tasks` 前判表存在；`manager=true` 显式拒绝 `decide_grant`/`submit_run`（原有 `stop_run`/`return_tool_result` 跨 actor 拒绝保持不变并补测）；读许可也支持按主体全撤。新增共享额度池表与绑定接口供兄弟步骤共用预算。
- **chat**：R1 `need_dispose` 前移到 `change_chat` 去重前（archive/restore 不需要 dispose）；R2 `reconcile` 在 `state != Unknown` 早退和登记 Q 之前比对 `chat_attempts.principal` 与当前 `principal_key`；R3 `chat_inbound_conflicts` 按同 `(request_id, chat_id, source_ref)` 防重复留痕。另修复 `chat::iso8601` 公历换算公式混用 bug（原会输出 `2026-03--67T...` 导致下游严格 RFC3339 解析失败，现与标准 UTC 日期一致），并将 `Chat` 改为持有共享 `&Connection` 以便短作用域安全共存。
- **project**：`ConfirmRemoval` 预览存在性/归属/过期核对移入 `self.write` 去重之后；`read_project` 关联列表和 `removal_snapshot` 引用按 `EndpointAccessPort` 过滤（`Task`/`Source` 仍归目录/本地核对）；归档未包含口径已在 `project/README.md` 明确并用测试固定；权限撤回后 `SetTaskLink` 同号重放测试补齐（检查先于去重）。
- **harness**：`require_grant` 改调 `grant_effective`（有效许可优先，无有效许可再取最新行区分撤回/过期），避免撤权/过期长 TTL 旧行遮蔽有效许可；`harness_advance_generation(port=None)` 清本地 handle 不发 native `unsubscribe` 的语义在 README 明确（仅用于原生连接已终止或本地清理路径，原生仍存活时必须传 `port`）；`harness_bind_session` 校验回报的 `run_id` 与意图登记的 `run_id` 一致（含 `bound` 重放），不一致拒绝且不污染意图状态；新增 `ChatPin`/`ChatTargetPin` 的 `From` 契约转换并在 `compose_resolve_chat_route` 走真实核对。
- **materials**：`observe_source_state` 同状态幂等、`observe_material_version` 同序号同内容 `Duplicate` 的语义补测试并在 README 说明（契约无 `requestId` 属已知 open gap）；新增 `events_authorized()` 经 `AccessPort` 授权读取，`events()` 保留为受信内部缝并写明边界；`files_repository_sources` 关联表在模块 DDL 与 004 同步建立，`ensure_repository` 对既有仓库追加来源关联且保持主 `source_id` 不变；`source_id=''` 历史 lookup 缓存在来源 `unavailable`（原有 `RevokeSource`）时一并清空。`AccessVerdict::Granted` 契约/本地类型未加 `profile_id` 字段（避免破坏现有构造），适配器在 SQL 过滤与主体核对中强制 `profile_id` 一致。
- **delivery**：被替代交付上的 `LinkEvidence`（新 requestId）和 `RegroupDecisionPoints` 现在与 `RecordDecision` 一致按 `Closed → invalid` fail-closed 拒绝、零写入；被替代前已成功的同 requestId 重放仍先走去重返回原结果（README:72 规则）。`MarkReportUnavailable` 属于报告来源级事实（`missing↔withdrawn` 可切换、同态幂等），保留记录真实来源撤回并保留历史决定，不被旧交付替代状态阻塞。`Closed` 归 `invalid`、纠正旧内容重传拒绝（`WrongEvidence` 映射 `revision_mismatch` 等）在 `delivery/README.md` 对齐。`PointView.superseded` 非契约字段、分页游标 FNV 自校验（非密码学 MAC）及页间写入失效语义保持不变并记录在限制中。
- **R1 非阻塞项 N1–N6 收口**：N1 `execution_reconcile_run` 改用 `store::read_grant_effective`（与 `reconcile_tool_return`/`harness` 一致，撤权长 TTL 旧行不遮蔽有效新许可）；N2 `compose_attempt_link` 与 Run 上下文（`chat_id/message_id/harness_id`）并入 `dispatch_run` 提交与许可核销的同一事务，冲突/失败整体回滚不静默报 `Sent`；N3 `MaterialsAccessAdapter` 按 scope/target 匹配细粒度 `dispatch_grant`（匹配行全撤时 `Revoked` 不回退 coarse），无匹配细粒度行回退会话 coarse 权限属宿主信任边界（见上表与 ADR 0010）；N4 公开适配器构造器 + 13 个 `compose_materials_*` 门面 + 真实 `ProjectFactAdapter`；N5 `compose_subscribe_view` 去掉 `let _ = query;`，核对 `query.id == action.query_id` 且传入 `ViewQuery` 序列化规格与 `events_queries` 已登记规格相等，不一致返回 `EventsFailure::Invalid`；N6 `harness/store.rs` `grant_revoke` 两条 UPDATE 加 `AND revoked=0`（两表重复撤权不再空涨 `revision`，首次撤权仍推进修订并同步两表）。
- **公共契约未改部分及理由**：`ChatAuth` 扩展字段、动作组合返回包装（`*Result`/`*View`）、`Project` 成员列表均未塞进 `contracts/src/api/` 镜像类型——因为 ADR 0009 的测试强制镜像字段与 `design/api/domains/*/contract.json` 的 `exports` 完全相等，而 `design/` 不在 #74 写权限内。上述映射全部在 `compose` 适配层显式完成并由 ADR 0010 记录；对 `contracts/` 的唯一改动是增量元数据 `events.paused`，已附 ADR 0010、schema/md 生成核对和 `handoff` 往返测试。

## 8. 两套离线模拟器对照

已实际复跑全部通过（命令与退出码见第 10 节）：chat 模拟器 13 情景（`--check`）+ 25 单测；events 模拟器 12 情景 `--all --repeat 2`、`--check`（12 个固定预期文件逐字节匹配）、`--selftest` 与 35 单测。模拟器源码与固定预期文件**未修改**。模型差异逐项核对如下：

| 差异点 | 模拟器（#64/#65） | 当前 Rust 八域实现 | 对照/桥接处理 |
| --- | --- | --- | --- |
| 未发状态拼写 | 情景结果写 `not-sent` | 线上与 `Run.states` 统一蛇形 `not_sent` | ADR 0009 `documented` 已登记；#74 契约镜像保持 `not_sent` |
| 候选错误名 vs canonical 码 | `conflict`/`stale`/`reused`/`spent`/`paused` 等候选名 | `ApiError.code` 输出 canonical 蛇形码（`request_mismatch`、`revision_mismatch`、`authorization_spent`、`authorization_withdrawn` 等）；模块 `Failure::candidate()` 保留候选名 | ADR 0009 `errorMapping.rows` 与 `nonErrorCandidates` 做双向映射；#74 补登 `events.paused` 到非错误集合 |
| `accepted` 后主动核对 | #64 模拟器允许 `accepted` 下登记一次“终态核对”查询并推进终态 | `chat.reconcile` 在 `state != Unknown` 直接返回 `queried=false`（终态经回执推送 `apply_receipt` 抵达）；#70 `dispatch.execution_reconcile_run` 对非 `unknown` 也不外查 | 模块既有有意差异（`chat/README.md` 已记录），集成 E2E 断言 `accepted` 再 reconcile 不外查，终态通过 `apply_receipt`/可信观察入账 |
| 外部副作用计数口径 | #64 计数 `acquire/start/send/query`（模拟器 send 计派发）；#65 区分本地入口尝试计数（`pages/subscribes/batch_reads`）与真实外部副作用（`external_queries/dispatches/decision_writes`） | `dispatch` 在 `acquire/start/send/release` 四次窄端口调用上由核心记录状态，外调计数体现在注入的 `ExecutionPort`/`ReconcilePort` 实现；撤权/失权路径保证外调 0 次 | E2E 与模拟端口直接断言核心 `ExecutionPort`/`ReconcilePort` 实际方法调用次数（撤权后 0、重放不增、核对每 Q ≤ 1），与模拟器外部副作用不变量一致 |
| 草稿打开 | 模拟器本地规则 `open_draft` 幂等分配稳定 draftId、不产生修订 | `Chat::open_draft` 同为模块方法幂等打开草稿（本地辅助入口非契约动作） | E2E 调用同一方法核对 `draft.chat_id`；未新增契约动作 |
| 入站冲突留痕 | 模拟器以隔离/拒绝计数表达 | Rust 另落模块内部表 `chat_inbound_conflicts`（不生成契约事件） | R3 修复同 requestId 重试不重复留痕；对外事件类型未新增（契约缺口已记录） |
| 事件指纹与 `CheckpointSaved` | #65 模拟器按不可变事件键去重，使用契约字段 | 修复前 Rust `events` 混入快照指纹、强制 `revision`；修复后按不可变事件载荷指纹并用 `draftRevision` | 修复后与模拟器“同事件重放幂等、契约字段直接可消费”一致，补 Rust 回归测试（未改模拟器预期文件） |
| 行级权限与游标 | #65 模拟器按权限过滤批次并处理游标失效 | Rust `events` 由 `ViewAccessPort.row_permitted`（默认 false）+ `anchor/scope` + `Reader` 上下文三层过滤，撤权关闭订阅 | 桥接测试核对撤权后旧游标/旧订阅不可读；`events_requests` 主键 `(principal, request_id)` 维度按模块原设计保留 |
| 分页与游标稳定性 | 模拟器固定快照顺序 | `delivery` 游标 `dc1...` 为 FNV 自校验非认证 MAC，页间本域写入使游标失效需从头重读；`coordination` 游标为服务端随机 token（`coordination_page_cursor`） | 产品 IPC 层不得信任客户端自编码游标内容；按模块契约处理 `Closed`/`reset`/`revision_mismatch` |

## 9. 按域回退方法

所有回退都不改桌面 v1 四命令和其他域表；业务数据与去重键保留供对账，禁止通过删去重表实现“回退”：

| 域 | 运行期回退方式（fail-closed / 原只读） | 回退后的表现 |
| --- | --- | --- |
| 全部 v0.1 新域（总闸） | 宿主停止调用 `Core` 的 `compose_*` 门面和 `chat`/`dispatch`/`project` 等模块公开写入口；桌面继续使用原 `Core::read/select/save/finish` | 桌面 IPC v1 与本地交接完全不受影响（桌面 v1 本来就不调用这些入口）；v4 附加表闲置不影响 v1 查询 |
| `chat` | 不再给新会话 `SessionPrincipal` 授予 `execute`（或 `dispose`/`external_read`），或回退到模块纯本地草稿/读取路径 | `send_message`/`reconcile` 在门控阶段 `not_permitted` 零外调零核销；已登记尝试保留原状态，Unknown 不重发 |
| `execution`（`dispatch`） | 宿主撤掉 `execute`/`disclose` 权限或把 `ExecutionPort` 换成不返回 lease 的零能力桩（`acquire` 返回 `None`） | 未发尝试记 `not_sent`；已批准许可可经 `RevokeExecutionGrant` 撤回；`dispatch` 未运行时 #13 旧入口仍受跨账本互斥保护 |
| `project` | 恢复使用模块自带 `DenyAllAccess`、`NullTargetCatalog`、`NoDeliveryEvidence` 作为 `ProjectDomain::new` 端口（或停用 `compose_*` 写门面） | 依赖交付/目录/端点的写入全部拒绝或收缩，已有项目/任务只读不受影响；参与关系仍只在 `coordination_participation` |
| `coordination` | 将 `ExecutionCoordinationPort` 换回模块自带 `NoExecutionBridge`，并停用 `compose_set_participation` 等写调用 | `run()` 返回 `None` 触发 fail-closed `outcome_uncertain`/`clarify`；交还/核对桥返回能力未接入而不外调；`coordination_request` 去重与已有步骤/Run 关联保留 |
| `materials` | 恢复默认 `DenyAllAccess`/`DenyAllScope`（`MaterialsDomain::new`/`with_actor` 即此默认），只保留已登记事实查询或完全停外部读 | 外部读与 Git/披露零外调，本地已登记材料元数据仍可读；撤源时已清的派生 lookup 缓存不恢复 |
| `harness` | 不调用 `harness_register*`/刷新/订阅等外部读方法，或对读许可执行撤回 | `harness_refresh`/`inspect`/`subscribe` 无读权即拒绝且端口 0 调用；本地缓存按时间戳只读展示 |
| `delivery` | 会话写权限移除（`Access.write` 非 Live），或停止调用 `compose_delivery_*` 写门面；`DeliveryEvidencePort` 切回 `NoDeliveryEvidence` | 交付登记/关联/判断写拒绝；`project` 依赖交付验收的任务完成被阻断（不凭旧缓存完成）；历史交付只读可读 |
| `events` | 把 `ViewAccessPort` 换成 `grant` 拒绝的实现（默认 `row_permitted=false` 也兜底）；或只保留已入库快照查询而不 `ingest` 新事件 | 新查询/订阅 `Denied` 并触发 #73 关流；撤权后已关闭订阅不可用；不改写任何权威业务域表 |
| 数据库整版本回退 | 停写者 → 用 `.v3.bak` 覆盖回原 `.sqlite`（先删旧 `-wal`/`-shm` 或做 checkpoint 备份恢复）→ 启动仅支持 `user_version <= 3` 的旧核心 | 回到 v3 布局与数据；v4 新增表随备份恢复消失（备份后写入的 v4 数据需从导出记录另行核对，不能靠回滚抹掉已发生外部动作） |

整库回退到 v3 与代码回退的区别：仅 revert 代码而保留 v4 库会让旧核心报 `unsupported schema`（安全拒绝，不破坏数据），因此旧二进制必须与 `.v3.bak` 恢复配套执行。

## 10. 已知限制与后续归属

- **#16 / #26（原生协议与进程池）**：`ExecutionPort`（acquire/start/send/answer/stop/return）、`ReconcilePort`（`lookup`/`lookup_return`）和 `HarnessPort` 的真实实现尚未接入核心；本次全部用合成模拟端口验证核心门控与计数。`harness_advance_generation` 需要由 #16/#26 在连接/实例代次终结时驱动（并同步 `execution_advance_route_generation` 或调用 `compose_advance_harness_generation`）。`harness_writer` 是原生线程归属键表，与逻辑写者键不同，逻辑写者互斥已统一在 `cross_writer_busy`。
- **#17 / #14（产品联调与界面 IPC）**：公共契约动作返回 envelope 多为模块本地 `*View`/`*Result`（如 `SubmitView` 包一层 `run`），对外暴露严格 `design/` `contract.json` 返回 schema 时需在 IPC 边界写显式映射，不能把 `SubmitView` 原样当契约 `Run` 返回。`ChatAuth.dispose` 对应处置权限非契约 6 标准权限之一，宿主需在能力协商/会话策略中显式授予。`ActorContext`/`DispatchCaller` 严禁从 IPC 直接反序列化。`events` 的 `events-read-mutates`（`SubscribeView`/`RebuildView` 等分类 read/read 但写视图派生表）维持 ADR 0009 `documented` 分类。
- **本人未决项**：最小内容留存与原尝试未知时是否允许人工接管仍未决；本次保持 `takeover_allowed=false`、Unknown 不自动重发、未扩大正文留存。
- **材料目录长期授权账本**：核心当前没有通用的长期目录授权 CRUD 账本，`ScopeAccessPort` 适配器读取宿主传入的 `ScopeGrantFact`（每次请求前核对会话 `external_read` 与 `actor`）；目录授权签发 UI/账本若后续立项需单独授权与存储迁移。
- **`materials` 其它已审遗留小项**（本次未改公共契约）：`InspectLocation`/`ReadMaterial`/`InspectGit` 缺 `requestId`（内部 `request_key` 台账适配，同键异参冲突语义不变）；`PreviewGit` 新建分支 `branchId` 存调用方标识、`remote` 无事实表、`remove` 风险聚合未覆盖全部 README 风险；`BrowseMaterials` 契约无观察时间分页字段；`AccessVerdict` 无 `profile_id` 字段（由适配层 SQL 与主体校验补足）。
- **契约与一致性边界**：多进程并发写同一 SQLite 文件未实测（核心模型是单进程唯一写者串行使用同一连接）；`dispatch` 部分动作前置状态检查早于 `requestId` 去重回放（如超时后用旧 `expectedRevision` 重试可能先得到 `revision_mismatch`），调用方超时恢复应先重读对象状态再决定重放参数（已见审计报告）。`delivery` 游标 FNV 非认证 MAC 不可当安全令牌跨信任域使用。
- **静态工具链**：本机 Work 离线 Rust toolchain 未安装 `clippy` 组件（`cargo clippy` 提示未安装），离线规则下不下载安装；已用 `cargo check --all-targets` 与全量 `cargo test` 确认非测试代码与测试代码 **0 warning**。

## 11. 本地验证入口

```sh
# 正式注册后所有模块直接全 crate 编译运行（脚本不再改写 lib.rs）
sh app/cargo.sh test --locked --offline -p records
sh core/src/<chat|project|materials|harness|delivery|events|dispatch|coordination>/run_tests.sh
sh core/src/coordination/run_core_bridge_check.sh

# 两套离线模拟器
python3 -I -B tools/api-fixtures/chat/scenarios.py --check
python3 -I -B -m unittest discover -s tools/api-fixtures/chat
python3 -I -B tools/api-fixtures/events/cli.py --check
python3 -I -B tools/api-fixtures/events/cli.py --all --repeat 2
python3 -I -B tools/api-fixtures/events/cli.py --selftest
python3 -I -B -m unittest discover -s tools/api-fixtures/events
```

八域设计检查入口按各目录实际脚本布局执行（`project`/`files` 的 `check.py` 需非 `-I` 以导入同目录 `example`/`rehearsal` 模块）：见任务报告与第 10 节实测记录。
