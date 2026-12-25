# 公共 API v0.1

由 [Rust 契约](src/api/) 自动生成。修改源定义后运行 `node contracts/api.generate.cjs --write`。请勿手改本文件。

本命名空间与[桌面 IPC v1](API.md) 相互独立。客户端先发送 ApiHello 协商版本与能力：无共同版本或必需能力未知时拒绝，缺非读取类必需能力时只读降级，可选能力缺失只从授予集排除。只读降级（`read_only`）的 `granted` 只含 `read` 与 `external_read` 能力，写、批准、执行、披露动作无论 granted 列表内容一律拒绝。动作经目录校验后仍由核心按授权判定。错误统一为 ApiError：稳定 code、原因、适用范围和允许动作。可选字段（`Option<…>`）在线端可省略键，省略等价于显式 `null`；TypeScript 声明写作必填可空键以强制调用方作出选择，接收端两种形式等价。

## 错误码

| 代码 | 含义 | 允许动作 |
| --- | --- | --- |
| `sender` | 调用方身份或来源无法核实。 | 重读本地状态、修正来源后重试 |
| `invalid` | 报文结构、字段或类型不符合契约。 | 按描述符修正报文、重读本地状态 |
| `unsupported_version` | 没有共同支持的协议版本。 | 降级到共同版本、停止写入 |
| `capability_missing` | 必需能力未知或当前核心不提供。 | 只读降级、改选已支持的能力 |
| `read_only` | 协商结果为只读，写入与执行被禁止。 | 保留本地草稿、仅查询已登记事实 |
| `action_unknown` | 动作名不在本版本目录中。 | 核对协议版本、禁用相关入口 |
| `target_missing` | 缺少必需的目标引用。 | 先明确目标再提交、保留输入 |
| `target_mismatch` | 目标与预期不符或归属冲突。 | 重读当前目标、澄清后重选 |
| `not_permitted` | 当前授权不允许该动作。 | 申请授权、仅保留可核实读取 |
| `revision_mismatch` | 预期修订与当前修订不一致。 | 重读后基于新修订重试、保留本地输入 |
| `request_mismatch` | 同一请求标识提交了不同内容。 | 沿用原标识与原内容、换新标识另获批准 |
| `authorization_expired` | 许可或能力依据已过有效期。 | 重新核实并另获批准、不恢复旧批准 |
| `authorization_withdrawn` | 许可或来源已被撤回。 | 停止相关读写、仅保留可合法显示的事实 |
| `authorization_spent` | 单次许可已被原尝试核销。 | 新批准另建尝试、查原尝试 |
| `write_lock_held` | 目标线程写权被占用。 | 等待或另选目标、不重发 |
| `session_unavailable` | 原生上下文不可接续或归属待核实。 | 重查归属、另选新开或显式交接 |
| `outcome_uncertain` | 结果未知，不能推断成功或失败。 | 在有效读取条件下核对原尝试、禁止自动重发 |
| `temporarily_unavailable` | 依赖当前不可核实。 | 稍后重读、保留现场 |

## 能力注册表

| 能力 | 权限 | 含义 |
| --- | --- | --- |
| `chat.read` | `read` | 读取本地已登记事实，无外部副作用。 |
| `chat.write` | `write` | 写入本地事实，本身不产生外部副作用。 |
| `coordination.read` | `read` | 读取本地已登记事实，无外部副作用。 |
| `coordination.write` | `write` | 写入本地事实，本身不产生外部副作用。 |
| `delivery.read` | `read` | 读取本地已登记事实，无外部副作用。 |
| `delivery.write` | `write` | 写入本地事实，本身不产生外部副作用。 |
| `events.read` | `read` | 读取本地已登记事实，无外部副作用。 |
| `execution.approve` | `approve` | 对许可请求和原生审批作决定。 |
| `execution.disclose` | `disclose` | 按批准范围对外披露指定内容。 |
| `execution.execute` | `execute` | 派发有外部效果的动作，每次单独核销许可。 |
| `execution.external_read` | `external_read` | 对外只读核实，限已证明无执行副作用的路径。 |
| `execution.read` | `read` | 读取本地已登记事实，无外部副作用。 |
| `execution.write` | `write` | 写入本地事实，本身不产生外部副作用。 |
| `files.disclose` | `disclose` | 按批准范围对外披露指定内容。 |
| `files.execute` | `execute` | 派发有外部效果的动作，每次单独核销许可。 |
| `files.external_read` | `external_read` | 对外只读核实，限已证明无执行副作用的路径。 |
| `files.read` | `read` | 读取本地已登记事实，无外部副作用。 |
| `files.write` | `write` | 写入本地事实，本身不产生外部副作用。 |
| `harness.external_read` | `external_read` | 对外只读核实，限已证明无执行副作用的路径。 |
| `harness.read` | `read` | 读取本地已登记事实，无外部副作用。 |
| `project.read` | `read` | 读取本地已登记事实，无外部副作用。 |
| `project.write` | `write` | 写入本地事实，本身不产生外部副作用。 |

## 错误映射

canonical 蛇形码是唯一线上错误码；core Outcome 名只作内部判定，永不作为 IPC 错误码；v1 字符串在 v1 线原样保留；候选域名仅登记映射来源。 rows 与 nonErrorCandidates 穷尽覆盖以下来源点名的候选错误与结果类别：chat README 写权一节与场景表；coordination README 去重段；project README 提示类别表全表 14 名；files README 动作表与并发恢复段；delivery README RegisterDelivery/RecordDecision/重验段；events README 游标段；harness README 动作、结果和错误表与同号异参段全表 11 名；execution 与 harness 演练脚本的 spent/busy/stale。不在覆盖范围：对象 states 取值（如 Report 的 available/missing/withdrawn、Source 的 available/unavailable/revoked、Session 的归属状态）由各对象 states 文档承载；chat 的 not-sent 是内部结果 NotSent（见 resultOnlyOutcomes）；模拟器 rehearsal/check 脚本其余返回值（saved、created、existing、waiting、preview、relocate、restore、report-only 等）是业务结果词汇，由 #64/#65 模拟器定稿时对照本表映射。

core 内部判定名（Denied、Conflict、Revoked、Expired、Stale、Busy、NotSent、Unknown、Accepted）只作内部判定；其中 NotSent、Accepted 是结果类别，永不映射为错误码。v1 线保留桌面专属错误 `hide`，不进入公共错误模型。

| 代码 | v1 线字符串 | 内部判定 | 候选名（域.名 = 含义） | 说明 |
| --- | --- | --- | --- | --- |
| `sender` | 无 | 无 | 无 | 无 v1 或候选对应。 |
| `invalid` | `conflict or invalid change` | 无 | chat.invalid = 冻结输入校验失败；delivery.CorrectionRequired = 纠正缺前件；delivery.NoSupport = 决定无支持依据；delivery.ExplainDisagreement = 分歧未说明；delivery.Unsupported = 不支持的状态，整批不落账；events.invalid = 非法查询条件拒绝；project.invalid = 参数或前置非法；project.cycle = 前置成环，需修正参数 | v1 串含空格且合并冲突与非法两种情形，v1 线原样保留；v0.1 拆分为 invalid 与 request_mismatch、revision_mismatch。delivery 用 PascalCase 候选名，仅作映射来源，线上不出现。 |
| `unsupported_version` | 无 | 无 | events.unsupported = 视图同步中未知版本、必要字段缺失或无法辨认操作，停止增量 | 协商阶段拒绝先于目录校验；events 的 unsupported 是同步过程中的同类拒绝。 |
| `capability_missing` | 无 | 无 | project.unsupported = 缺能力、旧清单、陌生状态或不可解释标记，只读降级并保留未知；harness.unsupported = 预览方式不支持或无法证明读取无副作用 | 必需能力未知或缺失时拒绝或只读降级；project 与 harness 的 unsupported 同为缺能力/不支持方式的只读降级提示。 |
| `read_only` | 无 | 无 | 无 | 协商 verdict 为 read_only 后一切写入与执行。 |
| `action_unknown` | 无 | 无 | 无 | 动作名不在目录。 |
| `target_missing` | 无 | 无 | 无 | 缺必需目标引用。 |
| `target_mismatch` | 无 | 无 | delivery.SourceConflict = 同键异内容隔离，不覆盖、不猜最新；delivery.Clarify = 版本不唯一或来源含糊，需澄清；coordination.clarify = 引用缺失或歧义需澄清；files.clarify = 位置候选需选择；files.range = 选定范围失效需重选；project.ambiguous = 目标歧义需明确；harness.ambiguous = 目标歧义，留在原处消歧；harness.scope_changed = 选择后范围已变，重读或重定位 | delivery 的澄清类候选归入本码并在 allowed 中给出澄清动作，属显式兼容映射，源域未改。 |
| `not_permitted` | 无 | Denied | coordination.denied = 无权或不可见统一拒绝；files.denied = 越界访问；events.denied = 权限过期或越权；project.denied = 无权与目标不存在不提供可区分细节；chat.denied = 无权不启动；harness.denied = 越权或读权不足；harness.hidden = 未获读权时不揭示对象是否存在 | 无 |
| `revision_mismatch` | `stale selection` | Stale | project.conflict = 旧修订，即使同值；chat.stale = expectedRevision 与当前状态不符；coordination.stale = 旧窗口；delivery.RevisionConflict = 旧点修订；delivery.Stale = 旧版本；delivery.WrongEvidence = 依据错版；files.stale = 版本漂移；execution.stale = 预期修订过期（演练脚本）；harness.stale = 预览依据或目录缓存过期，重读或重定位 | project 的 conflict 与 chat、coordination 的 stale 同指旧修订；与 request_mismatch 行合看可见两组候选语义互换，映射以含义为准，不按名字合并。 |
| `request_mismatch` | 无 | Conflict | project.reused = 同号换内容；chat.conflict = 同号变参；coordination.conflict = 同号换参；files.conflict = 同号换输入；events.conflict = 同号异参；harness.conflict = 同号异参 | project 的 reused 与 chat、coordination 的 conflict 同指同号换参，与 revision_mismatch 行语义互换。 |
| `authorization_expired` | 无 | Expired | coordination.expired = 许可失效；project.expired = 许可过期；harness.expired = 能力或读权过期 | 无 |
| `authorization_withdrawn` | 无 | Revoked | files.revoked = 来源已撤回；project.revoked = 授权或来源撤回 | 无 |
| `authorization_spent` | 无 | 无 | execution.spent = 单次许可已被原尝试核销（rehearsal.py:86，test_execution.py:89 断言）；harness.spent = 单次许可已被原尝试核销（rehearsal.py:176，test_harness.py:204 断言） | spent 在 execution 与 harness 的已评审演练脚本中同指许可已耗，语义与作者代码核实一致。 |
| `write_lock_held` | `locked` | Busy | coordination.busy = 资源占用；files.busy = 范围重叠或无法排除占用；execution.busy = 写权占用（演练脚本）；harness.busy = 写权占用（演练脚本） | 无 |
| `session_unavailable` | 无 | 无 | harness.unavailable = 保留归属，当前不可接续；harness.conflict = 归属证据冲突，隔离待核实；harness.owner_conflict = Session 归属冲突，重查归属或另选方式 | 无 |
| `outcome_uncertain` | 无 | Unknown | chat.unknown = 可能已发，结果未知；coordination.unknown = 传输中断结果未知；files.unknown = 证据不足按未知；project.interrupted = 提交中断，先查原结果；project.unknown = 提交结果未知 | 结果未知禁止自动重发，只允许在有效读取条件下核对原尝试。 |
| `temporarily_unavailable` | `unavailable` | 无 | chat.unavailable = 持久化失败；files.unavailable = 来源暂时无法核实；project.unavailable = 来源暂时无法核实；delivery.Unavailable = 来源不可用；harness.offline = 环境离线，旧缓存只可标时间查看 | unavailable 在 chat 指写入持久化失败、在 files/project 指来源状态，两义保留在候选层；线上按场景选择本码或 session_unavailable。 |

下列候选名是游标/订阅生命周期或等待类提示，不是错误码：

| 候选 | 类别 | 含义 |
| --- | --- | --- |
| `events.reset` | `lifecycle` | 游标过期、快照丢失或无法证明连续，触发重建，不是错误 |
| `events.closed` | `lifecycle` | 订阅终态，旧句柄不能重开 |
| `events.paused` | `lifecycle` | 连接中断暂停，重连后从最后游标补读，不是错误 |
| `project.basis` | `waiting` | 依据缺口，展示可见缺口，不派工 |
| `project.paused` | `waiting` | 暂停，等待条件满足 |
| `project.blocked` | `waiting` | 等待条件，不替人判断 |
| `chat.blocked` | `waiting` | 前置未获准，未启动 |
| `harness.incomplete` | `partial` | 目录页不完整，返回缺页原因，补页另验 |

## 事件信封

公共事件以事件标识去重、以修订和时间戳排序；缺时间戳的事件按修订排序，消费方不得编造时间。 规范身份字段 `eventId`，时间戳字段 `occurredAt`。下列偏差均为适配未决：镜像保留设计稿字段名，不改设计稿。

| 域 | 事件 | 偏差 | 状态 |
| --- | --- | --- | --- |
| `events` | `ViewChanged` | 身份字段为 id 而非 eventId，与其余七域不一致 | 适配未决：镜像保留设计稿字段，不改 design |
| `chat` | `ChatChanged`、`MessageSaved`、`CheckpointSaved` | 无时间戳字段 | 适配未决：按 revision 排序，不得编造时间 |
| `harness` | `HarnessCapabilitiesChanged`、`SessionBound`、`SessionAvailabilityChanged` | 无时间戳字段 | 适配未决：按 revision 排序，不得编造时间 |
| `project` | `GoalCreated`、`ProjectChanged`、`TaskChanged` | 无时间戳字段 | 适配未决：按 revision 排序，不得编造时间 |
| `coordination` | `ParticipantChanged`、`DirectorChanged`、`CoordinationChanged`、`InvitationChanged` | 时间戳字段为 at | 适配未决：语义等同 occurredAt，序列化沿用源字段名 |
| `files` | `SourceChanged`、`MaterialVersionObserved`、`ReferenceChanged`、`LocationChanged`、`GitObserved` | 时间戳字段为 at | 适配未决：语义等同 occurredAt，序列化沿用源字段名 |
| `project` | `TaskLinkChanged` | 时间戳字段为 at | 适配未决：语义等同 occurredAt，序列化沿用源字段名 |
| `delivery` | `DeliveryChanged`、`EvidenceChanged`、`DecisionPointChanged`、`DecisionRecorded` | 时间戳字段为 recordedAt | 适配未决：语义等同 occurredAt，序列化沿用源字段名 |

## 契约缺口

| 标识 | 主题 | 详情 | 状态 |
| --- | --- | --- | --- |
| `files-request-id` | files 只读核对缺登记标识 | InspectLocation、ReadMaterial、InspectGit 是 external_read 却无 requestId，与核对操作先登记去重标识的规则有张力；未改 files/contract.json。 | `open` |
| `harness-cutoff-revision` | Session 分叉缺截止修订 | 分叉只保留成对的 sourceSessionId、cutoffId，缺 cutoffRevision，重放与核对精度受限。 | `open` |
| `readme-only-enums` | 枚举值只存在于 README | delivery Decision.action（采纳/退回/验收）、execution DecideExecutionGrant.decision（允许/拒绝）、execution Receipt.kind（未发证明/受理/进展/成功/失败/中断）在 contract.json 中是自由 string；v0.1 保持 string 并在此固化候选闭合集，来源缺口待设计稿补齐。 | `open` |
| `events-read-mutates` | read/read 动作改变视图状态 | events 域 SubscribeView、CancelView、RebuildView 分类为 read/read 却创建、取消或重建视图；分类含义是不写业务事实、无外部副作用，状态变化限于视图派生。 | `documented` |
| `cross-domain-name-collisions` | phase/state/active 跨域撞名 | phase 在 project 与 events 含义不同，state/active 在 chat、project、files 各自封闭；v0.1 按域命名空间保留源名，不跨域合并。 | `documented` |
| `version-three-meanings` | version 三义 | Delivery.version 是交付版本、ArtifactVersion.version 是产物版本、Run.targetVersion 是动作目标版本；v0.1 沿用源字段名，由所在类型区分语义。 | `documented` |
| `not-sent-spelling` | not_sent 拼写归一 | 候选源同时出现 not_sent 与 not-sent 两种写法；v0.1 线上统一蛇形 not_sent，适配层负责归一。 | `documented` |

## 域 chat

### 对象

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `Chat` | `cutoffMessageId: Option<String>`、`cutoffRevision: Option<i64>`、`id: String`、`locationId: Option<String>`、`revision: i64`、`sourceChatId: Option<String>`、`state: String`、`targetId: Option<String>`、`targetRevision: i64`、`title: String`、`updatedAt: String` | 对话有稳定身份和修订。归档只改变可见列表，分叉记录来源与截止点。 状态：`active` 正常；`archived` 已归档。 |
| `ChatTarget` | `botConfigVersion: Option<i64>`、`botId: Option<String>`、`chatId: String`、`id: String`、`locationId: Option<String>`、`optionsId: Option<String>`、`routeId: String` | 下一条的目标：路由、可选选项、指定 Bot 及配置版本、默认工作位置。 |
| `Checkpoint` | `anchor: i64`、`chatId: String`、`draftId: String`、`draftRevision: i64`、`focus: i64`、`focusArea: String`、`id: String`、`materialId: Option<String>`、`materialVersionId: Option<String>`、`positionId: Option<String>`、`savedAt: String`、`scrollTop: f64` | 可保存的目标引用、材料版本、位置及草稿修订。换版后需重新定位。 |
| `Draft` | `chatId: String`、`id: String`、`referenceIds: Vec<String>`、`revision: i64`、`text: String` | 未提交草稿，修订用于防止旧窗口覆盖新稿。 |
| `Message` | `authorId: Option<String>`、`chatId: String`、`createdAt: String`、`id: String`、`referenceIds: Vec<String>`、`revision: i64`、`routeId: Option<String>`、`sequence: i64`、`source: String`、`sourceRef: Option<String>`、`sourceRunId: Option<String>`、`targetId: Option<String>`、`text: Option<String>` | 一条消息有一个原始归属、顺序和来源。已发消息保留当时路由，可关联零到多次运行。 |
### 事件

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `ChatChanged` | `change: String`、`chatId: String`、`eventId: String`、`revision: i64` | 对话记录按修订变化。 |
| `CheckpointSaved` | `chatId: String`、`checkpointId: String`、`draftId: String`、`draftRevision: i64`、`eventId: String` | 接续点已保存。 |
| `MessageSaved` | `chatId: String`、`eventId: String`、`messageId: String`、`revision: i64` | 消息已保存。 |
### 动作

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `ChangeChat` | `change: String`、`chatId: String`、`expectedRevision: i64`、`impactId: Option<String>`、`requestId: String` | 归档、恢复或删除对话，按预期修订校验。 效果 `write`，权限 `write`。 |
| `CorrectMessageTarget` | `chatId: String`、`expectedRevision: i64`、`messageId: String`、`requestId: String`、`targetId: String` | 纠正消息关联的目标，只新增修订，不改旧消息。 效果 `write`，权限 `write`。 |
| `CreateChat` | `cutoffMessageId: Option<String>`、`cutoffRevision: Option<i64>`、`expectedRevision: Option<i64>`、`referenceIds: Vec<String>`、`requestId: String`、`sourceChatId: Option<String>`、`title: String` | 创建或分叉对话，写入原话不触发模型。 效果 `write`，权限 `write`。 |
| `ReadChat` | `botConfigVersion: Option<i64>`、`botId: Option<String>`、`chatId: Option<String>`、`checkpointId: Option<String>`、`cursorId: Option<String>`、`limit: Option<i64>`、`locationId: Option<String>`、`messageId: Option<String>`、`optionsId: Option<String>`、`routeId: Option<String>`、`view: String` | 列对话、分页读消息、查关联运行、历史路由与接续点。零外部查询。 效果 `read`，权限 `read`。 |
| `RelocateCheckpoint` | `chatId: String`、`checkpointId: String`、`expectedRevision: i64`、`materialId: String`、`materialVersionId: String`、`positionId: String`、`requestId: String` | 材料换版后确认重新定位。 效果 `write`，权限 `write`。 |
| `SaveCheckpoint` | `anchor: i64`、`chatId: String`、`draftId: String`、`expectedRevision: i64`、`focus: i64`、`focusArea: String`、`materialId: Option<String>`、`materialVersionId: Option<String>`、`positionId: Option<String>`、`referenceIds: Vec<String>`、`requestId: String`、`scrollTop: f64`、`text: String` | 保存草稿与位置为接续点。 效果 `write`，权限 `write`。 |
| `SaveMessage` | `chatId: String`、`draftRevision: Option<i64>`、`expectedRevision: i64`、`referenceIds: Vec<String>`、`requestId: String`、`targetId: Option<String>`、`text: String` | 保存原话和目标选择，冻结正文修订与引用。 效果 `write`，权限 `write`。 |
| `SelectChatTarget` | `chatId: String`、`expectedRevision: i64`、`locationId: Option<String>`、`requestId: String`、`targetId: Option<String>` | 确认下一条的目标。仅选择不创建、恢复或中断线程。 效果 `write`，权限 `write`。 |

## 域 coordination

### 对象

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `Bot` | `configVersion: i64`、`id: String`、`name: String`、`ownerId: String`、`revision: i64`、`state: String` | 有长期身份的智能体。换模型保留原身份，停用阻止新派发。 状态：`deleted` 仅保留允许的历史出处；`disabled` 禁止新派发与自动触发；`enabled` 可按权限选择。 |
| `BotConfig` | `botId: String`、`duty: String`、`harnessId: Option<String>`、`modelRef: Option<String>`、`skillRefs: Vec<String>`、`tools: Vec<String>`、`version: i64` | 可修订的职责说明、技能、工具需求与默认环境。配置本身不授予工具权限。 |
| `BotMemory` | `botId: String`、`contentRef: Option<String>`、`expiresAt: String`、`id: String`、`revision: i64`、`scopeRef: String`、`sourceRef: String` | 按来源、可见范围、修订和保留规则读写的记忆，可纠正或删除。 |
| `CoordinationProposal` | `asOf: String`、`botId: Option<String>`、`chatId: Option<String>`、`configVersion: Option<i64>`、`directorRevision: Option<i64>`、`evidenceRefs: Vec<String>`、`expiresAt: String`、`id: String`、`impact: String`、`originKind: String`、`originRef: String`、`reason: String`、`revision: i64`、`scopeRef: String`、`state: String`、`stepIds: Vec<String>`、`taskId: Option<String>`、`uncertainty: Option<String>`、`userId: String` | 跨环境分工建议。建议不派发，确认后由对应模块逐步核权。 状态：`open` 可阅读或澄清；`selected` 已选方案，仍需逐步核权；`stale` 需重新预览；`withdrawn` 不再提出新步骤。 |
| `CoordinationStep` | `after: Vec<String>`、`expiresAt: String`、`id: String`、`inputRefs: Vec<String>`、`limitRef: String`、`proposalId: String`、`purpose: String`、`returnScopeRef: String`、`targetRef: String` | 分工中的一步：目标、输入、次序与交还范围，各自有期限。 |
| `Director` | `botId: Option<String>`、`expiresAt: Option<String>`、`revision: i64`、`scopeRef: String`、`userId: String` | 协调角色，一次指定关联一个服务对象、一个 Bot 和协调范围。换任不移交旧许可。 |
| `DirectorInvitation` | `muted: bool`、`notBefore: String`、`proposalId: String`、`revision: i64`、`userId: String` | 提醒约定。隐藏提示只改变邀请时机。 |
| `Participation` | `containerId: String`、`containerKind: String`、`present: bool`、`revision: i64`、`subjectId: String`、`subjectKind: String` | 参与者与容器的成员关系。参与不继承任务责任和全部历史的访问权。 |
| `Team` | `id: String`、`name: String`、`ownerId: String`、`revision: i64` | 团队。团队成员、项目参与和执行账户分别核实。 |
| `User` | `id: String`、`name: String`、`revision: i64` | 人。名称只用于展示，身份稳定。 |
### 事件

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `CoordinationChanged` | `at: String`、`eventId: String`、`proposalId: String`、`revision: i64`、`state: String` | 分工建议状态变化。 |
| `DirectorChanged` | `at: String`、`eventId: String`、`revision: i64`、`scopeRef: String`、`userId: String` | 协调角色变化。 |
| `InvitationChanged` | `at: String`、`eventId: String`、`proposalId: String`、`revision: i64`、`userId: String` | 提醒约定变化。 |
| `ParticipantChanged` | `at: String`、`eventId: String`、`kind: String`、`revision: i64`、`targetRef: String` | 参与者或成员关系变化。 |
### 动作

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `ChangeBotMemory` | `botId: String`、`draftRef: Option<String>`、`expectedRevision: i64`、`memoryId: Option<String>`、`operation: String`、`requestId: String` | 保存、纠正或删除指定记忆。 效果 `write`，权限 `write`。 |
| `ChangeBotState` | `botId: String`、`expectedRevision: i64`、`impactRef: Option<String>`、`requestId: String`、`state: String` | 停用、重新启用或删除 Bot。停用不重派任务。 效果 `write`，权限 `write`。 |
| `ProposeCoordination` | `draftRef: String`、`expectedRevision: i64`、`requestId: String`、`supersedesId: Option<String>` | 提出跨环境分工与依赖建议。 效果 `write`，权限 `write`。 |
| `ReadCoordination` | `pageRef: Option<String>`、`scopeRef: String`、`targetRef: Option<String>`、`view: String` | 查身份、角色、团队成员、配置历史、建议与提醒约定。 效果 `read`，权限 `read`。 |
| `SaveBot` | `botId: Option<String>`、`configRef: String`、`expectedRevision: i64`、`name: String`、`requestId: String` | 创建 Bot 或修订配置。同名、同模型或同技能不合并身份。 效果 `write`，权限 `write`。 |
| `SaveTeam` | `expectedRevision: i64`、`name: String`、`requestId: String`、`teamId: Option<String>` | 创建或改名团队。 效果 `write`，权限 `write`。 |
| `SelectCoordination` | `choice: String`、`expectedRevision: i64`、`proposalId: String`、`requestId: String` | 选择或退回建议，转交动作仍走相应模块。 效果 `write`，权限 `write`。 |
| `SetDirector` | `botId: Option<String>`、`expectedRevision: i64`、`expiresAt: Option<String>`、`requestId: String`、`scopeRef: String`、`userId: String` | 指定、更换或解除协调角色。 效果 `write`，权限 `write`。 |
| `SetInvitation` | `expectedRevision: i64`、`muted: bool`、`notBefore: String`、`proposalId: String`、`requestId: String` | 调整邀请时机。 效果 `write`，权限 `write`。 |
| `SetParticipation` | `containerId: String`、`containerKind: String`、`containerRevision: i64`、`expectedRevision: i64`、`present: bool`、`requestId: String`、`subjectId: String`、`subjectKind: String` | 维护参与关系。 效果 `write`，权限 `write`。 |

## 域 delivery

### 对象

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `Artifact` | `currentVersion: Option<String>`、`id: String`、`revision: i64` | 产物可有多个版本。 |
| `ArtifactVersion` | `artifactId: String`、`id: String`、`materialId: Option<String>`、`materialVersionId: Option<String>`、`version: String` | 产物版本，可引用材料版本作为内容来源。 |
| `Decision` | `action: String`、`actorId: String`、`criterion: String`、`deliveryId: String`、`evidenceIds: Vec<String>`、`id: String`、`pointId: String`、`reason: String`、`recordedAt: String`、`revision: i64`、`supersedesId: Option<String>`、`targetId: String`、`version: String` | 决定绑定判断人、适用对象与版本、标准、依据和修订。退回不派工，验收不授权发布。 |
| `DecisionPoint` | `criterion: String`、`decisionId: Option<String>`、`deliveryId: String`、`groupId: String`、`id: String`、`revision: i64`、`state: String`、`targetId: String`、`version: String` | 一项待决定事项可以涉及多份交付。 状态：`accepted` 本人已按该版本和标准验收；`adopted` 已采纳建议，未验收；`deferred` 保留问题，暂停邀请；`pending` 等待本人判断；`returned` 已记录本地退回意见。 |
| `Delivery` | `artifactVersionIds: Vec<String>`、`criteria: String`、`id: String`、`receiptId: Option<String>`、`recipientId: String`、`recordedAt: String`、`reportIds: Vec<String>`、`revision: i64`、`runId: Option<String>`、`supersedesId: Option<String>`、`taskIds: Vec<String>`、`version: String` | 把特定版本、报告、交还条件和出处交给接收方。旧版本证据不能证明当前版本。 |
| `Evidence` | `criterion: String`、`finding: String`、`id: String`、`method: String`、`reportId: String`、`revision: i64`、`supersedesId: Option<String>`、`targetId: String`、`version: String` | 依据记录哪条来源记录支持哪个对象、版本和判断。 |
| `Report` | `accountId: String`、`eventId: String`、`externalId: String`、`id: String`、`observedAt: String`、`recordedAt: String`、`revision: i64`、`sourceId: String`、`state: String`、`textRef: Option<String>` | 外部报告按来源、账户、外部对象和事件身份辨认，无需本地尝试。 状态：`available` 可按权限查阅；`missing` 来源缺失；`withdrawn` 来源已撤回。 |
### 事件

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `DecisionPointChanged` | `deliveryId: String`、`eventId: String`、`pointId: String`、`recordedAt: String`、`revision: i64` | 待决定事项状态变化。 |
| `DecisionRecorded` | `decisionId: String`、`deliveryId: String`、`eventId: String`、`pointId: String`、`recordedAt: String`、`revision: i64`、`version: String` | 决定已记录。 |
| `DeliveryChanged` | `deliveryId: String`、`eventId: String`、`recordedAt: String`、`revision: i64`、`version: String` | 交付记录按修订变化。 |
| `EvidenceChanged` | `deliveryId: String`、`eventId: String`、`evidenceId: Option<String>`、`recordedAt: String`、`reportId: String`、`revision: i64` | 依据关联变化。 |
### 动作

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `LinkEvidence` | `criterion: String`、`deliveryId: String`、`expectedRevision: i64`、`finding: String`、`method: String`、`reason: Option<String>`、`reportId: String`、`requestId: String`、`supersedesId: Option<String>`、`targetId: String`、`version: String` | 关联或纠正依据，纠正保留历史。 效果 `write`，权限 `write`。 |
| `MarkReportUnavailable` | `expectedRevision: i64`、`reportId: String`、`requestId: String`、`state: String` | 标明报告来源缺失或已撤回。 效果 `write`，权限 `write`。 |
| `ReadDeliveries` | `after: Option<String>`、`deliveryIds: Option<Vec<String>>`、`includeHistory: bool`、`limit: i64`、`taskId: Option<String>` | 列交付、查版本差异、比较分歧。 效果 `read`，权限 `read`。 |
| `RecordDecision` | `action: String`、`criterion: String`、`deliveryIds: Vec<String>`、`evidenceIds: Vec<String>`、`expectedRevisions: Vec<i64>`、`pointIds: Vec<String>`、`reason: String`、`requestId: String`、`supersedesIds: Option<Vec<String>>`、`targetIds: Vec<String>`、`versions: Vec<String>` | 采纳、退回、暂缓、恢复或纠正决定。跨对象应用逐个核实版本和范围。 效果 `write`，权限 `write`。 |
| `RegisterDelivery` | `artifactVersionIds: Vec<String>`、`criteria: String`、`expectedRevision: Option<i64>`、`recipientId: String`、`reportIds: Vec<String>`、`requestId: String`、`supersedesId: Option<String>`、`taskIds: Vec<String>` | 登记手选交付，不要求本地运行。 效果 `write`，权限 `write`。 |
| `RegroupDecisionPoints` | `expectedRevisions: Vec<i64>`、`operation: String`、`pointIds: Vec<String>`、`requestId: String` | 拆分或合并待判断范围。 效果 `write`，权限 `write`。 |

## 域 events

### 对象

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `Cursor` | `expiresAt: String`、`id: String`、`kind: String` | 分页或变更游标，失效后重取快照。 |
| `ViewBatch` | `asOf: String`、`changeIds: Vec<String>`、`fromCursorId: String`、`more: bool`、`nextCursorId: String`、`subscriptionId: String` | 一批变更事件引用，断线按游标补读。 |
| `ViewPage` | `asOf: String`、`changeCursorId: Option<String>`、`pageCursorId: Option<String>`、`queryId: String`、`rowIds: Vec<String>` | 一页视图结果与后续游标。 |
| `ViewQuery` | `anchorId: String`、`day: Option<String>`、`entry: String`、`id: String`、`limit: i64`、`mode: String`、`scopeId: String`、`term: Option<String>`、`zone: Option<String>` | 跨域视图的查询定义。 |
| `ViewRow` | `allowed: Vec<String>`、`gaps: Vec<String>`、`id: String`、`provenance: Vec<String>`、`revision: i64`、`sourceId: String`、`sourceKind: String`、`sourceRevision: i64`、`summary: String`、`updatedAt: String`、`version: Option<String>` | 视图行：来源、修订、摘要、出处、缺口和允许动作。按调用者权限裁剪。 |
| `ViewSubscription` | `expiresAt: String`、`id: String`、`queryId: String`、`state: String` | 有范围的变更订阅，不启动外部轮询。 状态：`closed` 停止传递，旧订阅不可恢复；`live` 允许接收当前范围的变化；`paused` 传递中断，等候补读。 |
### 事件

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `ViewChanged` | `id: String`、`op: String`、`revision: i64`、`rowId: String`、`sourceId: String`、`sourceKind: String`、`sourceRevision: i64`、`valueId: Option<String>` | 哪个可见对象的哪次修订发生变化。 |
### 动作

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `CancelView` | `subscriptionId: String` | 取消订阅。 效果 `read`，权限 `read`。 |
| `QueryView` | `pageCursorId: Option<String>`、`queryId: String` | 按确定顺序分页读取视图。 效果 `read`，权限 `read`。 |
| `ReadViewChanges` | `changeCursorId: String`、`subscriptionId: String` | 按游标补读变化。游标失效重取快照。 效果 `read`，权限 `read`。 |
| `RebuildView` | `queryId: String` | 请求重建视图。视图可重建，不能改写源记录。 效果 `read`，权限 `read`。 |
| `SubscribeView` | `changeCursorId: String`、`queryId: String`、`requestId: String` | 建立有范围的变更订阅。 效果 `read`，权限 `read`。 |

## 域 execution

### 对象

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `ExecutionGrant` | `authorityId: String`、`expiresAt: String`、`id: String`、`permission: String`、`revision: i64`、`revoked: bool`、`scopeId: String`、`scopeRevision: i64`、`spentBy: Option<String>` | 单次许可，绑定范围修订，一次派发核销一份。撤权与过期分别记录。 |
| `ExecutionScope` | `accountId: String`、`action: String`、`actorId: String`、`capabilityRevision: i64`、`contentRef: String`、`expiresAt: String`、`id: String`、`limitsRef: String`、`originId: String`、`profileId: String`、`revision: i64`、`routeRef: String`、`targetId: String`、`targetVersion: String` | 提交时冻结的执行范围：参与者、来源、目标版本、内容、路由、能力修订与限制。 |
| `Receipt` | `eventId: String`、`evidenceId: String`、`id: String`、`kind: String`、`observedAt: String`、`runId: String`、`runRevision: i64`、`sourceId: String`、`targetVersion: String` | 回执指出哪一次尝试被接手，按来源和事件身份去重，不复活已耗许可。 |
| `Run` | `actorId: String`、`botId: Option<String>`、`chatId: Option<String>`、`checkedAt: Option<String>`、`deliveryIds: Option<Vec<String>>`、`grantId: String`、`harnessId: Option<String>`、`id: String`、`messageId: Option<String>`、`nativeRunId: Option<String>`、`originId: String`、`parentRunId: Option<String>`、`requestId: String`、`retryOf: Option<String>`、`revision: i64`、`scopeId: String`、`sessionId: Option<String>`、`state: String`、`targetVersion: String` | 一次执行尝试，绑定单次许可与冻结输入。重新批准的尝试可引用前次运行。 状态：`accepted` 已核实受理，终态待核实；`failed` 有对应版本的失败终态依据；`interrupted` 有对应尝试的中断确认；`not_sent` 已确认未发并持久记录；`succeeded` 有对应版本的成功终态依据；`unknown` 可能已发，尚无可核实的受理或终态依据。 |
| `RunApproval` | `expiresAt: String`、`id: String`、`itemId: String`、`nativeApprovalId: String`、`revision: i64`、`routeId: String`、`runId: String`、`scopeId: String`、`state: String` | 运行中的原生审批请求。答复只适用于原来的具体请求，不能跨代复用。 |
| `RunStop` | `effectsRef: Option<String>`、`id: String`、`revision: i64`、`routeId: String`、`runId: String`、`state: String` | 中断请求与停止确认分开记录，已发生的效果单独核对。 |
| `ToolReturn` | `callId: String`、`deliveryId: String`、`id: String`、`reviewRunId: String`、`revision: i64`、`routeId: String`、`runId: String`、`state: String`、`version: String` | 受控工具调用交回的结果引用，指向获准交付版本。 |
### 事件

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `ExecutionGrantChanged` | `eventId: String`、`grantId: String`、`occurredAt: String`、`revision: i64` | 许可状态变化。 |
| `ReceiptRecorded` | `eventId: String`、`occurredAt: String`、`receiptId: String`、`revision: i64`、`runId: String` | 回执已按原尝试入账。 |
| `RunApprovalChanged` | `approvalId: String`、`eventId: String`、`occurredAt: String`、`revision: i64`、`runId: String`、`state: String` | 原生审批状态变化。 |
| `RunChanged` | `eventId: String`、`occurredAt: String`、`receiptId: Option<String>`、`revision: i64`、`runId: String`、`state: String` | 尝试状态按修订变化，旧未知响应不得回退较新记录。 |
| `RunStopChanged` | `eventId: String`、`occurredAt: String`、`revision: i64`、`runId: String`、`state: String`、`stopId: String` | 中断状态变化。 |
| `ToolReturnChanged` | `eventId: String`、`occurredAt: String`、`returnId: String`、`revision: i64`、`runId: String`、`state: String` | 工具交回状态变化。 |
### 动作

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `AnswerRunApproval` | `approvalId: String`、`decision: String`、`expectedRevision: i64`、`requestId: String` | 答复指定原生审批，绑定具体连接和审批。 效果 `approve`，权限 `approve`。 |
| `DecideExecutionGrant` | `decision: String`、`expectedRevision: i64`、`requestId: String`、`scopeId: String` | 本人批准、缩小范围或拒绝。仅核心核销许可。 效果 `approve`，权限 `approve`。 |
| `ReadExecutionScope` | `scopeId: String` | 读取冻结的执行范围。 效果 `read`，权限 `read`。 |
| `ReadRun` | `messageId: Option<String>`、`requestId: Option<String>`、`runId: Option<String>` | 按提交标识、尝试或消息查已登记的尝试，仅本地读。 效果 `read`，权限 `read`。 |
| `ReconcileRun` | `expectedRevision: i64`、`requestId: String`、`runId: String` | 对未知尝试的一次主动只读核对，查询前持久登记操作标识。 效果 `query`，权限 `external_read`。 |
| `ReconcileToolReturn` | `expectedRevision: i64`、`requestId: String`、`returnId: String` | 核对工具交回的原尝试。 效果 `query`，权限 `external_read`。 |
| `RequestExecutionApproval` | `expectedRevision: i64`、`requestId: String`、`scopeId: String` | 请求批准一个冻结范围，不产生外部效果。 效果 `write`，权限 `write`。 |
| `ReturnToolResult` | `callId: String`、`deliveryId: String`、`expectedRevision: i64`、`requestId: String`、`reviewRunId: String`、`runId: String`、`version: String` | 把获准交付版本交回等待中的工具调用。 效果 `disclose`，权限 `disclose`。 |
| `RevokeExecutionGrant` | `expectedRevision: i64`、`grantId: String`、`requestId: String` | 撤权阻止新行动，无法撤回已产生的外部动作。 效果 `write`，权限 `write`。 |
| `StopRun` | `expectedRevision: i64`、`requestId: String`、`runId: String` | 请求中断一次尝试，停止确认与效果核对分开记录。 效果 `dispatch`，权限 `execute`。 |
| `SubmitRun` | `expectedRevision: i64`、`requestId: String`、`scopeId: String` | 提交一次获准动作。同标识同内容只回已有记录，换内容拒绝。 效果 `dispatch`，权限 `execute`。 |

## 域 files

### 对象

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `Branch` | `id: String`、`name: String`、`repositoryId: String`、`revision: i64`、`tipId: Option<String>` | 分支指向可变，提交按仓库和对象标识引用。 |
| `Commit` | `id: String`、`objectId: String`、`repositoryId: String` | 提交引用。 |
| `GitPlan` | `baseId: Option<String>`、`branchId: Option<String>`、`expiresAt: String`、`id: String`、`operation: String`、`remoteId: Option<String>`、`repositoryId: String`、`repositoryRevision: i64`、`revision: i64`、`risks: Vec<String>`、`scopeId: String`、`targetId: String`、`worktreeId: Option<String>`、`worktreeRevision: Option<i64>` | 一次 Git 操作的冻结计划，含风险与期限。 |
| `Material` | `id: String`、`objectId: String`、`revision: i64`、`sourceId: String`、`versionId: Option<String>` | 一份材料可有多个版本。 |
| `MaterialVersion` | `commitId: Option<String>`、`contentId: String`、`id: String`、`locationId: Option<String>`、`materialId: String`、`observedAt: String`、`relativeId: Option<String>`、`repositoryId: Option<String>` | 可核实的材料版本，可带可选的 Git 检出引用。 |
| `Reference` | `end: Option<i64>`、`id: String`、`materialId: String`、`revision: i64`、`sourceId: String`、`start: Option<i64>`、`state: String`、`versionId: String` | 引用指定来源、对象、版本及可选片段。向他人披露片段另验权限。 状态：`removed` 已移除；`selected` 已选择。 |
| `Repository` | `hostId: String`、`id: String`、`revision: i64`、`rootId: String` | 本地仓库。 |
| `Source` | `accountId: String`、`checkedAt: String`、`hostId: Option<String>`、`id: String`、`originId: String`、`revision: i64`、`rootId: String`、`state: String` | 来源按账户、项目、用途划范围。撤回后停止同步和新调用。 状态：`available` 已核实可达；`revoked` 来源已撤回；`unavailable` 暂时无法核实。 |
| `WorkLocation` | `checkedAt: String`、`directoryId: String`、`hostId: String`、`id: String`、`projectId: Option<String>`、`projectRevision: Option<i64>`、`repositoryId: Option<String>`、`revision: i64`、`rootId: String`、`scopeId: String`、`sourceId: String`、`sourceRevision: i64`、`worktreeId: Option<String>`、`worktreeRevision: Option<i64>` | 可验证的工作位置引用：主机、已辨认的目录与获准子范围，可附核实的检出身份。 |
| `Worktree` | `branchId: Option<String>`、`checkedAt: String`、`contentId: String`、`creationRunId: Option<String>`、`directoryId: String`、`harnessId: Option<String>`、`headId: Option<String>`、`id: String`、`manager: String`、`primary: bool`、`registrationId: String`、`repositoryId: String`、`revision: i64`、`risks: Vec<String>` | 每棵工作树属于一个本地仓库，分别记录管理方和可验证的检出身份。 |
### 事件

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `GitObserved` | `at: String`、`eventId: String`、`repositoryId: String`、`revision: i64`、`runId: Option<String>`、`worktreeId: Option<String>` | Git 事实变化，可关联产生它的尝试。 |
| `LocationChanged` | `at: String`、`eventId: String`、`locationId: String`、`revision: i64`、`state: String` | 工作位置状态变化。 |
| `MaterialVersionObserved` | `at: String`、`eventId: String`、`materialId: String`、`revision: i64`、`versionId: String` | 观察到新的材料版本。 |
| `ReferenceChanged` | `at: String`、`eventId: String`、`referenceId: String`、`revision: i64`、`state: String` | 引用状态变化。 |
| `SourceChanged` | `at: String`、`eventId: String`、`revision: i64`、`sourceId: String`、`state: String` | 来源状态变化。 |
### 动作

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `BrowseMaterials` | `materialId: Option<String>`、`sourceId: String`、`versionIds: Option<Vec<String>>` | 查已知版本与可显示范围，缺失说明原因。 效果 `read`，权限 `read`。 |
| `DiscloseReference` | `destinationId: String`、`expectedRevision: i64`、`purposeId: String`、`referenceId: String`、`requestId: String`、`runId: Option<String>` | 按批准范围对外披露指定片段。 效果 `disclose`，权限 `disclose`。 |
| `InspectGit` | `compareIds: Option<Vec<String>>`、`locationId: String`、`locationRevision: i64`、`runId: Option<String>`、`scopeId: String` | 在获准主机只读核实 Git 状态。 效果 `query`，权限 `external_read`。 |
| `InspectLocation` | `candidateId: String`、`harnessId: Option<String>`、`projectId: Option<String>`、`scopeId: String`、`sourceId: String`、`sourceRevision: i64` | 对外只读核实主机、目录和文件版本。 效果 `query`，权限 `external_read`。 |
| `PreviewGit` | `baseId: Option<String>`、`branchId: Option<String>`、`operation: String`、`remoteId: Option<String>`、`repositoryId: String`、`scopeId: String`、`targetId: String` | 预览创建或清理影响，单独确认。 效果 `read`，权限 `read`。 |
| `PreviewReference` | `destinationId: Option<String>`、`referenceId: String` | 预览引用范围与去向。预览不发送。 效果 `read`，权限 `read`。 |
| `ReadGit` | `repositoryId: String`、`worktreeId: Option<String>` | 查已知仓库、工作树、管理方、分支、版本和差异。 效果 `read`，权限 `read`。 |
| `ReadMaterial` | `expectedRevision: i64`、`locationId: String`、`locationRevision: i64`、`referenceId: String` | 按获准范围读取材料内容。 效果 `query`，权限 `external_read`。 |
| `RegisterMaterial` | `expectedRevision: Option<i64>`、`requestId: String`、`selectionId: String`、`sourceId: Option<String>` | 登记手选材料。 效果 `write`，权限 `write`。 |
| `RemoveReference` | `expectedRevision: i64`、`referenceId: String`、`requestId: String` | 移除引用。 效果 `write`，权限 `write`。 |
| `RevokeSource` | `expectedRevision: i64`、`requestId: String`、`sourceId: String` | 撤回来源，停止已撤回来源的新读取。 效果 `write`，权限 `write`。 |
| `SelectReference` | `end: Option<i64>`、`expectedRevision: i64`、`materialId: String`、`requestId: String`、`start: Option<i64>`、`versionId: String` | 选择引用范围。选中整份材料仍要单独确认外发。 效果 `write`，权限 `write`。 |
| `SubmitGit` | `approvalId: String`、`expectedRevision: i64`、`planId: String`、`requestId: String` | 按冻结计划和独立许可提交一次 Git 操作。 效果 `dispatch`，权限 `execute`。 |

## 域 harness

### 对象

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `Harness` | `accountId: String`、`clientVersion: String`、`displayName: String`、`id: String`、`profileId: String`、`protocolVersion: String`、`revision: i64`、`sourceId: String` | 执行环境，按来源、账户和档案辨认。展示名与版本不构成能力证据。 |
| `HarnessCapabilities` | `actions: Vec<String>`、`complete: bool`、`evidenceId: String`、`expiresAt: String`、`harnessId: String`、`id: String`、`modelIds: Vec<String>`、`observedAt: String`、`revision: i64`、`scopeId: String` | 能力记录只证明特定来源、账户档案、版本、范围和时间内可用的组合。到期即失效。 |
| `Session` | `chatId: String`、`cutoffId: Option<String>`、`harnessId: String`、`id: String`、`revision: i64`、`sourceSessionId: Option<String>`、`state: String` | 原生上下文。每个已绑定的 Session 只归一个 Chat，归属冲突时停止接续。 状态：`bound` 已核实唯一归属；`conflict` 归属证据冲突，隔离待核实；`unavailable` 保留归属，当前不可接续。 |
| `SessionRoute` | `capabilitiesId: String`、`chatId: String`、`cutoffId: Option<String>`、`differences: Vec<String>`、`harnessId: String`、`id: String`、`materialIds: Vec<String>`、`mode: String`、`modelId: Option<String>`、`scopeId: String`、`selection: i64`、`sessionId: Option<String>`、`sourceSessionId: Option<String>` | 候选路由：接续或新开意图、选择序号、能力引用与披露差异。仅预览不创建线程。 |
### 事件

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `HarnessCapabilitiesChanged` | `eventId: String`、`harnessId: String`、`reason: String`、`revision: i64`、`scopeId: String` | 能力依据变化，迟到响应不恢复已作废的选择。 |
| `SessionAvailabilityChanged` | `eventId: String`、`revision: i64`、`sessionId: String`、`state: String` | 原生上下文可用性变化。 |
| `SessionBound` | `chatId: String`、`eventId: String`、`harnessId: String`、`revision: i64`、`runId: String`、`sessionId: String` | 原生上下文完成唯一归属绑定。 |
### 动作

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `InspectNativeSession` | `requestId: String`、`scopeId: String`、`sessionId: String` | 核实 Session 唯一归属与当前状态。 效果 `query`，权限 `external_read`。 |
| `PreviewSessionRoute` | `chatId: String`、`cutoffId: Option<String>`、`harnessId: String`、`materialIds: Vec<String>`、`mode: String`、`modelId: Option<String>`、`scopeId: String`、`selection: i64`、`sessionId: Option<String>`、`sourceSessionId: Option<String>` | 预览新开、接续、分叉或显式交接的候选路由与披露差异。 效果 `read`，权限 `read`。 |
| `ReadHarness` | `chatId: String`、`harnessId: Option<String>`、`sessionId: Option<String>` | 查看已核实的 Harness、原生上下文和适用范围。 效果 `read`，权限 `read`。 |
| `RefreshHarnessCapabilities` | `harnessId: String`、`requestId: String`、`scopeId: String`、`selection: i64` | 对外只读刷新能力，限已验证无执行副作用的路径。 效果 `query`，权限 `external_read`。 |
| `SubscribeNativeSession` | `requestId: String`、`scopeId: String`、`sessionId: String`、`until: String` | 在期限内接收原生上下文变化，撤权或到期即停止。 效果 `query`，权限 `external_read`。 |

## 域 project

### 对象

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `Goal` | `id: String`、`outcome: String`、`revision: i64` | 希望发生的改变，可暂时没有计划。与任务多对多。 |
| `Project` | `archived: bool`、`id: String`、`name: String`、`revision: i64` | 轻量工作空间，身份独立于名称、路径、仓库和分支。可归档、恢复，不设项目进度。 |
| `ProjectLink` | `projectId: String`、`revision: i64`、`targetId: String`、`targetKind: String` | 项目与来源或对象的可选关联。解除关联不删除文件和其他对象。 |
| `Task` | `archived: bool`、`criteria: String`、`decisionId: Option<String>`、`deliveryId: Option<String>`、`goalIds: Vec<String>`、`id: String`、`parentId: Option<String>`、`paused: bool`、`phase: String`、`reason: Option<String>`、`reviewRequired: bool`、`revision: i64`、`title: String`、`version: Option<String>` | 持续责任、完成条件和等待原因。暂停、阻塞、归档分别处理，运行成功不代替验收。 状态：`active` 进行中；`cancelled` 已取消；`completed` 已完成；`pending` 待开始；`review` 待验收。 |
| `TaskDependency` | `condition: String`、`prerequisiteId: String`、`revision: i64`、`scope: String`、`taskId: String` | 任务之间的前置依赖与适用范围，不能形成自我依赖。 |
| `TaskLink` | `mark: String`、`revision: i64`、`targetId: String`、`targetKind: String`、`taskId: String` | Chat、人或 Bot 与任务的关系标记。负责同时意味着相关，不授予权限。 状态：`assigned` 负责；`related` 相关。 |
### 事件

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `GoalCreated` | `eventId: String`、`goalId: String`、`revision: i64` | 目标已建立。 |
| `ProjectChanged` | `eventId: String`、`intent: String`、`projectId: String`、`revision: i64` | 项目记录按修订变化，intent 说明本次意图。 |
| `TaskChanged` | `eventId: String`、`intent: String`、`revision: i64`、`taskId: String` | 任务记录按修订变化。 |
| `TaskLinkChanged` | `actorId: String`、`at: String`、`changeId: String`、`eventId: String`、`linked: bool`、`mark: Option<String>`、`revision: i64`、`targetId: String`、`targetKind: String`、`taskId: String` | 任务关系标记变化，带实际发起者与时间。 |
### 动作

| 名称 | 字段 | 说明 |
| --- | --- | --- |
| `ChangeProject` | `expectedRevision: i64`、`intent: String`、`name: Option<String>`、`projectId: String`、`requestId: String` | 改名、归档或恢复项目，按预期修订去重。 效果 `write`，权限 `write`。 |
| `ChangeTask` | `basisId: Option<String>`、`basisRevision: Option<i64>`、`expectedRevision: i64`、`intent: String`、`reason: Option<String>`、`requestId: String`、`taskId: String`、`version: Option<String>` | 开始、暂停、恢复、提交验收、完成、取消、重开或归档，带依据引用。 效果 `write`，权限 `write`。 |
| `ConfirmRemoval` | `expectedRevision: i64`、`objectId: String`、`objectKind: String`、`previewId: String`、`requestId: String` | 按目标修订和预览引用确认删除。 效果 `write`，权限 `write`。 |
| `CreateGoal` | `outcome: String`、`requestId: String` | 建立目标。 效果 `write`，权限 `write`。 |
| `CreateProject` | `name: String`、`requestId: String`、`sourceId: Option<String>`、`sourceRevision: Option<i64>` | 空建或用已核实的来源建立项目。 效果 `write`，权限 `write`。 |
| `CreateTask` | `criteria: String`、`goalIds: Vec<String>`、`parentId: Option<String>`、`parentRevision: Option<i64>`、`requestId: String`、`reviewRequired: bool`、`title: String` | 创建或拆分任务。 效果 `write`，权限 `write`。 |
| `PreviewRemoval` | `objectId: String`、`objectKind: String` | 查询删除影响，不触发磁盘清理。 效果 `read`，权限 `read`。 |
| `ReadProject` | `includeArchived: bool`、`name: Option<String>`、`projectId: Option<String>` | 查项目、已关联对象与归档状态。 效果 `read`，权限 `read`。 |
| `ReadTask` | `goalId: Option<String>`、`includeArchived: bool`、`taskId: Option<String>` | 查任务树、阶段、依赖、暂停及等待原因。 效果 `read`，权限 `read`。 |
| `ReadTaskLinks` | `history: bool`、`mark: Option<String>`、`targetId: Option<String>`、`targetKind: Option<String>`、`taskId: Option<String>` | 分别从任务和端点查询相关项、负责项及变更来源。 效果 `read`，权限 `read`。 |
| `SetProjectLink` | `expectedRevision: i64`、`linked: bool`、`projectId: String`、`requestId: String`、`targetId: String`、`targetKind: String`、`targetRevision: i64` | 连接或解除项目关联，目录解析与读写另验权限。 效果 `write`，权限 `write`。 |
| `SetTaskDependency` | `condition: Option<String>`、`expectedRevision: i64`、`linked: bool`、`prerequisiteId: String`、`prerequisiteRevision: i64`、`requestId: String`、`scope: String`、`taskId: String` | 关联或解除前置依赖，拒绝循环依赖。 效果 `write`，权限 `write`。 |
| `SetTaskLink` | `expectedRevision: i64`、`linked: bool`、`mark: Option<String>`、`requestId: String`、`targetId: String`、`targetKind: String`、`taskId: String` | 在指定两端之间设为相关、负责、退回相关或解除。同值重试不产生第二条关系。 效果 `write`，权限 `write`。 |
| `TransferTaskLink` | `fromId: String`、`fromKind: String`、`fromRevision: i64`、`requestId: String`、`taskId: String`、`toId: String`、`toKind: String`、`toRevision: i64` | 把负责标记从一端移到另一端，不转移权限、记忆或旧回执。 效果 `write`，权限 `write`。 |

[TypeScript 声明](api.v0.1.d.ts) · [结构清单](api.v0.1.schema.json) · [往返样例](api.sample.v0.1.json) · [ADR 0009](../engineering/decisions/0009-public-api-v01-contract.md)
