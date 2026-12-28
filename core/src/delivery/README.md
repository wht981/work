# core/src/delivery — 交付、证据与版本验收核心（P2-K · #72）

## 模块边界

- 稳定约束 本人决定须核对交付、判断点修订、目标现版和标准。旧版依据不能支持新版决定，任务集合不同不能复用依据，批内任一点被拒时整笔回滚。
- 当前实现 record_decision 先核对本人身份，事务内由 eligibility 检查交付和报告，support 从已登记的双方交付核实任务集合并分配依据。复验清单和项目读取共用这些检查。decision::apply 独占决定、点状态和事件的写入。
- 演化条件 改变跨交付复用规则前，先用同目标、同版、同标准而任务不相交的例子核对证据列表、决定与报告失效传播。保留项目方的任务完成判断和现有写入事务。
- 入口 `decision.rs#record_decision`
- 反例 `tests.rs#frozen_method_mismatch_is_no_support`

上述反例验证指定自动测试时，人工试用会被拒绝，补齐自动测试后可以验收。
[跨任务隔离探针](LOCALITY.md#跨任务隔离探针) 对照 #109 修复前后的同目标复用行为。
独立复验记录见 `100-102-evidence-owner`。

## 版本化复验与提醒 · #164

[复验清单](recheck.rs)在一个本地读事务内核对交付、判断点和候选依据。调用方从同一档案取最新的
`Delivery`、`DecisionPoint`，按点提供依据 ID、受信作者身份和有当前读权的候选复核人。
`DeliveryApi::review_checklist` 要求本人读权，复用证据还要求当前来源读权。清单不调用外部来源。
来源账户、报告文字和候选人姓名均不能证明独立审查已发生。宿主核实复核身份和原始结论后才能传入
`PeerReview`。该输入不得直接来自页面。缺项由 `gaps()` 返回，任务集合按 #109 取全量比较。

- 待复核的键绑定本人、交付、判断点及其修订、目标现版、标准、任务集合、依据集合、作者及复核人。
  交付修订用于识别旧窗口。重读后，同一交付另一目标单独补证据不会改变本点的键。
  旧键、自审或代签不能进入待本人判断列表。独立复核通过仍须本人显式决定。
- 若项目快照提供任务修订，必须覆盖完整集合。对照同目标、标准、作者和集合的上次复核键，
  只把修订变化的任务列入复验范围。缺少可对照快照或无法解释换版时复验全组。
  缩小复验范围不改变依据适用范围，仍须新版证据和独立复核。
- 已暂缓和已有效验收的点不再提醒。有效退回和独立复核要求修改时仅建议返工。
  [跟进模块](../coordination/domain/followup.rs)的 `CoordinationDomain::review_followups` 只读取
  这次清单，用状态和完整键合并重复提醒。由宿主按档案提供已看过的提醒键，过滤后待办仍保留。
  当前仅生成本地建议，不登记送达、不发通知、不启动执行，也不调用开发仓库的 relay。
- 项目在原事务内读取决定时重查现版、交付、报告和决定引用的依据。确认 D 为现版后，即使尚未登记
  替代交付，C 版验收也只留作历史。手工操作仍由原入口重新校验，清单不授予任务完成或交还权限。
- 即使目标版本和任务集合不变，来源交付被更正后，旧依据也不能再用于新决定。清单、决定写入和项目
  读取共用来源检查。曾引用该依据的决定仍可查询和重放，项目不再将它计为有效验收。
  重用更正交付的新依据时，仍须匹配完整任务集合。回归入口为 `same_version_source_replacement`。
- 暂停调用这两个只读入口即可关闭建议。无需迁移或回滚历史。公共接线由 #165 负责，
  项目就绪判断归 #162，跨模块组合验证归 #166。

```sh
sh app/cargo.sh test --locked --offline -p records --lib delivery::tests::recheck::
sh app/cargo.sh test --locked --offline -p records --lib coordination::domain::followup::tests::
```

[候选设计 #47](../../../design/api/domains/delivery/README.md) 定义六个动作与七类对象。
[正式类型](../../../contracts/src/api/delivery.rs) 来自 `handoff::api::delivery`，错误沿用
`handoff::api::ApiError` 和 #63 的 canonical 码。#65 的离线样例供对照。
证据关联从 `mod.rs#link_evidence` 进入，`binding.rs` 用同一个冻结点条件核实关联并推进修订。
`journal.rs` 统一管理五个写动作的请求重放与提交。模块职责和两次改错演练见 [LOCALITY.md](LOCALITY.md)。

## 挂载与存储

- #74 已在 `core/src/lib.rs` 注册本域，11 张 `dapi_*` 表位于 `core/migrations/004.sql`。
  `DeliveryApi::init` 在 Core 的现有连接上用一笔事务幂等初始化，不另开连接或数据库。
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
标准不能互相套用，验收时另按冻结方法校验（`WrongEvidence` / `NoSupport`）。迟到的旧版证据只归档到匹配旧版
的交付记录，不推进现版判断点的修订，也不覆盖现有的人工决定。

`LinkEvidence` 换新 requestId 重传同一不可变来源内容（同一交付、报告、目标、版本、标准、方法、
结论与 `supersedesId`）时返回已有依据，不新增行、不推进修订、不发事件、不再调用外部来源；若该内
容对应的旧依据已被纠正替代，则 `WrongEvidence` 且不恢复。同 requestId 异内容仍为
`RequestConflict`。`MarkReportUnavailable` 对已是目标状态的同值重标（新 requestId）幂等无操作，
不推进修订也不重发事件；`missing` 与 `withdrawn` 之间切换仍按状态变化处理并传播（README:81 两者
均为允许的不可见状态）。原始 requestId 同负载重放仍返回首次结果。

## 判断点状态机（完整集合）

```
pending  --defer--> deferred --resume--> pending
pending  --return--> returned        deferred --return--> returned
pending  --adopt--> adopted          adopted  --accept--> accepted
pending  --accept--> accepted        adopted  --return--> returned
returned / accepted：终态，无普通决定动作，只能显式纠正
```

守卫（拒绝均零写入，整批回滚）：

- `accept`/`adopt` 需要匹配目标、版本、标准和任务集合的可查依据；`accept` 另需正向（`pass`）依据。空依据或
  无正向依据 → `NoSupport`。
- 建点时按 `(targetId, criterion)` 从受信标准目录冻结验证方法（`register_criterion_method`，对
  应 check.py 报告的 `requiredMethod`）；`accept` 时依据集合中混入任何方法不等于冻结方法（或
  无正向方法）的依据 → `NoSupport`，整批零写入。本人试用不能满足要求自动测试的标准。
- 该判断点所属交付存在同目标同版同标准的相反（`fail`）依据时，`accept` 必须有非空理由说明取舍 →
  否则 `ExplainDisagreement`。
- `return` 必须有非空非纯空白理由；`resume` 理由必须为空。
- 终态拒绝新 requestId 的普通决定；同一 requestId 同负载重放幂等返回原结果，异负载
  `RequestConflict`。
- 已 `returned` 的点即便换新依据，普通 `return` 与纠正 `return` 都必须拒绝（README:66/83 “重
  复退回拒绝”“已退回不能再次退回”），状态/修订/历史零变化。
- 被替代交付（`supersedesId`）的全部判断点在读视图中 `superseded=true`、`allowed=[]`，已有决
  定与历史完整保留可读（README:70）。对旧交付点的新 requestId 普通决定与纠正一律 `Closed`
  （`invalid`），零写入；替代前已成功提交的同 requestId 同负载决定重放仍按去重返回原结果且不二
  次写。新交付自己新建的判断点不受影响，可正常验收。
- `RegroupDecisionPoints` 允许 `pending / deferred / adopted`（`adopted` 是待验收的未结项，见
  README:68，README:82 仅以“已结项”排除终态）；`returned / accepted` 返回 `Closed`。
- 纠正（`supersedesIds` 与点同序）：理由非空；引用必须是该点当前有效决定，且点处于
  adopted/returned/accepted → 否则 `CorrectionRequired`；只允许重判为 adopt/return/accept；重判
  必须改变结论或依据；已退回不能再次退回；历史链（`Decision.supersedesId`）保留可查。
- 依据纠正（`LinkEvidence.supersedesId` + 非空理由）只修正关联，被取代依据退出有效集，原链保
  留。
- 批量 `RecordDecision`：各数组等长配对、点不重复、整批一种标准；共享池中的每条依据至少要匹配一个点。
  按目标、版本、标准和完整任务集合分配。孤立依据返回 `WrongEvidence`，任一行失败整批不落账。
- #109 允许跨报告复用。两份登记交付的任务 ID 按集合比较，忽略顺序，两边都明确为空也相等。
  部分重叠、真包含、不相交、仅一边为空均不匹配。来源交付缺失、任务记录损坏或含空白 ID 时返回
  `temporarily_unavailable`。未提供依据的操作仍按原有资格与状态校验。

## 读取、分页游标与快照

- `after` 是自校验的不透明字符串（`dc1.<filterHash>.<snapshotHash>.<hex(lastId)>.<mac>`），仍
  符合 contract.json 的 `string?`。畸形、篡改或校验失败的游标返回 `invalid` 且不 panic、不返回
  数据。
- 游标绑定全部筛选参数与视图开关：`deliveryIds`（规范化排序去重）、`taskId`、`includeHistory`。
  翻页中途改任一条件 → `invalid`，零数据。
- 快照指纹覆盖本域可见状态（产物现版与修订、报告状态与修订、交付、判断点、决定、依据）。页间
  发生写入则旧游标失效并返回 `invalid`，按 README:78 “快照失效从头重取”；从头重读不漏不重。
- `includeHistory=true` 在每页展开该页各交付的全部历史决定（历史本身不单独分页）；其开关与游标
  绑定，中途切换被拒。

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
| `WrongEvidence` | `revision_mismatch` | 依据错版/异目标/异标准/异任务集合、孤立依据、被取代依据 |
| `Stale` | `revision_mismatch` | 目标现版已变、行内交付/目标/版本与点不符 |
| `RevisionConflict` | `revision_mismatch` | expectedRevision 与当前修订不一致 |
| `Unavailable` | `temporarily_unavailable` | 引用不存在的记录、来源缺失或撤回、任务归属无法核实 |
| `Denied` | `not_permitted` | 非本人决定、缺读/写权限 |
| `Expired` | `authorization_expired` | 授权过期 |
| `Revoked` | `authorization_withdrawn` | 授权或来源撤回 |
| `RequestConflict` | `request_mismatch` | 同 requestId 异负载 |

注：#63 映射未列 `Closed`（README RegroupDecisionPoints 与 #65 模拟器使用），本模块按语义归入
`invalid`。check.py 中 `Clarify` 还覆盖“return 空白理由 / resume 带理由”，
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
`dapi_events.kind` 保留事件类型名，`payload` 的 JSON 字段集合严格等于 contract.json 对应事件的字
段（camelCase），不再夹带 `kind` 或任何额外字段，可由 #73 直接按契约解码。

## 运行测试

在仓库根运行，当前脚本走正式注册的 records 测试，不改写 lib.rs。第一条只跑上面的反例，第二条覆盖 #109，第三条覆盖本域。

```sh
sh app/cargo.sh test --locked --offline -p records --lib delivery::tests::frozen_method_mismatch_is_no_support -- --exact
sh core/src/delivery/run_tests.sh --lib delivery::tests::scope::
sh core/src/delivery/run_tests.sh --lib delivery::
```

## 未测边界

- 真实受信目录接入（E/H/F 的实际 ingest 调用方）与真实 `EvidenceSource` 实现。
- 分页快照采用“页间有写入即失效、从头重读”的一致读策略（README:78），未实现跨页固定快照隔离；
  `includeHistory` 随交付页展开完整历史，不单独分页（开关已绑定游标）。
- 跨进程并发写只依赖 SQLite 单写事务，未做多进程压力复验。

## #74 集成后的读取与替代规则

- `DeliveryApi` 新增 `pub(crate)` 只读 helper（`evidence_delivery`/`evidence_points_for_criterion`/`evidence_decision_by_id`），接收当前 `&Connection`、只执行 `SELECT`、**不新开事务**，供 `project::DeliveryEvidencePort` 在 project 写事务内调用（避免 `read_deliveries` 的 `unchecked_transaction` 嵌套失败）。`check_acceptance` 核对未替代、`version`、`task_ids`、标准全覆盖与当前有效决定；`adopt`（`adopted` 仍开放）不算验收，`action='accept'` 且点状态为 `accepted` 才算 `accepted=true`。
- **被替代交付（`supersedesId` 指向它）上的写动作统一 fail-closed**：`RecordDecision`、`LinkEvidence`（新 `requestId`）和 `RegroupDecisionPoints` 一律按 `Closed` 拒绝并映射为线上 `invalid`、零写入、不制造第二结论；被替代前已提交的同 `requestId` 同内容重放因去重在状态检查之前，仍返回首次结果。`MarkReportUnavailable` 是报告来源级事实操作（`missing`/`withdrawn` 来源撤回真实发生时应记录，保留历史决定），允许 `missing ↔ withdrawn` 切换、同态重复为幂等无修订推进；它会推进仍引用该报告交付的修订并保留历史决定，被替代交付的历史决定不改写。
- `Closed` 统一归 `invalid`（已在 #63 映射外按上文错误映射归并，`events.paused` 与本域无关）。同内容新 `requestId` 的幂等判断包含 `supersedesId`；若内容曾是被纠正替代的旧依据，`LinkEvidence` 按 `CorrectionRequired`/`WrongEvidence` 拒绝（其中 `WrongEvidence` 代码函数映射 canonical `revision_mismatch`，`CorrectionRequired` 与 `Closed` 映射 `invalid`，`Clarify` 由代码函数 `clarify` 固定映射 canonical `target_mismatch`）。
- `PointView.superseded` 仍为本地视图字段（非公共 `DecisionPoint` 字段）；分页游标 `dc1...` 为 FNV 自校验非认证 MAC，页间本域写入会使游标失效需从头重读（限制不变）。
