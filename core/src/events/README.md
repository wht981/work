# core/src/events · 查询、事件与权限变化同步（#73 / P2-L）

设计依据 #48（`design/api/domains/events/`），公共对象、事件与动作类型全部
复用 `handoff::api::events`（ADR 0009），不另建第二套公共类型。本模块提供
核心后端的投影/事件回放/游标/订阅同步接口，不接产品入口。

## 覆盖的 contract actions

`contract.json` 五个动作全部实现为 `EventsDomain` 方法：

| 动作 | 方法 | 说明 |
| --- | --- | --- |
| QueryView | `query_view(reader, action, query)` | 首次登记 `ViewQuery`（同 `queryId` 不可变条件，换条件 `conflict`），返回 `ViewPage` + 完整 `ViewRow`；非末页只给 `pageCursorId`，末页给 `changeCursorId`。按 `updatedAt` 降序、稳定行键升序。 |
| SubscribeView | `subscribe_view(reader, action)` | `requestId` 幂等：同主体同请求号同冻结输入返回原有效订阅，同号异参 `conflict`，已关闭 `closed`。只接受 change 游标（页游标 `reset`）。 |
| ReadViewChanges | `read_view_changes(reader, action)` | 从订阅进度游标补读一个完整可见事务（不拆同事务多行），`more` 指示该截点还有可见变化；空批不推进游标。同一游标重放返回已形成的相同批次。 |
| CancelView | `cancel_view(reader, action)` | 释放本人订阅与待发批次；重复、未知或他人句柄同样无内容；失去内容权时仍允许清理自己的句柄；身份无法验证时 `denied`。 |
| RebuildView | `rebuild_view(reader, action)` | 先鉴权再取完整快照，影子构建完成后同一 SQLite 事务原子替换投影、递增该查询代次并关闭旧订阅；失败保旧视图与旧句柄。 |

内部还提供 `ingest_events`（可信核心事件回放入口）与
`pause_view`/`resume_view`（连接中断暂停/按最后持久化游标恢复）。

## F9 分类陷阱与 read/read 适配

`contract.json` 把五项都标为 `effect=read, permission=read`；但
`SubscribeView`/`CancelView`/`RebuildView`（以及 `QueryView` 首次登记查询与
签发游标）会改变视图派生状态。本模块按“不写业务事实、无外部副作用”解释
该分类（与 `contracts` 的 gaps `events-read-mutates` 一致），实现上仍按写
事务处理：

- `SubscribeView` 使用 `(principal, requestId)` 幂等键，重放不重复建订阅；
- 投影、日志、游标、订阅与去重台账全部在同一 SQLite 事务提交；
- `RebuildView` 在影子快照完整后才原子切换，并关闭该查询的旧订阅；
- 这些状态仅限视图派生，不改写任何权威业务域表。

该张力供 #74 契约核对，不静默把有状态动作当无副作用纯读。

## 公共类型复用与窄端口

- 公共类型：`ViewQuery`、`ViewRow`、`ViewPage`、`ViewSubscription`、
  `ViewBatch`、`ViewChanged` 及五个输入动作均直接使用
  `handoff::api::events`。`ViewPageResult`/`ChangeBatchResult` 只是在契约
  结果旁附带随批完整行。
- `ViewAccessPort`（权限端口，#70/#71 接线）：`grant` 在一切快照/外部读取
  前调用；撤权、过期（等于期限即失效）或范围不足返回 `denied` 且快照端口
  调用增量为 0；`row_permitted` 对无权限对象过滤，不泄露存在性或历史。
- `SnapshotReadPort`（窄只读快照端口）：`read_rows` 重读普通事件来源行，
  `read_link_pair` 按 `(taskId, targetKind, targetId)` 重读关联对，
  `read_projection` 为 `RebuildView` 提供完整快照。实现方由 #74 接到各
  权威域；模块只读，绝不跨库写其他域表，也不把事件载荷直接当业务事实。
- `IncomingEvent`/`RowFact`/`LinkFact`/`Reader` 等是内部基础设施与端口适配
  类型，不镜像或替代公共契约类型。

## 语义要点

- **四元组去重与冲突隔离**：去重键 `(archive, source, account, eventId)`；
  不可变内容同时包含归一化事件（载荷、来源时间戳等）与来源重读快照。同
  四元组同内容重放 `Replayed` 且不推进修订/日志；异内容隔离为
  `same-event-different-content`，同修订异内容隔离为
  `same-revision-different-content`，隔离条目按完整内容去重，不覆盖已接受
  投影。不同账户/来源/档案的同 eventId 各自独立。
- **乱序与单调**：旧修订（含删除后迟到记录）`Stale`，不覆盖较新状态也不
  复活已删除行；`summary_visible=false` 的私有字段更新不移动公开行、排序、
  时间或可见修订。缺失时间戳保留 `None`，不伪造当前时间或填 0 排序。
- **信封适配**：模块内 `envelope_mapping` 显式记录来源字段：`ViewChanged`
  身份为 `id`，chat/harness/project（三类）无时间戳，其余为
  `occurredAt`/`at`/`recordedAt`；未知事件、缺身份/修订或坏类型返回
  `unsupported`。可选 `set_local_archive` 提供单档案 `foreign-archive` 边界。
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
  与新订阅；授权隐藏对象不通过 remove/upsert 泄露存在性。
- **换代与断线**：`rotate_epoch("connection"|"service")` 递增代次，旧订阅
  `closed`、旧游标 `reset`、旧代事件 `IgnoredOldEpoch` 且不进入去重/投影；
  连接中断走 `pause_view`（读取 `paused`）与 `resume_view`，从最后已持久化
  游标恢复，重放已处理批次幂等。
- **重建**：`RebuildView` 递增查询代次 `query_epoch`，旧游标/旧订阅失效，
  其他查询不受影响；快照不可用或不完整时保留原可用投影、游标与订阅。

## 存储与接线（#74 核对）

`init(&Connection)` 幂等建 14 张 `events_*` 表：元数据、代次日志、查询绑定、
当前/可见投影、去重、隔离、事务、日志、游标、订阅、订阅进度、请求幂等与
批次缓存。全部复用 Core 的同一 SQLite 连接/文件，不开第二个数据库或连接，
不碰 `core/migrations/`。写入方法不嵌套事务；由档案唯一核心串行调用。
模块初始化 DDL 供 #74 在接入事务内核对调用。

## 运行测试

```sh
sh core/src/events/run_tests.sh
```

脚本备份 `core/src/lib.rs`（mktemp + trap 恢复，开头非干净则拒绝），临时追加
`pub mod events;` 后执行 `sh app/cargo.sh test --locked --offline -p records`，
结束时逐字节恢复并返回测试退出码；跑完 `git diff --exit-code core/src/lib.rs`
应为空。子目录 `.rs` 文件使用 `rustfmt --edition 2021` 格式化。

## 契约缺口与未测边界（给 #74）

- **today 时区换算**：`ViewQuery.day`/`zone` 已做公历日期与 IANA 形状校验；
  本地日初至次日日初的真实时区换算由 `SnapshotReadPort` 提供预计算的
  `RowFact.due_day`（不引入时区数据库依赖），#74 接线时需核对真实时区边界。
- **事件信封统一字段**：`ViewChanged.id` 与 `occurredAt`/`at`/`recordedAt`
  差异按 ADR 0009 eventEnvelope 偏差表在模块内显式适配；若 #63 后续统一
  字段，需同步修改 `envelope_mapping` 与测试。
- **F9 read/read 分类**：候选把有状态的订阅/取消/重建标为 read/read，
  需要的契约补充见上文；#74 应确认线上分类与请求幂等要求。
- **未测边界**：多进程并发、真实跨域数据库接线、真实时间时钟与时区库、
  跨事务背压、真实外部来源/UI；本模块测试使用合成端口与内存 SQLite。
