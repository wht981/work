# core/src/chat — 对话、消息、草稿与接续（Issue #66）

## 模块边界

- 稳定约束 草稿和接续位置归 Chat，消息提交复用既有写权，环境切换不改变原尝试。
- 当前实现 草稿在保存前核对版本。目录限当前目标和代次，原生回复沿原发送的冻结路由登记。
- 演化条件 如保存或恢复分别解释草稿版本，比较两处失败路径，优先统一版本判断。
- 入口 `actions.rs#open_draft`
- 反例 `tests.rs#draft_id_stable_and_required_for_save`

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
本地类型由 #74 接线，公共契约保持不变。

## 结构

- `mod.rs` — `Chat` 结构、窄端口 trait、共享类型与工具函数。
- `store.rs` — `chat_` 前缀表的幂等 DDL、行映射、requestId 账本、事件、
  分页游标。
- [对话动作](actions/README.md)围绕草稿、目标、消息、生命周期和读取划分。打开草稿和结果类型保留在 `actions.rs`。
- [发送与回执](send/README.md)从 `send.rs` 进入。见 [#112 两类变更实测](LOCALITY.md)及 [反例](locality_tests.rs)。
- `tests.rs` / `scenario_tests.rs` — 单元测试与十情景/A→B→A 对照。
- `run_tests.sh` — 独立可复跑测试入口（见下）。

## 窄端口（不实现第二套派发）

- `ChatHarnessPort`：路由快照、许可查询与预留（生产接线在尝试登记事务内预留，实际核销归派发域）、时钟、在线性、实时读取、材料状态。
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
- **入站登记**按 Chat、原路由和来源事件去重。两条已核实路由可有同号事件。
  缺少路由时仍按原来的 Chat 和来源事件比对，不能借新增路由重写旧记录。
  同事件同内容返回已存消息，异内容拒绝并在 `chat_inbound_conflicts` 留痕。
  归档 Chat 拒绝新登记。
- **只读视图的派生行**：ReadChat 的 targets 候选、impact 预览与分页游标
  会在本地写入短生命周期的派生行（`chat_targets`/`chat_impacts`/
  `chat_cursors`）以支持后续引用与分页；不产生业务事实、不登记 ChatChanged
  事件、不调用外部端口。ReadChat 仍为零外调本地读取。

## 对话固定 Bot 版本（#247）

1. 在 `read_chat` 的 `targets` 视图传入同一对话的路由、非空 Bot ID 和正整数版本。
   预览不会改变选择。重开用 [selected_target](actions/targets.rs) 读取本地固定版本。
   即便配置已更新或环境离线，也不跟随最新配置。
2. 主动选用或升级时，向 `select_chat_target` 提交完整候选 ID 和当前对话修订。
   切回普通对话使用不带 Bot 两字段的候选，清空目标则省略候选 ID。
   `save_message` 不接受绕过这一步的 Bot 变化。选择不改动已有消息、草稿或在途运行。
3. 进入和离开 Bot 都须按新选择序号重新核实目录。[目录](catalog.rs) 记录切换时的
   消息序号和目标身份。旧消息即使被纠正到新目标也不能直接发送。没有披露确认时，
   使用过 Bot 的对话仅向新目标发送新原话，线程键取当前路由 ID。清空、重选或切回普通对话都不允许转交引用或旧线程别名。
4. 仅 Bot 尝试在既有 `chat_attempts.frozen` 顶层附加 `targetId`、`botId`、
   `botConfigVersion`。原请求重放仍只读原尝试。旧目录缺少 Bot 绑定时须重选。
   选择不授予执行权，配置可用性、全新路由和许可由组合发送入口复核。
   不可用时停止新发送，保留本地历史和草稿。

从仓库根执行 `python3 -EsB tools/git_guard/bot_project.py --line B3`。
[正反例](bot_selection_tests.rs) 用临时库和合成端口检查换版、重开、单写及披露边界。

## 同一环境切换模型（#213）

首次从 `ReadChat/targets` 得到候选，用 `select_chat_target` 选择并接纳目录。后续在
同一 Chat 预览新路由，向 [switch_model](actions/targets.rs) 传入 `SelectChatTarget`。
它沿用原选择事务，要求已有环境依据，拒绝跨环境、换来源、切号、换档案和涉及 Bot
的切换。它只更改下一条的目标，保留原尝试、草稿、接续点和消息，未取得新目录时不发。

- 可信装配方核实当前 Harness 能力，再用返回的 **Chat 选择序号** 调用
  `observe_catalog`。目录的路由、连接代次、修订、有效期和模型列表来自该次核实。
  每次切换都取新序号。重开后重读并复核，过期或下架时保留选择，不代选。
- [目录缓存](catalog.rs)在原 `chat_catalog.model_ids` JSON 中存模型列表及来源身份。
  换模型时先写未就绪行，记下当时最后一条消息的序号。即使切回同一目标引用，
  旧消息也不能以新请求号再次出站。已登记请求仍按原主体和参数重放。
  旧版仅有名称数组的缓存不能发送，须取得更高修订或重新选择。表和公共契约不变。
- 新消息用 `save_message` 绑定当前目标。组合样例中 `chat.send` 用 SessionRoute ID
  作为线程和路由引用，用消息 ID、十进制修订及 `ID@修订` 作为目标和内容引用。
  [真实 Core 离线对照](../../tests/chat_model_switch.rs)在合成执行端口记录每次申请、
  启动、发出和释放，按出站路由回查模型。该样例只提供本轮合成内容，不搬运历史。
- [反例](model_switch_tests.rs)覆盖旧 A 迟到、同号错主体回执、同路由身份变化和登记失败。
  复跑 `python3 -EsB tools/git_guard/conversation.py --line V2`。V1 实时能力复核和
  V3 许可到账本的组合须按各自候选另验。异常时停新发送，保留草稿，按原尝试核对。

## 环境切换与迟到回执

- 每次 SelectChatTarget 选择序号单调递增（含切回 A：A1→B2→A3）。
- 清空已选 Bot 时，Chat 在同一事务内为新序号记录历史仅留本地的限制。
  旧库没有目录或缺少该标记时也按已选目标判断。清空记录不能作为可发送的目录。
- 升级前已清空或已选普通目标时，改选及发送还会核对同一对话中关联 Bot 的
  消息、原始保存回执或成功的选择回执。只预览过候选、其他对话选过 Bot 均不算本对话选用。
- 用过 Bot 且旧目录没有切换时的消息序号时，须有唯一匹配的选择和保存回执，
  确认原消息属于当前目标，且保存时的对话修订晚于当前选择。回执缺失或冲突时
  阻止发送。重选后仅发送新原话。[旧库回归](bot_selection_tests/legacy.rs)覆盖同路由改指和重选。
- 预览、选择、目录、发送和主动核对都校验路由快照中的 Chat 与 routeId。
  [目录接纳](actions/targets.rs)在同一事务中复核当前选择、目标路由和连接代次，
  只比较同一代次内的修订。错路由、错代次、过期或不完整的响应不能替换可用目录。
  换代后可从较小修订开始，必须重新取得许可。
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

## 持久化说明

复用同一 Core SQLite 连接，不新建库文件；`store::init` 在模块初始化事务
内幂等建表（全部 `chat_` 前缀，含 `chat_ids` 计数器、`chat_requests`
requestId 账本含 principal、`chat_attempts` 含 principal、`chat_events`
事件、`chat_inbound_conflicts` 入站冲突留痕、`chat_tombstones` 删除墓碑）。
已有编号迁移与组合测试。#112 沿用表结构和序列化格式。

## 接线与本域验证边界

- CreateChat 的 `referenceIds` 在公共 `Chat` 类型无落点：本模块存于
  `chat_fork_refs` 侧表，不回读进 `Chat`。
- 公共 `Checkpoint` 类型无 text/refs 字段：正文与引用存内部列，restore
  视图单独返回。
- ChangeChat 的 delete 分支返回 `delete_receipt` 而非 Chat（候选契约的
  DeleteReceipt 在公共类型中暂无对应，结果为内部 `ChangeChatResult`）。
- 动作组合结果视图（`CreateChatResult`、`ReadChatResult` 等）、发送/回执
  端口类型、`ChatAuth` 扩展字段（account/profile/dispose/external_read）
  仍由本地适配层承接，见 ADR 0010。
- 分页游标过期用 `invalid`（契约未定义专用错误码）。
- reconcile 在 accepted 态不重复查询（终态经 `apply_receipt` 推送抵达），
  与模拟器「终态可再查一次」存在一处有意差异。
- `chat_attempts` 保存冻结请求，`compose_attempt_link` 关联 Run。实际许可和 Run 以派发账本为准。MockHarness 用 RefCell 模拟许可，跨账本一致性要另跑 `compose::`。
- 入站冲突与回执来源不匹配的隔离留痕目前是模块内部表/返回值分类，
  契约未定义对应事件类型；如需对外事件由 #74 统一补契约。

### #155 普通对话的原请求与回复

1. 选择 Session 时使用 Harness 的路由引用，普通对话可以不指定 Bot。同一次提交
   重放原保存请求和发送请求，换正文或换消息沿用原键均拒绝。
2. [域内入站接口](send/inbound.rs) `register_inbound_with_origin` 接收受信装配层提供的
   `Some((原 Chat 请求号, &Run))`。D1 须用 `compose_attempt_link` 核实该请求、派发请求及
   B2 Run 的对应关系，并核实 A6 来源、账号、档案、Session 和事件归属。不能从原生线程号、
   当前选择或相似正文倒推。Chat 复核主体、Run 引用、原消息、环境和未发状态，
   用冻结路由保存回复。登记回复不改变运行状态或写权。
3. 无本地 Run 的原生历史仍可经 `register_inbound` 只带来源登记，路由留空。
   直接声明原生回复属于某个 Work Run 而缺少受信关联时，拒绝新登记。
   消息详情传入 Chat 时必须与消息归属相同。原生回复不能作为用户原话直接发送。
4. [离线用例](lifecycle_tests.rs)用合成 Run 和路由验证 Kimi → Codex → Kimi 及 SQLite 重开。
   跨域关联的实际读取由 D1 接线，组合验收由 D2 执行。本域不写 Run、不推断终态。
   回退时冻结新发送，保留历史消息与未决尝试，只读核对原请求。

在仓库根目录复跑 `sh app/cargo.sh test --locked --offline -p records --lib chat::lifecycle_tests::`。

## 测试

```sh
sh core/src/chat/run_tests.sh --lib chat::
```

当前模块已在核心注册。脚本直接执行测试，不修改 lib.rs。仅未注册的历史树使用临时副本。
同时对照 `tools/api-fixtures/chat/scenarios.py --check` 的十个情景。

## #74 集成后状态（2026-12-25）

- 模块已在 `core/src/lib.rs` 正式注册；19 张 `chat_*` 表已并入 `core/migrations/004.sql`（`user_version=4`），懒建表 `store::init` 保留幂等兼容。`Chat` 改为共享借用 `&Connection`（内部事务用 safe `Transaction::new_unchecked(..., Immediate)`），可在短作用域内与 `&Core` 端口适配器共存，无 E0502；`run_tests.sh` 检测根注册后直接跑测试，不改 `lib.rs`。
- 生产接线在 `crate::compose`：`ChatAuth` 由受信 `SessionPrincipal` 派生（真实 `account_id`/`profile_id`/`dispose`/`external_read`）；`spend_grant` 在调用方 `&Transaction` 写持久预留 `compose_key_reservation` 而不提前烧许可，`ChatExecutionPort` 调 #70 `execution_submit_run` 完成**单次** `dispatch_grant` 核销与 `dispatch_run` 登记（含 `not_sent` 也有 Run 和回执），并用 `compose_attempt_link` 持久关联 chat `requestId ↔ run_id`；跨账本单写由 `crate::ledger` 统一覆盖 `attempts`/`chat_attempts`/`dispatch_run`。
- 非阻塞修复：R1 `need_dispose` 前移到 `change_chat` 去重/重放之前（`archive`/`restore` 不要求 dispose）；R2 `reconcile` 在状态早退和登记 Q 之前核对 `chat_attempts.principal` 与当前 `principal_key`；R3 同 `(request_id, chat_id, source_ref)` 入站冲突重试不重复插入 `chat_inbound_conflicts`。
- 修复 `iso8601` 公历公式混用导致非合法日期字符串的 bug（曾输出如 `2026-03--67`），现输出严格 RFC3339 UTC。`ChatAuth` 扩展字段与动作组合包装仍保留模块本地类型（原因与映射见 `compose/README.md` 与 ADR 0010）。`reconcile` 在 `accepted` 态不重复查询的有意差异保持并在模拟器差异表中记录。
