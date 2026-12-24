# core/src/delivery — 交付、证据与版本验收核心（P2-K · #72）

实现 `design/api/domains/delivery/contract.json` 的全部六个动作与七类对象，公共类型复用
`handoff::api::delivery`，错误复用 `handoff::api::ApiError` 与 18 个 canonical 码（#63
`errorMapping`）。设计语义以 `design/api/domains/delivery/README.md` 与
`design/api/domains/delivery/check.py` 为准；`tools/api-fixtures/events/`（#65）的判断点正反例作
为已审参照，本模块覆盖完整状态集合（含 `adopted` 与纠正链），不是其子集。

## 挂载与存储

- 存储全部在 `dapi_*` 表内，与 Core 共用同一 SQLite 连接；`DeliveryApi::init` 在单个事务内执行
  幂等 DDL（`CREATE TABLE IF NOT EXISTS`），供 #74 在既有连接上挂载时调用，不另开文件或连接，
  不触碰 `core/migrations/`。
- 模块是子目录自治的：根注册（`core/src/lib.rs`）留给 #74。本地测试用
  `sh core/src/delivery/run_tests.sh`，脚本临时挂载 `pub mod delivery;` 并在退出时逐字节恢复
  lib.rs。
- `DeliveryApi::new(owner_id)` 绑定本地本人身份；判断与纠正只接受 `Access.actor_id ==
  owner_id`，Director、模型、报告作者和 UI 不能代签。

## 三种 version 的区分（F12 / gaps: version-three-meanings）

| 字段 | 含义 | 产生与校验 |
| --- | --- | --- |
| `Delivery.version` | 整份交付清单的冻结版本 | 单产物取该产物版号；零/多产物取清单摘要 `m:<fnv64>`。登记后不可变，更正交付内容另建 Delivery（`supersedesId`），不原地覆盖 |
| `ArtifactVersion.version` | 单产物版号 | 受信收录；每个 `(artifactId, version)` 只对应一个不可变版本引用，同键异内容 `SourceConflict` |
| 判断点/证据/决定的 `version` | 被验收的目标版本 | 建点时按目标冻结；决定时要求等于目标现版（`Artifact.currentVersion`，无产物时等于 `Delivery.version`），不等于即 `Stale`，现版未知停止写入（`Clarify`） |

`Run.targetVersion`（E 域）不在本模块读取；三者只按所在类型区分，绝不互相套用。

## Evidence 与 Delivery 的关联路径（F11）

`Evidence` 对象没有也不私加 `deliveryId`。关联路径是：`LinkEvidence` 输入（deliveryId +
expectedRevision）→ 核心登记处 `dapi_evidence.delivery_id`（内部列，不出现在公共序列化里，有测
试断言）→ `EvidenceChanged.deliveryId` 事件 → `ReadDeliveries` 的 `DeliveryView.evidence` 视
图。证据必须同时绑定 `targetId / version / criterion / method / finding`；同版号不同目标、不同
标准或不同方法不能互相套用（`WrongEvidence` / `NoSupport`）。迟到的旧版证据只归档到匹配旧版
的交付记录，不推进现版判断点的修订，也不覆盖现有的人工决定。

## 判断点状态机（完整集合）

```
pending  --defer--> deferred --resume--> pending
pending  --return--> returned        deferred --return--> returned
pending  --adopt--> adopted          adopted  --accept--> accepted
pending  --accept--> accepted        adopted  --return--> returned
returned / accepted：终态，无普通决定动作，只能显式纠正
```

守卫（拒绝均零写入，整批回滚）：

- `accept`/`adopt` 需要匹配目标、版本、标准的可查依据；`accept` 另需正向（`pass`）依据。空依据或
  无正向依据 → `NoSupport`。
- 建点时按 `(targetId, criterion)` 从受信标准目录冻结验证方法（`register_criterion_method`，对
  应 check.py 报告的 `requiredMethod`）；`accept` 时依据方法不匹配 → `NoSupport`。本人试用不能
  满足要求自动测试的标准。
- 存在同目标同版同标准的相反（`fail`）依据时，`accept` 必须有非空理由说明取舍 →
  否则 `ExplainDisagreement`。
- `return` 必须有非空非纯空白理由；`resume` 理由必须为空。
- 终态拒绝新 requestId 的普通决定；同一 requestId 同负载重放幂等返回原结果，异负载
  `RequestConflict`。
- 纠正（`supersedesIds` 与点同序）：理由非空；引用必须是该点当前有效决定，且点处于
  adopted/returned/accepted → 否则 `CorrectionRequired`；只允许重判为 adopt/return/accept；重判
  必须改变结论或依据；已退回不能再次退回；历史链（`Decision.supersedesId`）保留可查。
- 依据纠正（`LinkEvidence.supersedesId` + 非空理由）只修正关联，被取代依据退出有效集，原链保
  留。
- 批量 `RecordDecision`：各数组等长配对、点不重复、整批一种标准；共享依据池按目标分配，孤立依
  据 `WrongEvidence`；任一行失败整批不落账。

## 错误映射（delivery 候选名 → canonical 码）

依据 #63 `contracts/src/api/mod.rs` 的 `errorMapping`；候选名只作映射来源，线上只出现
canonical 码。

| 候选名 | canonical 码 | 适用 |
| --- | --- | --- |
| `NoSupport` | `invalid` | 空依据、无正向依据、冻结方法不匹配 |
| `CorrectionRequired` | `invalid` | 纠正缺前件（同序引用、非空理由、当前有效决定） |
| `ExplainDisagreement` | `invalid` | 有相反依据而验收未说明取舍 |
| `Closed` | `invalid` | 终态普通决定、非法迁移、重复退回、已结项分组、无变化纠正 |
| `Unsupported` | `invalid` | 不可支持的存储状态 |
| `Clarify` | `target_mismatch` | 现版未知、版本不唯一、批内混合标准、跨组拆分 |
| `SourceConflict` | `target_mismatch` | 同键异内容（报告、产物版本、标准方法、来源断言矛盾） |
| `WrongEvidence` | `revision_mismatch` | 依据错版/异目标/异标准、孤立依据、被取代依据 |
| `Stale` | `revision_mismatch` | 目标现版已变、行内交付/目标/版本与点不符 |
| `RevisionConflict` | `revision_mismatch` | expectedRevision 与当前修订不一致 |
| `Unavailable` | `temporarily_unavailable` | 引用不存在的记录、来源缺失或撤回 |
| `Denied` | `not_permitted` | 非本人决定、缺读/写权限 |
| `Expired` | `authorization_expired` | 授权过期 |
| `Revoked` | `authorization_withdrawn` | 授权或来源撤回 |
| `RequestConflict` | `request_mismatch` | 同 requestId 异负载 |

注：#63 映射未列 `Closed`（README RegroupDecisionPoints 与 #65 模拟器使用），本模块按语义归入
`invalid`，留给 #74 汇总时核对。check.py 中 `Clarify` 还覆盖“return 空白理由 / resume 带理由”，
按 #65 已审模拟器（`record_decision:invalid`）归入 `invalid`。

## 权限与外部读取

`Access` 分离读、写、外部证据读取三种授权（`Live / Expired / Revoked`）。外部证据来源经窄端口
`EvidenceSource::verify` 读取，每次 `LinkEvidence` 至多一次调用；撤权或过期时调用计数为零并
直接拒绝。测试用 `MockSource` 模拟确认与矛盾两种结果。

## 事件与修订口径

`DeliveryChanged / EvidenceChanged` 取交付修订，`DecisionPointChanged / DecisionRecorded` 取判
断点修订；`DecisionRecorded.version` 是该点冻结目标版本，`DeliveryChanged.version` 是整份交付
版本。依据增减、来源失效、分组变化推进相关交付与判断点修订；决定本身只推进判断点修订（与 #65
`decision-guards.json` 终态一致）。事件同时落 `dapi_events` 供 J（#73）按 eventId 去重消费。

## 运行测试

```sh
sh core/src/delivery/run_tests.sh
```

脚本在 lib.rs 不干净时拒绝运行；结束后 `git diff --exit-code core/src/lib.rs` 必须为空。

## 已留给集成方（#74）与未测边界

- 根注册、协商接线、与 #66–#73 同库共存时的表名/事务协调：DDL 幂等可重复执行。
- 真实受信目录接入（E/H/F 的实际 ingest 调用方）与真实 `EvidenceSource` 实现。
- 分页游标只绑定位置（末项 id），“绑定相同筛选和快照”的筛选一致性校验未实现。
- 跨进程并发写只依赖 SQLite 单写事务，未做多进程压力复验；`includeHistory` 未分页。
