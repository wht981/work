# core/src/events · 查询、事件与权限变化同步（#73 / P2-L）

设计依据 #48（`design/api/domains/events/`），公共对象、事件与动作类型全部
复用 `handoff::api::events`（ADR 0009），不另建第二套公共类型。本模块提供
核心后端的投影、回放和订阅同步接口。#74 已接入核心，桌面命令不在本域维护。

## 模块边界

- 稳定约束 摄入失败不留下局部投影和去重记录，也不替读者推进游标。补读失败保留上次进度。重放缓存前重新核权。
- 当前实现 [摄入与去重](domain/ingest/README.md)按到达顺序判断事件。[订阅补读](domain/subscription/README.md)按可见事务交付。[查询重建](domain/query/README.md)只切换本查询的快照。
- 演化条件 若修改重复事件返回值需要调整订阅过期规则，先检查是否把事件身份与读者进度混用。若首屏和重放可见性不同，先核对共用的行权限判断。
- 入口 `domain.rs#ingest_events`
- 反例 `tests/atomicity.rs#failed_second_seen_write_and_failed_progress_roll_back_then_retry_once`

从仓库根运行 `sh core/src/events/run_tests.sh --lib events::tests::atomicity::`。
核对去重写入中断、补读中断和原位置重试。两项规则的改前改后对照见 [#98 演练记录](LOCALITY.md)。

## 覆盖的 contract actions

`contract.json` 五个动作全部实现为 `EventsDomain` 方法：

| 动作 | 方法 | 说明 |
| --- | --- | --- |
| QueryView | `query_view(reader, action, query)` | 首次登记 `ViewQuery`（同 `queryId` 不可变条件，换条件 `conflict`），返回 `ViewPage` + 完整 `ViewRow`；非末页只给 `pageCursorId`，末页给 `changeCursorId`。按 `updatedAt` 降序、稳定行键升序。分页快照存原始行并在每次续页按**当前** `view_visible`/`row_permitted` 逐行过滤。 |
| SubscribeView | `subscribe_view(reader, action)` | `requestId` 幂等：同主体同请求号同冻结输入返回原有效订阅，同号异参 `conflict`，已关闭 `closed`。新建时只接受查询或重建返回的初始 change 游标（页游标或另一订阅的进度游标 `reset`）。 |
| ReadViewChanges | `read_view_changes(reader, action)` | 从订阅进度游标补读一个完整可见事务（不拆同事务多行），`more` 指示该截点还有可见变化；空批不推进游标。同一游标重放返回已形成的相同批次；重放缓存前按**当前**权限逐项过滤，隐藏对象不再返回旧行/正文。 |
| CancelView | `cancel_view(reader, action)` | 释放本人订阅与待发批次；重复、未知或他人句柄同样无内容；失去内容权时仍允许清理自己的句柄；身份无法验证时 `denied`。 |
| RebuildView | `rebuild_view(reader, action)` | 先完整鉴权再取快照，影子构建完成后同一 SQLite 事务只替换**本查询拥有的快照**、递增该查询代次并关闭该查询旧订阅；不覆盖其他查询/读者的共享档案投影。失败保旧视图与旧句柄。 |

内部还提供 `ingest_events`（可信核心事件回放入口）、
`pause_view`/`resume_view`（连接中断暂停/按最后持久化游标恢复）与
`prune_before`（保留窗口清理）。

## F9 分类陷阱与 read/read 适配

`contract.json` 把五项都标为 `effect=read, permission=read`；但
`SubscribeView`/`CancelView`/`RebuildView`（以及 `QueryView` 首次登记查询与
签发游标）会改变视图派生状态。本模块按“不写业务事实、无外部副作用”解释
该分类（与 `contracts` 的 gaps `events-read-mutates` 一致），实现上仍按写
事务处理：

- `SubscribeView` 使用 `(principal, requestId)` 幂等键，重放不重复建订阅；
- 每次摄入在一笔 SQLite 事务中写投影、日志和去重台账。开订阅原子登记句柄、起点与请求，后续每次补读把新游标、批次缓存和进度一起提交。
- `RebuildView` 在影子快照完整后才原子切换本查询快照并关闭该查询旧订阅；
- 这些状态仅限视图派生，不改写任何权威业务域表。

该张力供 #74 契约核对，不静默把有状态动作当无副作用纯读。

## 公共类型复用与窄端口

- 公共类型：`ViewQuery`、`ViewRow`、`ViewPage`、`ViewSubscription`、
  `ViewBatch`、`ViewChanged` 及五个输入动作均直接使用
  `handoff::api::events`。`ViewPageResult`/`ChangeBatchResult` 只是在契约
  结果旁附带随批完整行。
- `ViewAccessPort`（权限端口，#70/#71 接线）按统一裁定分三层：
  1. **身份核实前**：`identity_verified=false` 一律 `Denied` 且**零副作用**
     （不读/写任何 query/订阅/请求/去重账本，不关闭/修改订阅）。整体
     `grant(None)` 允许（且未过期）后才进入 query/订阅操作。
  2. **撤权/过期（整体拒绝）**：身份已核实但 `allowed=false` 或
     `now>=expires_at`（等于期限即失效）时，`QueryView`、`RebuildView`、
     `SubscribeView`、`ReadViewChanges`、`pause_view`、`resume_view` 全部
     走 `precheck_reader`：按主体匹配上下文关闭其未结订阅（含暂停状态）
     （一次性迁移 `closed`）并返回 `Denied`，快照端口调用增量为 0；其他
     主体订阅不受影响。
  3. **查询级范围拒绝**：`grant(None)` 允许但 `grant(Some(query))` 拒绝时，
     六个动作统一经 `precheck_query` 关闭该查询的订阅（按 archive/queryId
     一次性状态迁移为 `closed`，不删批次/游标缓存）并返回 `Denied`；
     live/closed/缺失句柄在查询级拒绝下均返回同一 `Denied`，重复重放不再
     写账本；`SubscribeView` 不新建订阅/请求；`QueryView`/`RebuildView`
     不写查询或游标、不调用快照。合法权限下，已 closed 句柄的
     `pause_view`/`resume_view`/`ReadViewChanges` 返回 `Closed`，缺失句柄
     返回 `Denied`（正常生命周期，不属于 query 级 oracle）。
  `row_permitted` 对无权限对象过滤，不泄露存在性或历史。
- `SnapshotReadPort`（窄只读快照端口）：`read_rows` 重读普通事件来源行，
  `read_link_pair` 按 `(taskId, targetKind, targetId)` 重读关联对，
  `read_projection` 为 `RebuildView` 提供完整快照。实现方由 #74 接到各
  权威域；模块只读，绝不跨库写其他域表，也不把事件载荷直接当业务事实。
- `IncomingEvent`/`RowFact`/`LinkFact`/`Reader` 等是内部基础设施与端口适配
  类型，不镜像或替代公共契约类型。

## 语义要点

- **四元组去重与冲突隔离**：去重键 `(archive, source, account, eventId)`；
  指纹只取归一化事件的不可变内容。快照仍须重读，来源后来发生的变化不进入原事件指纹。同
  四元组同内容重放 `Replayed` 且不推进修订/日志；异内容隔离为
  `same-event-different-content`，同修订异内容隔离为
  `same-revision-different-content`。去重/隔离台账**只存 128-bit 十六进制
  去重指纹**（双通道 FNV-1a 风格自写非密码学哈希，不加依赖）与来源元数据，
  不复制事件载荷、摘要或旧正文；隔离条目按指纹去重，不覆盖已接受投影。
  该指纹只用于冲突检测/去重，不是隐私加密，低熵输入仍可能被枚举；若需要
  抗枚举需由上层另行加盐/加密。#74 为本项最终安全边界核对方。不同账户/
  来源/档案的同 eventId 各自独立。
- **保留窗口**：`prune_before(seq)` 设置下界并真正删除窗口外的日志、去重/
  隔离指纹、批次缓存与订阅进度，并推进 `events_log` 的 sqlite_sequence；
  新游标基线取 `max(MAX(seq), retention_floor)`，因此清理后新建
  QueryView/SubscribeView/ReadViewChanges 立即可用且不会跳过下一条日志。
  游标位置小于下界即 `reset`，旧依据不可从表恢复。
- **乱序与单调**：旧修订（含删除后迟到记录）`Stale`，不覆盖较新状态也不
  复活已删除行；`summary_visible=false` 的私有字段更新不移动公开行、排序、
  时间或可见修订。缺失时间戳保留 `None`（`RowFact.updated_at` 为
  `Option`），不伪造当前时间或填 0 排序；关联快照 `updatedAt` 为空按不完整
  `reset`。
- **信封适配**：模块内 `envelope_mapping` 显式记录来源字段：`ViewChanged`
  身份为 `id`，chat/harness/project（三类）无时间戳，其余为
  `occurredAt`/`at`/`recordedAt`；未知事件、缺身份/修订、坏类型、或
  `source` 与事件类型所属域不一致返回 `unsupported`。可选
  `set_local_archive` 提供单档案 `foreign-archive` 边界。
- **事务原子性**：`ingest_events` 先完成全部快照重读与规划再开写事务；任一
  条校验失败/快照缺失/不可用时不写投影、日志、游标与去重记录。关联批次
  遇到隔离冲突时整批回滚，仅保留隔离记录待核。
- **关联双端**：`TaskLinkChanged` 缺 `linked`/`mark` 绝不推断解绑，只按
  `taskId`/`targetKind`/`targetId` 重读快照；缺端、不完整、过期或端对不
  匹配整批 `reset` 且不部分更新；仅 `ConfirmedAbsent` 确认解除才移除该对；
  共用 `changeId` 的两条通知各自按 eventId 去重，不合并推断另一端。
- **撤权、分页与订阅**：撤权/过期后旧页游标次页、旧 change 游标、重建与
  旧订阅全部拒绝且快照端口调用为 0；订阅转 `closed`。重授（授权修订递增）
  后旧页游标/旧游标 `reset`，旧订阅与旧 requestId 保持 `closed`，必须新快照
  与新订阅；首屏后续页与已缓存批次重放均按当前 `row_permitted` 过滤，隐藏
  对象不再泄露；授权隐藏对象不通过 remove/upsert 泄露存在性。
- **换代与断线**：`rotate_epoch("connection"|"service")` 递增代次，旧订阅
  `closed`、旧游标 `reset`、旧代事件 `IgnoredOldEpoch` 且不进入去重/投影；
  连接中断走 `pause_view`（读取 `paused`）与 `resume_view`，从最后已持久化
  游标恢复，重放已处理批次幂等。
- **重建**：每个查询在 `RebuildView` 后拥有独立快照表
  `events_query_snapshots`；重建只替换本查询快照并递增 `query_epoch`，
  旧游标/旧订阅失效，其他查询、其他读者与全局事件投影不受影响。重建对
  全局 `events_current` 只做单调合并（仅在更高修订或无既有值时更新），旧
  快照不会降低全局当前值，迟到低修订事件仍被 `Stale` 拒绝；后续事件变化
  同步到所有已重建查询快照。快照不可用或不完整时保留原可用投影、游标与
  订阅。
- **模式过滤**：`search` 仅在公开摘要匹配；`today` 要求 `due_day` 与查询
  日期相等（`modes` 含 `today` 不能绕过日期）；`links`/`unresolved`/
  `progress`/`members` 按来源类型或端口标签匹配。

## 存储与接线（#74 核对）

`init(&Connection)` 幂等建 15 张 `events_*` 表：元数据、代次日志、查询绑定、
查询快照、当前/可见投影、去重、隔离、事务、日志、游标、订阅、订阅进度、
请求幂等与批次缓存。去重/隔离列为 `fingerprint`/`record_seq`（无正文），
游标带 `owner_subscription` 防止跨订阅开新流。全部复用 Core 的同一 SQLite
连接/文件，不开第二个数据库或连接，不碰 `core/migrations/`。写入方法不
嵌套事务；由档案唯一核心串行调用。模块初始化 DDL 供 #74 在接入事务内核对
调用。

## 运行测试

```sh
sh core/src/events/run_tests.sh
```

本树已在核心注册，脚本直接运行 records 包测试。仅验事件域时运行
`sh core/src/events/run_tests.sh --lib events::`，确认执行数非零。
测试使用合成端口、内存 SQLite 和独占的临时文件，重开测试结束后删除文件。

## #74 接入前的核对项（历史，后文记录落实结果）

- **#63 候选映射登记**：`Failure::Paused`（`read_view_changes` 在断线时
  可达）属生命周期类别，但 #63 `events` nonErrorCandidates 仅登记了
  `reset`/`closed`，需 #74 登记 `paused`；events README 的 `clarify` 未实现
  单独变体（多义/歧义条件按 `invalid`/`target_mismatch` 上游处理）；模块内部
  `ForeignArchive` 映射到 canonical `invalid`、`TargetMissing` 映射到
  `target_missing`，均未在 #63 events 候选表登记，需 #74 对照错误矩阵。
- **today 时区换算**：`ViewQuery.day`/`zone` 已做公历日期与 IANA 形状校验；
  本地日初至次日日初的真实时区换算由 `SnapshotReadPort` 提供预计算的
  `RowFact.due_day`（不引入时区数据库依赖），#74 接线时需核对真实时区边界。
- **事件信封统一字段**：`ViewChanged.id` 与 `occurredAt`/`at`/`recordedAt`
  差异按 ADR 0009 eventEnvelope 偏差表在模块内显式适配；若 #63 后续统一
  字段，需同步修改 `envelope_mapping` 与测试。
- **F9 read/read 分类**：候选把有状态的订阅/取消/重建标为 read/read，
  需要的契约补充见上文；#74 应确认线上分类与请求幂等要求。
- **anchorId/scopeId 过滤责任**：当前 RowFact 没有 anchor/scope 字段，
  `ViewQuery.anchorId`/`scopeId` 只冻结在查询条件与游标绑定中；真实行级
  锚点/范围裁剪由 `SnapshotReadPort.read_rows`/`read_projection` 与
  `ViewAccessPort.row_permitted` 负责。#74 接线时需核对端口按 anchor/scope
  裁剪，否则重建同步到查询快照的行可能跨范围。
- **撤权关闭后的旧缓存清理**：撤权/过期会关闭订阅并让旧游标失效，响应路径
  按当前权限过滤；但旧 `events_batches` 与游标快照中的内部原始行不会在关闭
  瞬间同步擦除（订阅已 closed 不可达）。#74 需确定物理清理/加密擦除策略
  与保留期。
- **未测边界**：多进程并发、真实跨域数据库接线、真实时间时钟与时区库、
  跨事务背压、真实外部来源/UI；本模块测试使用合成端口与内存 SQLite。

## #74 集成后状态（2026-12-25）

- 15 张 `events_*` 表已并入 `core/migrations/004.sql`（连同 1 个显式索引），模块正式根注册；窄端口在 `crate::compose` 接到各权威域只读重读（含 `read_link_pair` 精确三元组重读与 4 个 coordination 事件 `source="coordination"`、`kind` 取事件名而非 `payload.kind`）。
- **去重指纹**：`immutable_fingerprint` 只含事件自身不可变归一化内容（`kind`/`eventId`/声明版本/时间戳/载荷），不再混入重读到的当前来源快照；来源前进后重放原事件返回 `Replayed`，同 `eventId` 异载荷仍 `same-event-different-content` 隔离。隔离指纹仍是非密码学 32-hex 哈希，不存载荷正文。
- **`CheckpointSaved`**：`normalize_event` 对该类型使用契约字段 `draftRevision` 归一化版本，原契约 JSON（无 `revision`）可直接 `Applied`，不塞契约外字段。
- **行级权限与范围裁剪**：`ViewAccessPort::row_permitted` 默认改为 `false`（`AllowAllAccess` 显式覆写为 `true`）；`RowFact` 新增可选 `anchor_id`/`scope_id`（`#[serde(default)]`），`view_visible` **严格**要求 `row.anchor_id == Some(query.anchorId)` 且 `row.scope_id == Some(query.scopeId)`——`None` 绝不作为任意 anchor/scope 通配（无项目归属的 Task 行或 `anchor_id=None` 的行不会混入具体项目视图）。`LinkFact` 新增 `anchor_ids`/`scope_id`，TaskLink 每个归属 anchor 的投影 `row_id` **恒定**为 `TaskLink|task|kind|target@anchor`（单锚点也带后缀），`query_view`/`RebuildView` 均经过 `row_permitted` 与 `view_visible` 双重过滤；`compose` 适配器还在 `row_permitted` 中反查 `project_links` 核对行所属项目并对不存在项目/未知 anchor fail-closed。撤读许可会使 `ViewAccessPort` 适配器返回 `allowed=false` 并由 #73 `precheck_*` 关闭匹配订阅；重新授权新许可也不会复活旧 `closed` 订阅；撤销 Participation 会拒绝该 `anchorId` 查询并关闭其订阅/过滤行。
- **候选映射（接入时已收口）**：`paused` 已登记进 #63 `nonErrorCandidates`（`kind: "lifecycle"`）。`clarify` 未设独立 `Failure` 变体（歧义由上游 `invalid`/`target_mismatch` 表达，不属 nonError）；`ForeignArchive` 映射 canonical `invalid`、`TargetMissing` 映射 `target_missing`，均有测试核对。`F9 read/read` 分类维持 ADR 0009 `documented` 解释；`today` 的 `due_day` 预计算与本地日界职责不变。

- **TaskLink 多锚点生命周期（R2 F-R2-1）**：解绑（`ConfirmedAbsent`）或锚点收缩/任务无项目归属（目标锚点集为空）时，在过 `eventId` 去重后于同一 ingest 事务内按 `source_id == base` 找出 `events_projection`/`events_current` 中属于该链接的全部现存键，对所有不在目标键集合的旧键逐键生成带原 `row_id`/`anchor_id`/`scope_id` 的 `deleted=true` 墓碑（`updated_at` 取事件时间戳），从投影删除、写 `events_log` 发 `remove`（`row_id` 为客户端已知行键、`value_id=None`）并在 `events_current` 留墓碑防旧修订复活；重放同 `eventId` 返回 `Replayed` 不重复清理。`ViewAccessPort` 新增带默认实现的 `row_permitted_for_removal`（默认等于 `row_permitted`），`change_for_log` 只对删除日志的 `old_fact` 调用它，使已解绑链接的已授权订阅者仍能收到 `remove`（活行查询仍由 `row_permitted` 拦截 `mark IS NULL` 残留）。
