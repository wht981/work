# 0010 #74 八域接入核心、统一账本与 v0.1 元数据增量

2026-12-25 · P2-M [#74](https://github.com/wht981/work/issues/74) · 父项 #62 · 关联 [0007](0007-backend-boundaries.md)、[0008](0008-core-review.md)、[0009](0009-public-api-v01-contract.md)

## 背景

#66–#73 的八个领域模块在独立子目录并行交付，#63 在 `contracts/src/api/` 提供公共契约镜像，#64/#65 提供两套离线模拟器。#74 是 Epic #62 唯一集成方，负责把八域正式注册进 `core/src/lib.rs`、折入统一编号迁移、共用 Core 的同一 SQLite 连接，并把并行账本与窄端口接入同一权威事实源。

预集成实测暴露了模块并行时期无法暴露的冲突（详见 #74 任务记录与集成 README）：

1. #67 `project` 的 7 张无前缀表（`projects`、`tasks` 等）与 `002.sql` 桌面交接表撞名，在已含 `002.sql` 的库上 `CREATE TABLE IF NOT EXISTS` 静默跳过，运行时读列失败。
2. 各模块子目录懒建表（`init`）在 `storage.rs` 的 `Immediate` 迁移事务内自开事务会嵌套失败；四套位置 `INSERT` 依赖固定列序。
3. #13 `execution.rs`（`grants/attempts`）、#70 `dispatch`（`dispatch_*`）、#66 `chat`（`chat_attempts` + `GrantKey`）三套许可/写权账本互不放行同一写者；`harness_read_grant` 与 `dispatch_read_grant` 撤回一侧不影响另一侧。
4. `chat` 在自身事务核销许可、commit 后才外调 `exec.submit`，出现“许可已耗但 `dispatch_run` 0 行”与二次核销风险；跨连接核销实测 `database is locked`。
5. `events` 去重指纹混入会随时间前进的来源快照导致同事件重放误隔离；`CheckpointSaved` 契约只有 `draftRevision` 却被强制要求 `revision`；`ViewAccessPort::row_permitted` 默认放行且不核对 `anchorId`/`scopeId`。
6. 契约镜像必须与 `design/api/domains/*/contract.json` 的 `exports` 逐字段相等（ADR 0009 双向测试），因此不能把模块本地视图包装或 `ChatAuth` 扩展字段直接加进公共镜像对象，否则等于反向篡改未评审的 `design/` 基线（`design/` 不在 #74 写入范围）。

本人 wht981 明确授权在公共 API 后端闭环边界内推进 Epic #62 至全部完成（#74 领取授权记录）；本 ADR 只覆盖核心集成、兼容元数据与适配层收口，不授权 UI/桌面入口改动、真实账户、真实模型、进程池或推送发布。

## 已选方案

1. **八域正式根注册与单一存储**：`lib.rs` 注册 `pub mod chat; pub mod coordination; pub mod delivery; pub mod dispatch; pub mod events; pub mod harness; pub mod materials; pub mod project;`（公共执行域为 `dispatch`，原私有 `mod execution;` 与 `pub use execution::Outcome` 保持不变）。`core/src/compose/` 提供绑定受信会话 `SessionPrincipal` 的窄端口适配器与 `Core` 门面；外部 crate 不接触 `Core.db` 裸连接，也没有第二套数据库文件或连接。
2. **编号迁移 004 与 `user_version=4`**：新增 `core/migrations/004.sql`，只含纯 SQL（`IF NOT EXISTS` 建表/索引 + 末尾 `PRAGMA user_version=4;`），不调用任何模块 `init`。`storage.rs` 版本范围改 `0..=4`、循环 `version..4`、`step = 3` 在 `Immediate` 事务内执行 004，升级前自动校验并生成 `<库名>.v3.bak`（`path.with_extension("v3.bak")`）。保留各模块懒建表 `init` 的幂等兼容。
3. **`project` 七表改名（方案 A）**：模块 7 张无前缀表改为 `project_projects`、`project_tasks`、`project_goals`、`project_task_goals`、`project_task_dependencies`、`project_task_links`、`project_task_link_history`；`002.sql` 的 `projects`/`tasks` 保持原名、原列和种子行供桌面 v1/#15 只读兼容。新旧 ID 空间不自动混写（详见 `core/src/compose/README.md` 的 ID 与回退口径）。
4. **单一权威许可与跨账本写权互斥**：
   - `dispatch_grant` 是唯一单次执行许可账本；`execution_submit_run` 在单个 `Immediate` 事务内完成写权检查、许可核销（`execution_spend_grant_in_tx`）、`dispatch_run` 登记、`dispatch_request` 入账。新增调用方 `&Transaction` 上的公开核销 helper，不开第二连接。
   - `chat` 的 `ChatHarnessPort::spend_grant` 适配器在调用方 `tx` 上持久写入预留绑定（`compose_key_reservation`），不提前烧 `dispatch_grant`；`chat_attempts` 提交后由 `ChatExecutionPort` 适配器调用 `execution_submit_run`（内部桥显式排除该 chat 自身的 `request_id`，其他写者仍互斥），保证只要 `dispatch_grant` 被消耗就必有对应 `dispatch_run`（含 `not_sent` 及回执），并用 `compose_attempt_link` 持久关联业务 `requestId ↔ run_id`（R1 起与 Run 登记、许可核销同一事务写入）。`exec.submit` 失败但未建 Run 时不核销许可。
   - 跨账本写权互斥由 `core/src/ledger.rs` 统一查询 `attempts`（#13）、`chat_attempts`、`dispatch_run` 三张账本的活写权；#13 `Core::dispatch`、#70 `SubmitRun`、`chat` 发送均在各自写事务内调用，同一 `(source, account, profile, thread/route_ref)` 不能双发。
   - 外部只读核对/外查读权以 `dispatch_read_grant` 与 `harness_read_grant` 同事务双写镜像保持完全一致；两侧按 id 撤权或新增的按主体（`source+account+profile`）全撤接口都同时更新两表。选权采用“有效未撤回未过期许可优先，无有效许可时才回退最新行区分撤回/过期”的两步规则（`grant_effective`/`read_grant_effective`），既不让撤权长 TTL 旧行遮蔽有效新许可，也不丢失 `withdrawn`/`expired` 区分。
   - 共享额度池在 `dispatch_budget_pool`/`dispatch_scope_pool` 按 `pool_id` 单计数器扣减（同一 `Immediate` 事务扣减，ZeroSend 不自动退还次数），支持兄弟步骤共用 `limitRef`。
5. **Run 溯源与 #71 桥接**：`execution_link_run_origin` 补 `retryOf` 同来源/账户/档案校验、已冻结不同 `retry_of` 禁止改写（同值幂等、None 保留原值）和父链/重试链防环；新增 `RunContext` + `execution_bind_run_context` 允许 `chatId/messageId/sessionId/harnessId/botId/deliveryIds` 从 NULL 一次性绑定且不可二次改绑（不改写 Run `state`/`revision`）。`execution_link_run_origin` 仅链接来源、不重写 `retry_of` 为空。`Chat` 与 `dispatch` 内部借用改为共享 `&Connection`（事务用 safe Rust 的 `Transaction::new_unchecked(..., Immediate)`），彻底消除 `&mut Connection` 与 `&Core` 共存的 E0502，零 `unsafe`。#71 使用 R3 三段式（`precheck` → 计划上 `run_bridge`/`apply_bridge` → `commit`）接 `ExecutionCoordinationPort`，`execution_read_run` 的任何 `Err` 映射为 `run()` 的 `None`（fail-closed），交还/核对请求号派生 `:return`/`:reconcile-return` 子号避免跨动作撞 `dispatch_request`。`ExecutionPort` 的租约在闭包外统一释放，authority check 返回 `Err` 也必释放租约。`manager=true` 显式禁止 `decide_grant`/`submit_run`。
6. **`events` 一致性修复**：去重指纹改为只基于事件自身不可变归一化内容 `n.content`（含载荷与声明修订），来源快照随后前进时重放同一事件返回 `Replayed`，同 `eventId` 异载荷仍 `Quarantined`；`CheckpointSaved` 的 `normalize_event` 使用契约已有的 `draftRevision`（不要求也不注入契约外 `revision`）；`ViewAccessPort::row_permitted` 默认改为 `false`（`AllowAllAccess` 显式覆写为 `true`），`RowFact` 增加可选 `anchor_id`/`scope_id`（`serde(default)`，本地端口类型非契约对象），`view_visible` 强制 `row.anchorId == query.anchorId` 与 `row.scopeId == query.scopeId`（None 不通配），快照适配器同时按真实归属填充并裁剪。
7. **公共契约最小增量（唯一一处 `contracts/` 改动）**：在 `contracts/src/api/mod.rs` 的 `errorMapping.nonErrorCandidates` 增量登记 `{"domain":"events","name":"paused","kind":"lifecycle"}`（`events::Failure::Paused` 在模块内 `canonical()` 为 `None`，属生命周期类别而非线上错误），同步更新 `contracts/src/api/tests.rs` 的已审候选集合并运行 `node contracts/api.generate.cjs --write` 更新 `contracts/api.v0.1.schema.json` 与 `contracts/API-v0.1.md`。桌面 IPC v1 生成物（`desktop.d.ts`、`desktop.schema.json`、`API.md`）零改动。八域镜像类型/动作/事件字段零改动；`ChatAuth`（含 `account_id/profile_id/dispose/external_read`）、`DispatchCaller`、`Access`、动作组合结果视图保留为模块本地/适配层类型，由 `compose` 在会话边界显式映射，不伪造第二套公共契约实体。
8. **可信身份与命名空间**：适配器只接收受信宿主构造的 `SessionPrincipal`（不可 `Deserialize`、不从 IPC 直接反序列化 `ActorContext`/`ChatAuth`），由它派生 `ChatAuth`、`DispatchCaller`、`delivery::Access`、`ActorContext`、`Reader`；`ProjectDomain` 的 `actor` 参数一律取 `session.actor_id()`。跨动作或跨域复用业务 `requestId` 时由桥接层派生确定性步骤子号（`<req>:submit`、`<req>:reconcile:<queryId>`、`<scopeId>:approve`、`<scopeId>:decide`、`<req>:return`、`<req>:reconcile-return`），业务关联仍存于 `compose_attempt_link` 与 `Run.messageId/chatId`。

## 取舍

- 不为 `ChatAuth` 扩展字段、本地 `*View` 返回包装新建契约类型：避免与 `design/` 候选 `exports` 镜像约束冲突；线上严格信封映射留到产品 IPC 装配（#17/#14）时按候选 `contract.json` 声明执行。
- `nonErrorCandidates` 仅补 `events.paused`；`events` 的 `clarify` 在模块内未设独立 `Failure` 变体（多义/歧义由上游按 `invalid`/`target_mismatch` 表达），`ForeignArchive` 映射 `invalid`、`TargetMissing` 映射 `target_missing`，均在映射矩阵语义内，不塞入非错误集合。
- 读权双表采用同事务镜像而非删表：保留模块独立测试与潜在直读兼容，且以公共 API 统一读写消除分叉；直接绕过 API 手工只改一张表的 SQL 不受支持。
- 共享额度池为可选扩展：未绑池的 scope 仍按原 `dispatch_scope_limit` 记账，行为与 #70 完全一致。

## 影响与兼容策略

- **旧调用方与桌面 IPC v1**：桌面四命令、`Outcome` 九名、v1 生成物与兼容基线完全不变。桌面 v1 只走 `read/select/save/finish`（`app` 未调用 #13 `dispatch`）；#13 `Core::dispatch` 增加跨账本互斥只会在真实并发写者冲突时提前返回 `Outcome::Busy`（比旧版错误放行更安全）。
- **v0.1 契约消费者**：`nonErrorCandidates` 是描述符中的候选分类元数据数组，新增 `events.paused` 属向后兼容的增量（不改变 `actions/objects/events` schema，不改变线上请求/响应结构，`ApiError.code` 目录不变）。旧消费者忽略未知非错误元数据即可继续运行；若客户端严格按集合做穷尽分类，`events.paused` 归入 `lifecycle`（与 `reset`/`closed` 同类处理）。
- **数据库升级顺序**：先升级核心二进制并运行迁移（v3→v4 自动备份 `.v3.bak`，事务原子提交/回滚），再启用各域 `compose_*` 入口。v4 核心拒绝 `user_version > 4` 且不破坏文件；仅支持 `0..=3` 的旧核心打开 v4 库会返回 `unsupported schema`（不写入数据），因此旧核心需配合 `.v3.bak` 或快照回退使用。若旧库曾被预发布实验代码懒建过缺列的模块表，不在官方 v3 升级承诺内，需按模块表重建派生表（八域派生表可从来源重建，业务事实表不在预发布库承诺内）。
- **回退与按域回退**：整版本回退优先停服务、恢复 `.v3.bak` 到原库路径并换回旧核心；仅回退 v0.1 元数据改动可删除该 `paused` 条目后重跑 `node contracts/api.generate.cjs --write`。各域运行期回退方法见 `core/src/compose/README.md`（每域窄端口可替换为模块自带 fail-closed 实现，不影响其他域与桌面 v1）。按生命周期规则迁移与 ADR 只追加不原地改写，后续修订以新编号 ADR/新迁移记录。
- **回退窗口与移除条件**：旧 #13 `Core::dispatch` 入口保留为兼容只读/测试入口但已接入统一写权互斥；消费者全部迁移到 #70 派发且经本人验收前不移除旧表（`projects`/`tasks`/`grants`/`attempts`/`receipts`）与旧入口。最小内容留存与“原尝试未知是否允许人工接管”仍属本人未决事项，本次不扩大留存、不开放接管（`takeover_allowed` 保持 `false`）。

## 重新讨论条件

- 八域 `design/api/domains/*/contract.json` 或 `design/api/v0.1/` 基线正式修订，需要同步镜像字段、`nonErrorCandidates` 或事件信封映射时。
- 需要把模块本地组合视图/`ChatAuth` 提升为线上严格契约对象时，须先更新设计候选评审并另立 ADR、按版本协商升级。
- 需要跨进程多写者并发、跨库外部核销或改变 `Unknown` 接管/最小留存政策时，须本人重新决定。


## R1 审查返工补充（2026-12-25，同一未合入分支修订）

独立审查 `kimi-review-74-r1` 对 `2f0ae03` 提出 B1–B3 与 N1–N6；本分支在同一未合入 ADR 中追加记录这些收紧，不改动任何 v0.1 线上 schema：

1. **B1 参与管理资格与 `in_scope`**：`can_manage_participation` 在会话 `write` 之上只认显式管理资格：`CoordHostInputs.manageable_containers` 包含该 `container_id`、非空 `container_id == session.scope`（容器存在未删）、或 Team `owner_id == actor.user_id`。`manageable_containers` 是**宿主信任输入**，由宿主按真实管理关系构造，绝不从 IPC/请求参数直接反序列化填充；Project 成员读取仍只看有效 Participation（管理权不自动赋予读权）。`in_scope` 只表示容器归属（`container_id == scope_ref` 或宿主 `container_scope_bindings`），删除 `scope_ref == session.scope` 恒真比较。
2. **B2 三键跨账本互斥**：`route_id`（`chat_attempts.route_id`）、`route_ref`（`dispatch_run.route_ref`）与原生/`req.thread` 属不同字符串空间，统一在 `core/src/ledger.rs` 用候选原始集合 `raws` 同时展开 JSON 元组键 `writer_key(source,account,profile,raw)` 与裸字符串 `raw` 比对；裸 `chat_attempts.route_id` 额外按 `frozen` camelCase `sourceId/accountId/profileId` 限定同 `(source,account,profile)`，防止跨账户同字符串误伤。只查活写者（`unknown`/`accepted` 且 `writer=1`/`writer_held=1`），`not_sent` 与终态行不阻塞。
3. **B3 `events` anchor/scope 非通配与双层防御**：`view_visible` 要求 `row.anchor_id` 与 `row.scope_id` 分别为 `Some` 且与查询严格相等，`None` 永不作通配；`LinkFact` 以 `anchor_ids`/`scope_id` 携带真实归属项目并展开行。适配层 `row_permitted` 无论 `anchor_id` 是否为 `None` 都核会话读权限、有效读许可与底层任务所属 `project_links` 归属，项目不存在时 fail-closed；`anchor_permitted` 对已存在 Project 查有效 Participation、对已存在未删 Chat 查会话 `read`、未知/不存在 anchor 拒绝。合法非 Project 锚点目前仅支持已存在未删 Chat（需显式归属 `anchor_id` 且 `scope_id` 与行一致），其它非 Project 锚点待契约扩展后再加。
4. **N3 `materials` 权限匹配与 coarse 回退信任边界**：`MaterialsAccessAdapter` 优先按 `permission` + `account/profile/actor` + `scope_id`（`s.id`/`s.route_ref`/`s.limits_ref`）+ 目标（`object_id` 回退 `source_id` → `s.target_id`）匹配 `dispatch_grant`。存在匹配细粒度行时严格遵守 `Granted`/`Revoked`/`Expired`，已撤范围绝不回退会话 coarse 放行；**没有任何匹配细粒度行时**，回退到宿主已核实的会话 `SessionPrincipal` coarse 权限给 `Granted`（同时仍要求会话含该 `permission` 且 `actor` 匹配）。这是有意的宿主信任边界：`dispatch_grant` 细粒度行在此承担“显式收窄/撤回”职责，会话 coarse 权限仍是材料模块动作的基线准入；宿主若需全量细粒度管控，应为每个材料 scope 预建 `dispatch_grant` 行。
5. **N4 外部构造器与 materials 门面**：适配器以 `pub fn for_core`/`new` 暴露给外部 crate（字段保持私有，`SessionPrincipal` 不可 `Deserialize`），`Core` 公开 13 个 `compose_materials_*` 方法并默认装配真实 `ProjectFactAdapter`；未改 `materials` 公共契约字段，外部 IO 端口仍由宿主按次注入。
6. **N5/N6**：`compose_subscribe_view` 校验传入 `ViewQuery` 与 `query_id` 对应已登记规格完全相等（不等返回 `invalid`）。`grant_revoke` 仅更新 `revoked=0` 行，重复撤权不再空涨 `revision`（首次撤权修订仍 +1 且两表同步）。


## R2 审查返工补充（2026-12-25，多锚点投影键生命周期与 remove 通知）

独立复验确认 B1/B2/R1 版 B3 泄露与 N1–N5 已修复，指出多锚点 TaskLink 投影 `row_id` 仅在多锚点时加 `@anchor` 后缀、而 `ConfirmedAbsent` 仍用裸 `base` 单行墓碑导致的生命周期不自洽（F-R2-1）。本补充不改变 `004.sql` 表结构、不新增列：

1. **恒定键与单一构造来源**：TaskLink 行 `row_id` 恒定为 `link_anchor_row_key(base, anchor)`（即 `"{base}@{anchor}"`，单锚点同格式），`source_id` 恒为 `base = link_key(task,kind,target)`；`link_fact_row`、增量 ingest、`row_for_event` 的 `TaskLinkChanged` 臂与 `read_projection` 共用同一 helper，增量投影与 `RebuildView` 键空间一致。删除墓碑不再产生 `anchor_id=None` 的裸键行，而是针对每个待清理的旧键复制其真实 `row_id`/`anchor_id`/`scope_id`。
2. **同事务清理不变量**：去重/冲突判断通过后，在 ingest 事务计划内按 `source_id == base`（SQL `instr` 候选粗筛 + Rust 精确比对，不用未转义 `LIKE`）收集该链接全部现存键；目标键集合为 `Present` 非空去重锚点键集，`ConfirmedAbsent` 或空 `anchor_ids`（任务无项目归属）时为空集。所有不在目标集合的旧键同事务从 `events_projection`/`events_query_snapshots` 删除、写 `events_log` 发 `remove` 并写入 `events_current` 墓碑；目标键正常 upsert，且 `deleted` 墓碑键被当前权威 `PairRead::Present` 重新包含时允许同链接修订号恢复 upsert。重放同 `eventId` 在进入清理前短路返回 `Replayed`。
3. **活行权限与 remove 通知分离**：`EventsAccessAdapter::row_permitted` 对 `TaskLink` 活行追加 `project_task_links.mark IS NOT NULL` 核对（纵深防御，即使外部残留行也进不了 `query_view`）；`ViewAccessPort` 新增默认委托 `row_permitted` 的 `row_permitted_for_removal`（对实现者向后兼容），`change_for_log` 仅对删除日志的 `old_fact` 可见性调用它，`EventsAccessAdapter` 在其中跳过 `mark IS NOT NULL` 活态项而保留会话/读许可/scope/anchor 参与鉴权。`row_for_event` 补齐 `("chat","MessageSaved")` 臂并绑定真实 `chat_id` 锚点与权限。
