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
| `ReadCoordination` | 7 个 view：`participants` / `config` / `memory` / `impact` / `director` / `proposals` / `invitations`；权限先于对象读取；裁剪来源与 `evidenceRefs` 越权项、列缺口；按 `(updated_ms, stable_key)` + `updated_seq` 水位分页，`cp1` 自校验游标过期/篡改/跨条件转 `revision_mismatch` 要求重读；无外查 | 无 |
| `SaveBot` | 创建 `bot_id=None, expectedRevision=0`，`ownerId` 由核心绑定主体；修改核 `can_manage_bot`；配置草案解析并核 `duty` 非空、模型在 `harnessId` 下可归属；内容变更追加不可变 `(botId, version)` 并推进 `configVersion`，仅改名不动配置版；同名/同模型不合并身份；配置变更使旧配置版本提议失效 | `ParticipantChanged(kind="bot")`（无变化不发） |
| `ChangeBotState` | `enabled` / `disabled` / `deleted`；停用暂停 Director（推进席位修订使旧角色修订失效）、提议转 stale、列出缺接手任务、保留在途 Run；重新启用重验配置与 `can_enable_bot`、沿用身份、旧提议不复活、不补发积压；删除须先停用、有效未过期 `impactRef` 预览且影响修订/指纹未变、已解除所有 Director 席位、无未处理责任与自动化，终态不可复活、配置与记忆内容不可再读出 | `ParticipantChanged`（bot/memory/participation）、`DirectorChanged`、`CoordinationChanged` |
| `SaveTeam` | 创建绑定 `ownerId=actor.userId`，改名核 `can_manage_team` 与修订 | `ParticipantChanged(kind="team")`（无变化不发） |
| `SetParticipation` | 仅 `User/Bot × Team/Chat/Project` 六种组合；分别比较 `containerRevision` 与关系 `expectedRevision`；`present=false` 保留行与修订防旧窗口重入；同值不重复建边；不写 `TaskLink` | `ParticipantChanged(kind="participation", targetRef="SK:SID\|CK:CID")` |
| `ChangeBotMemory` | `save`（省 `memoryId`）/ `correct`（必填 `memoryId`+`draftRef`）/ `delete`（必填 `memoryId`、禁传 `draftRef`）；校验版本化未撤回且可读的 `sourceRef`、范围/用途交集、到期瞬间失效；删除与撤源立即置 `contentRef=None` 并清 `coordination_memory_cache` | `ParticipantChanged(kind="memory")` |
| `SetDirector` | `(userId, scopeRef)` 唯一键，仅本人（`actorKind="user"`）且 `userId=actor.userId`；任命须启用中 Bot + 有效未来截止；退出同时清空 `botId`/`expiresAt` 且席位修订存续；换任/解除使旧角色修订失效并将依赖该角色的 open/selected 提议原子转 stale；范围精确匹配不自动扩大 | `DirectorChanged`、`CoordinationChanged` |
| `ProposeCoordination` | `originKind ∈ {tool,director,flow,local}`，`originRef` 必须经 `verify_origin` 可信核实；`botId` 与 `configVersion` 成对且等于当前版；依赖 Director 时核 `directorRevision`、Bot、服务对象 `(userId, scopeRef)` 与未到期席位；`chatId`/`taskId` 独立保存互不推导；`reason`/`impact` 非空；`inputRefs` 仅获准版本化可读引用；步骤期限不超提议且 `after` 限同草稿、拒绝缺失/自指/环（拓扑排序）；`uncertainty` 非空可存 open 但停在澄清；只存建议不建 Task、不启模型；`supersedesId` 取代时同一事务将旧 open 提议转 stale 并保留全部历史 | `CoordinationChanged`（新提议及被取代提议） |
| `SelectCoordination` | 仅本人；`open → selected` 或 `open/selected → withdrawn`；终态/已 stale 不可再变；过期或角色/配置快照失效时**先原子提交 `state=stale`、修订+1 与一条 `CoordinationChanged`** 再返回 `revision_mismatch`（首次落账失效发一次事件）；`select` 前复核无 uncertainty、具体目标与版本（不能凭受理回执填产物）、版本化可读输入、逐步与全链额度 `remaining>0`、有效交还范围——禁发时整笔回滚保持 `open` 零事件；不派发、不取消已派发尝试 | `CoordinationChanged` |
| `SetInvitation` | `(proposalId, actor.userId)` 本人修订，`expectedRevision` 对邀请修订（首次 0）；`notBefore` 合法时间戳；静音/最早提醒/未 open/已过期/暂缓或积压（端口）时显示“此刻无需打扰”；`record_invitation_prompt` 记录已提示的提议修订而不增邀请修订、不发事件，同一提议修订不反复打断；不动提议决定与草稿 | `InvitationChanged`（无变化不发） |

事件存于 `coordination_event`，同事务与事实/去重台账提交，含独立 `eventId`、`revision`、`at`，
无正文、理由或记忆内容。四类事件字段与 `handoff` 结构完全一致（`at` 沿用 #63 已登记的
事件信封偏差，不编造 `occurredAt`）。`events()` 遇到表内未知 `kind` 返回错误，绝不输出未知类型。

## 错误模型映射（ADR 0009 canonical 蛇形码）

本域候选类别名不直接上线上码：

| 语义 | canonical `code` |
| --- | --- |
| 身份未核实 / 宿主会话无效 | `sender`（零副作用） |
| `denied`（无权、不可见、目标不存在不区分） | `not_permitted` |
| `invalid`（字段/组合/状态迁移/自指/环） | `invalid` |
| `stale`（`expectedRevision` / `containerRevision` / 预览过期或变化 / 提议失效 / 分页游标过期） | `revision_mismatch` |
| `conflict`（同 `requestId` 换参、换主体、跨操作同号、重复交还） | `request_mismatch` |
| `clarify`（引用缺失或歧义、`impactRef` 缺/错、缺具体版本/限额禁发） | `target_mismatch`（或缺必填目标时 `target_missing`） |
| `expired`（时间到期瞬间失效） | `authorization_expired` |
| 来源撤回 | `authorization_withdrawn` |
| 未处理责任/自动化占用 | `write_lock_held` |
| 交还或原尝试未知（禁止接管/补送） | `outcome_uncertain` |
| 持久化失败（整笔回滚） | `temporarily_unavailable` |

## 窄端口与跨域接线（#74）

### `ActorContext`（宿主每次调用注入）

宿主从受信会话构造 `ActorContext { user_id, source_id, account_id, profile_id, actor_kind, permissions, verified }`。
`permissions` 是**当前有效权限**（撤权后必须移除对应字符串），因此权限检查天然先于去重缓存：
撤权后同 `requestId` 重放返回 `not_permitted` 而非缓存结果。用户身份另经
`facts.verified_user` 核实；`SetDirector` / `SelectCoordination` / `SetInvitation` 与接续的
`user` 触发额外要求 `actor_kind == "user"`。

### `CoordinationFactsPort`（领域事实与细粒度权限，#74 装配到各所属域）

| 端口组 | 生产来源（#74 接线） | 未接入默认/原则 |
| --- | --- | --- |
| `verified_user` | 宿主已核实本地身份 | 缺失视为身份无效或不可见，本域无登录/冒充 |
| `can_manage_bot` / `can_create_bot` / `can_enable_bot` / `can_manage_team` / `can_manage_participation` | 03 管理授权/项目权限端口 | 管理权与来源读、披露、执行、核对互不授予 |
| `can_read_scope` / `can_write_scope` / `object_visible` / `can_propose_for` | #44 项目/任务、#41 Chat 可见与写权 | 不可见统一 `not_permitted`，不泄露存在性 |
| `container_fact` / `in_scope` / `scope_contains` | #44 Project、#41 Chat 容器修订与删除事实（Team 由本地 `coordination_team` 提供修订） | 容器删除后读取隐藏孤立参与，显式 `cleanup_deleted_container` 凭预览清理 |
| `bot_config_draft` / `model_in_harness` | #45 配置草案、#42 Harness 模型目录 | 模型无归属拒绝 |
| `memory_draft` / `source_access` / `can_read_memory` / `can_write_memory` | #46 来源与 Reference 版本/读权/撤回状态 | 本地另有 `coordination_meta` 的 `revoked-source:*` 墓碑双保险 |
| `proposal_draft` / `verify_origin` / `origin_run_id` | #43/#41 受信工具调用（原 Run、连接、调用）或 #38 流程规则版本与触发记录 | 普通回复文本或自报 Run 编号不算可信来源 |
| `evidence_readable` / `input_ref_version` / `target_fact` / `limit_fact` | #46 Reference、#44/#43 目标与执行限额 | 非版本化、撤源或超范围拒绝 |
| `return_scope_valid` / `return_scope_allows` | 预览冻结的 `returnScopeRef`（限定交还对象、渠道与范围） | 不匹配本地直接拒绝，零 #70 调用 |
| `step_delivery` / `delivery_version` / `rule_authorized` / `bot_inflight_runs` / `bot_unhandled_tasks` / `bot_automations` / `proposal_reminder_blocked` | #47 交付与 DecisionPoint、#43 在途 Run、#44 Task 负责缺口、已授权流程规则 | 受理回执不等于交付；未提供事实即 fail-closed |

### `ExecutionCoordinationPort`（#74 桥接 #70 `dispatch`，本域不另建执行许可或发送路径）

`CoordinationDomain` 在调用该桥接前**不持有本地事务**（测试用同一 SQLite 连接上的
`unchecked_transaction` 探针实测，若外层有事务会立即失败），调用顺序为：

1. 本地可见性/范围/版本预检 → 2. `exec` 桥接（#70 自己开事务、核权、登记与至多一次外部动作） →
3. 本地短事务记录关联与去重结果。桥接返回 `Err(ApiError)` 时原样透传 canonical 码，本地零部分写入、失败保旧。

| trait 方法 | #74 桥接到 #70 的方法 | 说明 |
| --- | --- | --- |
| `run(run_id)` | `Core::execution_read_run`（或 #70 内部只读查询适配） | 只读 Run 状态/父 Run，用于父链成环检查与原 Run 状态判断 |
| `link_run_origin(child, parent)` | `Core::execution_link_run_origin(child, parent, None)` | 仅关联已由 #70 登记的 Run；#71 先核提议 `selected`、未过期、步骤就绪、前置交付 `verified=true`、父链无环非自指；flow/local 提议 `parent=None` 不虚构 C0/B1 |
| `return_tool_result` | `Core::execution_return_tool_result(&DispatchCaller, now, &ReturnToolResult, &mut ExecutionPort)` | `DispatchCaller.actor_id = actor.user_id`，权限取当前有效权限；`disclose` 许可、原等待工具调用、连接代次与唯一交还位全部由 #70 判定 |
| `reconcile_tool_return` | `Core::execution_reconcile_tool_return(&DispatchCaller, now, &ReconcileToolReturn, &mut ReconcilePort)` | `external_read`、读权、每 Q 先登记再至多查一次、六项证明匹配、交还修订递增全部由 #70 判定；协调域从本地 `return_id` 恢复记录并拒绝跨主体/无本地读权访问 |

跨域方法（均为本模块公开缝，不是新增公共契约动作）：

- `link_step_run`：已选提议步骤与 #70 已登记 Run 的原发起关联与防重复认领；`coordination_step_run` 以 `child_run_id` 为主键防两个步骤认领同一 Run。
- `return_to_origin`：按原 Run/原调用/冻结交付版本与 `returnScopeRef` 交还；本地 `coordination_return` 以 `step_id` 与 `(run_id, call_id)` 去重——同 `requestId` 重放只回本地记录，**换 `requestId` 也拒绝重复交还**（unknown 与 received 均不补送）。未知时显示待核对。
- `reconcile_tool_return`：仅本地可见且本人主体可调 #70 核对；`reconcile_tool_return` 不改 Run、写权或默认目标，普通 Run 回执不能替代交还核对。
- `evaluate_followup` / `propose_followup_analysis`：只有原调用已结束（非 `accepted`/`unknown`）、交还既非 `unknown` 也非 `received`（确知未交还或可信零发），且触发为本人显式 `user` 或已授权 `rule` 且交付版本匹配时，才生成一份**新的 open 提议**（`origin_kind` 分别 `local`/`flow`，无直接父 Run）。`coordination_followup` 以 `trigger_ref` 主键保证同一规则触发重放只回已有提议、换版本冲突。**任何 unknown（交还或原 Run）均 `outcome_uncertain` 阻止另派与接管（`takeover_allowed` 恒 false）**，延续本人未决裁定前的保守规则。
- `project_participation_projection` / `cleanup_deleted_container` / `preview_bot_impact` / `preview_container_cleanup` / `populate_memory_cache` / `invalidate_source` / `record_invitation_prompt`：供 #74/#67 与受信宿主调用的内部辅助缝。

## 单一存储、DDL 与 #74 集成核对清单

所有表都在调用方传入的同一条 Core SQLite `Connection` 上，`init(&Connection)` 幂等执行
`CREATE TABLE / INDEX IF NOT EXISTS`，**不 bump `PRAGMA user_version`、不开第二个连接或文件、
不写 `core/migrations/`**。17 张表（全部 `coordination_` 前缀）：

`coordination_meta`、`coordination_team`、`coordination_bot`、`coordination_bot_config`、
`coordination_participation`、`coordination_memory`、`coordination_director`、
`coordination_proposal`、`coordination_step`、`coordination_invitation`、
`coordination_impact_preview`、`coordination_request`、`coordination_event`、
`coordination_return`、`coordination_step_run`、`coordination_memory_cache`、`coordination_followup`。

#74 总装须处理：

1. **正式迁移**：把上述幂等 DDL 折入 `core/migrations/` 下一编号迁移，统一 `user_version`，补旧库升级、`.vN.bak` 备份、迁移中断回滚与恢复后重读测试；删除对子目录内联 `init` 的运行时依赖或保持幂等兼容。`core/src/lib.rs` 注册 `pub mod coordination;`（提交内本任务保持 `lib.rs` 零差异）。
2. **项目参与单一写入点**：`coordination_participation` 是 User/Bot × Team/Chat/Project 唯一写入表；#67 `SetProjectLink` 已拒绝 `User/Bot`（`project/domain.rs` 只写 `Chat/Task/Source`）。#67 当前 `read_project` **尚未读取 Participation 成员投影**，#74 必须让项目成员视图只读投影 `coordination_participation`（或经 `project_participation_projection`），不得另建成员表双写。`Team` 的 `scope_ref` 归属需 #74 经 `facts.in_scope` 明确映射（契约 `Team` 无 `scopeRef` 字段）。
3. **并行账本与去重命名空间**：`coordination_request`（含主体 `principal_key`）与 #70 `dispatch_request`、#66 `chat_*`、#13 `requests` 并行。#74 应统一跨域 `requestId` 命名空间或做跨表唯一冲突核对（例如 `ReconcileToolReturn.requestId` 与 `ReturnToolResult.requestId` 跨表同号冲突，本域测试 mock 了共享命名空间，生产需 #74 保证）。`coordination_return` 只存协调侧步骤到 `ToolReturn` 的关联与状态镜像，真实交还事实与状态机以 #70 `dispatch_tool_return` 为准，#74 可在读取时用 #70 最新状态刷新镜像。`coordination_memory_cache` 仅为派生缓存，可随时清空重建，撤源/删除/纠正即物理清除对应行。
4. **端口装配**：`CoordinationFactsPort` 与 `ExecutionCoordinationPort` 由 #74 用真实核心事实与 #70 `Core` 适配实现，生产不得使用测试 mock；缺外部桥接时默认 `NoExecutionBridge` 返回 `capability_missing` / `not_permitted` fail-closed（只保留本地建议与报告）。#70 已知非阻塞缺口（`execution_link_run_origin` 的 `retryOf` 覆盖与跨来源校验——本模块固定传 `retry_of=None` 并本地做父链环检查；`ReturnToolResult` 的 `scopeId/grantId` 契约缺口）由 #74 一并核对。
5. **事件同步**：本域事件字段含 `at` 无 `occurredAt`（#63 已登记偏差），`ParticipantChanged.kind` 取值为 `bot`/`team`/`participation`/`memory`，#73/#14 订阅投影按此解析；撤权后停止推送与补读，订阅不启动执行。

## 契约缺口与给 #74 的适配项汇总

- **动作返回形状未在 `contract.json` 规定**：模块返回 `BotSaveResult`、`ReadCoordinationResult` 等视图适配结构（内嵌全部 `handoff` 公共对象，附 `replayed`/`gaps`/`allowed`/`notices` 等），没有复制第二套对象字段。
- **`CoordinationStep` 无 `revision` 字段**：步骤行创建后不可变，修改步骤须经 `supersedesId` 生成新提议 id 与全新步骤 id；步骤级修订并发由所属提议 `expectedRevision` 守卫。
- **`ParticipantChanged.kind` 与 `choice`/`operation`/`view`/`originKind` 在契约中是自由 string**：枚举闭合集在 README/模块常量固定（`choice=select|withdraw`、`operation=save|correct|delete`、7 种 `view`、4 种 `originKind`），属 #63 已登记的 README-only 枚举类缺口同类。
- **`ChangeBotState` 删除成功路径无单独 BotDeleted 事件**：契约仅四类事件，用 `ParticipantChanged(kind="bot", revision=删除后修订)` 表达，消费者读 `Bot.state` 得 `deleted`。
- **待本人决定项保持未决**：跨环境最少内容留存范围/期限、未知尝试何时允许其他执行方接管均沿用 #38 未决状态；本实现只读本地已获准引用、不扩大留存，未知一律不接管、不重发、不补送分析。

## 独立测试与格式化

```sh
sh core/src/coordination/run_tests.sh
python3 -I -B design/api/domains/coordination/check.py
```

`run_tests.sh` 先核对 `core/src/lib.rs` 相对 HEAD 干净且未含 `pub mod coordination;`（否则退出不覆盖），
`mktemp -d` 备份原字节并 `trap` 恢复，`lib.rs` 临时追加 `pub mod coordination;` 后运行
`sh app/cargo.sh test --locked --offline -p records`，核对测试通过且本模块 `coordination::tests::`
测试函数数不少于 25（当前 37 个 `t01..t37` 测试加时间解析单测），按测试退出码退出并恢复 `lib.rs`。

测试全部使用内存 SQLite（同一连接）与纯模拟 `MockFacts` / `MockExec` 端口，合成数据，无网络、
无真实账户、无模型调用、无子进程。覆盖：六种参与组合与容器/关系双修订、`present=false` 修订保留、
Project 单一写入投影、删除容器隐藏与预览清理竞态；`requestId` 幂等/跨主体冲突/权限先于缓存/身份核实；
Bot 身份与不可变配置版本、模型归属、启停角色暂停与提议失效、删除预览/角色清理/终态不可复活与缓存清理；
记忆增改删/版本化来源/范围用途交集/到期瞬间失效/撤源清缓存；Director 本人与截止守卫/范围不扩大/席位存续/
换任不复制记忆；提议来源可信配对/Director 快照/`chatId` 与 `taskId` 独立/步骤 DAG 与版本化输入/期限/限额/
uncertainty 停在澄清/原子取代保历史/Select 状态机与禁发回滚/失效落账一次事件；邀请时机静音积压与同一修订不反复打断；
7 视图读取与裁剪、分页水位与同键排序/游标篡改跨条件过期重读；四类事件精确字段集与未知 kind 拒绝；SQLite 触发器
注入中途失败的整笔原子回滚与失败保旧、去重台账无污染；步骤-原 Run 关联防重复认领/父链环/前置已核实交付而非受理回执；
原通道交还成功重放/换号拒绝/错误目标与披露权拒绝、丢确认 unknown 重开持久化后规则重放与换触发号均不补送不接管、
交还核对零查询条件与错证明不改判、匹配证明一次落账、撤权重放不查；结束后显式本人或规则接续只提议一次。

## 兼容与回退

不修改桌面 v1 四命令、`contracts/` 或旧存储表；旧核心不读 `coordination_*` 表，配旧端只读既有桌面交接，
协调写入入口在 #74 接入前由能力协商隐藏或返回只读降级。回退时先停止新增协调提议/选择/交还发起，保留
`coordination_request` 去重键、提议修订、关联 Run 与交还状态供按原标识对账，禁止回退成跨 Chat 共写或重放。
