# core/src/chat — 对话、消息、草稿与接续（Issue #66）

chat 域核心后端模块，覆盖 `design/api/domains/chat/contract.json` 全部 8 个
动作：ReadChat（list/targets/messages/detail/checkpoints/restore/impact 七
视图）、CreateChat（含分叉）、ChangeChat（archive/restore/delete）、
SelectChatTarget、SaveMessage、CorrectMessageTarget、SaveCheckpoint、
RelocateCheckpoint。

公共输入动作与实体记录（Chat、Message、ChatTarget、Draft、Checkpoint 及
8 个动作输入）复用 `handoff::api::chat`（契约唯一源，ADR 0009）。动作的
组合结果视图、端口快照与辅助类型是本模块本地定义（`actions.rs` 的
`CreateChatResult`、`ChangeChatResult`、`ReadChatResult` 等 14 个类型及
`RelocateCheckpointResult` 别名，`mod.rs` 的 `RouteSnapshot`、
`FrozenSend`、`IncomingReceipt`、`CatalogObservation`、`ChatAuth` 等）。
这些本地类型待 #74 收口进公共契约，当前不算第二套公共输入/实体定义。

## 结构

- `mod.rs` — `Chat` 结构、窄端口 trait、共享类型与工具函数。
- `store.rs` — `chat_` 前缀表的幂等 DDL、行映射、requestId 账本、事件、
  分页游标。
- `actions.rs` — 8 个契约动作 + `open_draft` + `observe_catalog`。
- `send.rs` — 发送门控、尝试账本、迟到回执、主动核对、入站登记。
- `tests.rs` / `scenario_tests.rs` — 单元测试与十情景/A→B→A 对照。
- `run_tests.sh` — 独立可复跑测试入口（见下）。

## 窄端口（不实现第二套派发）

- `ChatHarnessPort`：路由快照、许可查询/核销（`spend_grant` 在发送事务内
  调用，与尝试登记同库同事务）、时钟、在线性、实时读取、材料状态。
- `ChatExecutionPort`：`submit`（派发冻结快照）与 `reconcile`（受理查询）。
  执行派发与许可核销策略本身归 #70（`core/src/dispatch/`）；本模块在路由/
  目标/目录/许可/线程写权任一前置失败时**零外调**。

## draftId 是领域内部行为（非新增 IPC 动作）

候选契约没有独立 CreateDraft 动作（设计已知点 F6）。按 chat README「首次
打开分配稳定 draftId」，`open_draft` 在领域内部实现：同一 Chat 重复打开
返回同一 draftId（幂等），初始修订 0，不产生事件。只有明确的保存动作
（SaveCheckpoint / RelocateCheckpoint）才产生可跨重开恢复的持久修订；
未保存的视图缓冲不冒充已保存修订。缺/错 draftId 一律 `invalid` 拒绝。

## 选区与 UTF-16

选区偏移按 UTF-16 码元计（与桌面 v1 Anchor 一致）。反向选区
（anchor > focus）合法且原样保留方向；偏移切开 UTF-16 代理对、负偏移、
越界均 `invalid` 拒绝，失败零副作用（草稿修订不动、无事件）。恢复时同时
返回光标位置、方向与滚动位置。

## 修正后的核心不变量

- **接续点原点必须是当前稿（B1）**：RelocateCheckpoint 同时校验当前草稿
  预期修订与 `origin.draft_revision == draft.revision`；旧原点、换材料、
  来源撤回、确认期间换版一律 `stale`/`target_mismatch`/
  `authorization_withdrawn` 拒绝且零写入，旧正文不会覆盖新稿。
- **发送同号重放幂等（B2）**：`chat_attempts.frozen` 保存首次冻结的请求绑定
  （chat/message/thread、消息修订、原路由身份、正文、引用、选择、代次）。
  同号重放只比较主体与请求绑定及冻结语义，不比较当前消息/选择/代次/路由
  是否存在；消息被纠正、选择切换、连接换代、路由移除或原尝试已
  Accepted/Unknown/NotSent 后仍返回原尝试状态，零新增派发/核销。同号异参
  或换主体返回 `request_mismatch`。
- **去重账本按主体/档案分区（B3）**：`chat_requests` 与 `chat_attempts` 记录
  `principal`（actor/accountId/profileId）；跨主体同 requestId 冲突拒绝且
  不返回他人缓存结果；先做动作权限校验再查去重。
- **纠正后新发送用新目标路由**：CorrectMessageTarget 保留历史
  `message.route_id` 与旧尝试归属不变；后续新尝试按纠正后的
  `message.target_id` 对应路由解析并冻结新修订，目标路由失效则拒绝而不
  退回旧路由。
- **回执核对冻结来源身份**：`IncomingReceipt` 携带 harness/source/account/
  profile；`apply_receipt` 与冻结输入逐字段比对（含 chat/message/route/
  selection/generation/thread），不匹配归类 `Foreign` 隔离拒绝，不生效。
- **主动核对校验原路由归属/代次**：`reconcile` 用冻结身份构造 GrantKey，
  要求当前路由仍属本 Chat 且环境/账户/档案/模型/连接代次与冻结一致；不符
  或路由缺失时降级零外调，保留原状态。每个 Q 先持久登记再至多查一次：
  撤权/到期/归属不符时登记后零查，同号重放不再查，恢复读权后需新 Q。
- **权限边界**：写动作需 `write` 且读权；`delete` 还需独立 `dispose`；
  目录外部刷新（`observe_catalog`）与原尝试核对（`reconcile`）各需有效
  `external_read`。公共 Auth 暂无 `dispose`/`external_read`/account/profile
  字段，当前为模块本地 `ChatAuth` 字段并登记为 #74 契约缺口。
- **入站登记**：按 `(chatId, sourceRef)` 去重；同事件同内容幂等返回旧消息，
  异内容拒绝并在 `chat_inbound_conflicts` 留痕、不覆盖；归档 Chat 拒绝
  入站登记。
- **只读视图的派生行**：ReadChat 的 targets 候选、impact 预览与分页游标
  会在本地写入短生命周期的派生行（`chat_targets`/`chat_impacts`/
  `chat_cursors`）以支持后续引用与分页；不产生业务事实、不登记 ChatChanged
  事件、不调用外部端口。ReadChat 仍为零外调本地读取。

## 环境切换与迟到回执

- 每次 SelectChatTarget 选择序号单调递增（含切回 A：A1→B2→A3）。
- 目录响应按（选择序号, revision）接纳：错序号、过期、不完整、修订不更高
  一律丢弃，零副作用且从不清空有效目录；expiry 只是单次响应 TTL，不参与
  新旧排序。
- 迟到回执只更新原 attempt，绝不触碰草稿、选区、其他聊天或其他尝试。
  Unknown 绝不自动重发。回执来源、账户、档案、线程、路由与代次逐项核对。
- 许可绑定（环境, 模型, 连接代次）：跨环境切换不继承，同名环境换代后旧
  批准与旧目录不可作为发送依据。重放已有尝试不重新核销。
- ChatTarget 按 `routeId` 在同 Chat 内解析（relay 42-41-chat-target-route）。

## F5 位置双写一致性

接续点同时保存草稿选区（anchor/focus/scrollTop/focusArea）与材料位置
（materialId/materialVersionId/positionId）。二者一致性规则：`focus_area
== "material"` 时材料三元组必须齐全；材料位置缺任一项整笔 `invalid`。
恢复时若材料已换版，降级为 relocate 模式：返回草稿与草稿选区、清掉旧
材料定位并提示重新定位，不自动投射旧选区。

## 最小内容留存

遵守 API-IMPLEMENTATION 最小内容留存未决约束（owner 未决项未扩大前）：
本模块只保存契约/本地交接必要的草稿文本、选区、引用 id 列表、尝试冻结
快照与状态，不保存额外原始聊天正文或材料副本；原始内容留在原生
Harness，经 `ChatHarnessPort::read_live`/`material` 窄端口按需读取。
入站冲突留痕只记字段差异名，不复制冲突正文。

## 持久化说明（供 #74 核对迁移合并）

复用同一 Core SQLite 连接，不新建库文件；`store::init` 在模块初始化事务
内幂等建表（全部 `chat_` 前缀，含 `chat_ids` 计数器、`chat_requests`
requestId 账本含 principal、`chat_attempts` 含 principal、`chat_events`
事件、`chat_inbound_conflicts` 入站冲突留痕、`chat_tombstones` 删除墓碑）。
未触碰 `core/migrations/`；若 #74 合并迁移，把这些 DDL 折算进迁移链即可，
语义等价（全部 `IF NOT EXISTS`）。

## 已知契约缺口与架构缺口（留给 #70/#74）

- CreateChat 的 `referenceIds` 在公共 `Chat` 类型无落点：本模块存于
  `chat_fork_refs` 侧表，不回读进 `Chat`。
- 公共 `Checkpoint` 类型无 text/refs 字段：正文与引用存内部列，restore
  视图单独返回。
- ChangeChat 的 delete 分支返回 `delete_receipt` 而非 Chat（候选契约的
  DeleteReceipt 在公共类型中暂无对应，结果为内部 `ChangeChatResult`）。
- 动作组合结果视图（`CreateChatResult`、`ReadChatResult` 等）、发送/回执
  端口类型、`ChatAuth` 扩展字段（account/profile/dispose/external_read）
  尚未进入 `handoff::api` / 契约清单；#74 收口后应替换为唯一公共类型。
- 分页游标过期用 `invalid`（契约未定义专用错误码）。
- reconcile 在 accepted 态不重复查询（终态经 `apply_receipt` 推送抵达），
  与模拟器「终态可再查一次」存在一处有意差异。
- **并行账本缺口（#70/#74）**：本模块的 `chat_attempts`/`chat_receipts`/
  `chat_queries`/`chat_impacts` 与执行域既有 `grants`/`attempts`/`receipts`
  是并行账本；`GrantKey` 只有 `(harness_id, model_id, generation)`，缺
  scope/grantId/消息/尝试维度；`spend_grant` 的生产实现与尝试登记/事务
  一致性本模块测不到（测试替身用 RefCell 在事务外改状态）。按约定本模块
  不新增写既有表；统一账本与端口键归 #70/#74。
- 入站冲突与回执来源不匹配的隔离留痕目前是模块内部表/返回值分类，
  契约未定义对应事件类型；如需对外事件由 #74 统一补契约。
- 入站登记未独立建模 `source_run_id` 与尝试的强关联，仅按来源证据字段
  比对与留存。

## 测试

```sh
sh core/src/chat/run_tests.sh
```

脚本备份 `core/src/lib.rs`（mktemp + trap 恢复），临时挂载
`pub mod chat;`，跑 `sh app/cargo.sh test --locked --offline -p records`，
结束逐字节恢复并核对 `git diff --exit-code core/src/lib.rs` 为空。chat
模块 39 个测试（单元 26 + 十情景/A→B→A 13），另与
`tools/api-fixtures/chat/scenarios.py --check` 的十情景计数对照
（ready/unknown/not-sent/revoked/expired/accepted 及 A→B→A 的草稿与
回执归属）。

## #74 集成后状态（2026-12-25 补充，覆盖上文“留给 #74”描述）

- 模块已在 `core/src/lib.rs` 正式注册；19 张 `chat_*` 表已并入 `core/migrations/004.sql`（`user_version=4`），懒建表 `store::init` 保留幂等兼容。`Chat` 改为共享借用 `&Connection`（内部事务用 safe `Transaction::new_unchecked(..., Immediate)`），可在短作用域内与 `&Core` 端口适配器共存，无 E0502；`run_tests.sh` 检测根注册后直接跑测试，不改 `lib.rs`。
- 生产接线在 `crate::compose`：`ChatAuth` 由受信 `SessionPrincipal` 派生（真实 `account_id`/`profile_id`/`dispose`/`external_read`）；`spend_grant` 在调用方 `&Transaction` 写持久预留 `compose_key_reservation` 而不提前烧许可，`ChatExecutionPort` 调 #70 `execution_submit_run` 完成**单次** `dispatch_grant` 核销与 `dispatch_run` 登记（含 `not_sent` 也有 Run 和回执），并用 `compose_attempt_link` 持久关联 chat `requestId ↔ run_id`；跨账本单写由 `crate::ledger` 统一覆盖 `attempts`/`chat_attempts`/`dispatch_run`。
- 非阻塞修复：R1 `need_dispose` 前移到 `change_chat` 去重/重放之前（`archive`/`restore` 不要求 dispose）；R2 `reconcile` 在状态早退和登记 Q 之前核对 `chat_attempts.principal` 与当前 `principal_key`；R3 同 `(request_id, chat_id, source_ref)` 入站冲突重试不重复插入 `chat_inbound_conflicts`。
- 修复 `iso8601` 公历公式混用导致非合法日期字符串的 bug（曾输出如 `2026-03--67`），现输出严格 RFC3339 UTC。`ChatAuth` 扩展字段与动作组合包装仍保留模块本地类型（原因与映射见 `compose/README.md` 与 ADR 0010）。`reconcile` 在 `accepted` 态不重复查询的有意差异保持并在模拟器差异表中记录。
