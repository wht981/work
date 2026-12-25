# core/src/dispatch · 授权、单写与尝试回执（#70 / P2-I）

设计依据 #43（`design/api/domains/execution/README.md`、`contract.json`、
`test_execution.py`、`rehearsal.py`），公共类型复用
`handoff::api::execution` 与 `handoff::api::ApiError`（ADR 0009），不另建
第二套公共类型，不改 `contracts/`。

## 覆盖

实现 `contract.json` 全部 11 个动作与 6 类事件（事件存于 `dispatch_event`，
`execution_events()` 供 #73 投影）：

- `ReadRun`（read）、`ReadExecutionScope`（read）
- `RequestExecutionApproval`（write）、`DecideExecutionGrant`（approve）、
  `RevokeExecutionGrant`（write）
- `SubmitRun`（dispatch/execute）、`ReconcileRun`（query/external_read）
- `AnswerRunApproval`（approve）
- `StopRun`（dispatch/execute）、`ReturnToolResult`（disclose/disclose）
- `ReconcileToolReturn`（query/external_read）
- 事件：`RunChanged`、`ReceiptRecorded`、`ExecutionGrantChanged`、
  `RunApprovalChanged`、`RunStopChanged`、`ToolReturnChanged`

对象：`Run`、`Receipt`、`ExecutionScope`、`ExecutionGrant`、
`RunApproval`、`RunStop`、`ToolReturn`。

## 运行测试

```sh
sh core/src/dispatch/run_tests.sh
```

脚本备份 `core/src/lib.rs`（`mktemp` + `trap` 恢复，开头非干净则拒绝，
避免重复挂载），临时追加 `pub mod dispatch;` 后执行
`sh app/cargo.sh test --locked --offline -p records`，打印真实测试函数数并
以测试退出码退出。31 个本模块测试、57 个 `records` 库测试及既有
`interruption` 测试全部通过。测试只用合成数据与纯模拟端口，不读取真实
账户、模型或子进程；F5/M4 用文件数据库第二连接在回调中注入竞态与可见性探针。

## 类型复用与契约缺口（交 #74）

- 输入/输出中的公共对象、动作输入和事件全部复用 `handoff::api::execution`；
  模块内结果视图（`SubmitView`、`ReconcileView`、`ScopeView` 等）与内部
  端口请求是接线适配结构，不是第二套公共契约。
- `DecideExecutionGrant.decision` / `AnswerRunApproval.decision` 的取值在
  契约中是自由 string；本模块固定为 `allow` / `deny`（`DECISION_ALLOW`、
  `DECISION_DENY`）。
- `Receipt.kind` 固定为 `not_sent` / `accepted` / `progress` /
  `succeeded` / `failed` / `interrupted`（`KIND_*`）。
- `ExecutionScope.action` 是冻结目的标签；`ExecutionGrant.permission` 只含
  一个目的：`action` 为 `disclose`/`approve`/`read`/`write`/`external_read`
  时按同名权限签发，其余动作标签都签发 `execute`。`SubmitRun` 要求许可目的
  为 `execute`；`ReturnToolResult` 要求存在绑定复核 Run 与版本的有效
  `disclose` 许可（见下）。
- `ReturnToolResult` 的契约输入没有 scopeId/grantId。本模块以“存在一条
  `permission=disclose`、未撤回、未过期、其范围 `targetId=reviewRunId`、
  `targetVersion=version`，且范围与批准主体（source/account/profile/actor
  与 `authorityId`）均与等待 Run 主体一致”的许可作为精确披露依据；跨档案、
  跨账户、跨来源、跨主体或许可主体不符一律拒绝且零外调（F3）。#74 需把真实
  披露许可来源（#47/#66）接到该冻结范围语义。
- `ExecutionScope` 契约没有来源/代次字段。内部表 `dispatch_scope` 额外保存
  `source_id` 与冻结 `generation`，`Run`/`ReceiptObservation` 按此核验。
- `Run.messageId/chatId/sessionId/harnessId/botId/parentRunId/retryOf/deliveryIds`
  在冻结范围与纯合成路径中暂无来源字段，当前留空；#74 接线时由 #66/#69/#71
  的可信上下文补入，并可用 `execution_set_target_version` 接真实目标版本。
  `parentRunId`/`retryOf` 不由任何公开动作接受，由可信缝
  `execution_link_run_origin(child, parent, retryOf)` 在来源已登记后冻结并
  校验同来源/账户/档案、自指与重复绑定；测试不直接改 SQL。
- `RequestExecutionApproval` 没有“缩小范围”字段；预览不可变，缩小范围由调用
  方生成新 scopeId 再申请/批准，旧批准不沿用；该入口留 #74 与 #66 接线。
- 主体与 manager 语义（F1）：manager 仅可读与撤回（read/write/revoke），不得
  代他人执行或披露；`StopRun` 与 `ReturnToolResult` 均要求 `caller.actorId`
  等于原 Run/等待 Run 的 `actorId`，跨主体拒绝且零外调零写入。

## 窄端口（不新增派发路径）

- `ExecutionPort`（`port.rs`）：“申请实例（`acquire` 返回 `None` 即可信零
  发送）→ 启动（`ZeroSend` 零发送）→ 发送一次（`send`）→ 释放租约”；以及
  `answer_approval`、`stop`、`return_result`。每次登记只调用一次；不自动
  重试、不重发。端口实现由 #16/#26 在 #74 装配。
- `ReconcilePort`：“`supports_reconcile`/`supports_return` 必须纯检查，未
  通过时零查询”；真正外调 `lookup`/`lookup_return` 在核对标识 Q 持久登记
  之后至多一次。`ReconcileToolReturn` 走专用 `lookup_return`，不接受 Run
  回执替代。端口实现由 #16 提供。
- 除 `SubmitRun` / `StopRun` / `AnswerRunApproval` / `ReturnToolResult` 这些
  独立动作外，本模块没有任何第二条外部发送入口；`Reconcile*` 永不发送。

## 单写、许可与发前持久化

- 逻辑写权事实：`dispatch_run.writer_held` + 部分唯一索引
  `dispatch_one_writer(source_id, account_id, profile_id, route_ref)
  WHERE writer_held=1`，并另查同 `(source, account, profile, action)` 是否
  有在途写者（同动作跨路由也互斥，不同动作不同路由可并行）。
- `unknown` 保留写权；`not_sent` 释放；终态仅当没有 `pending`/`unknown`
  审批时释放（未决审批栅栏），审批解决/外部解决后再释放（不推进 Run 修订）。
- `SubmitRun` 在同一事务内完成：权限/可见性/目标版本/许可（未撤回、未过期、
  未耗、目的 execute）/限额/写者检查 → 条件核销许可 `spent_by=runId` →
  限额扣减 → 登记 `Run=unknown` 与 `RunChanged` → 登记 `requestId` 账本。
  提交成功后才调用端口；事务失败零外调。
- 拿到可信零发送证据（`acquire` 失败、`start`/`send` 的 `ZeroSend`、
  `acquire` 后、`start` 前的同事务重查发现撤权/过期/换版/换代/写权丢失）才
  条件更新为 `not_sent`，写入带证据的 `not_sent` 回执并释放写权；已耗许可
  保留，重开同请求仍 `not_sent`，换新 requestId 复用旧许可返回
  `authorization_spent`。
- `start` 返回 `Started` 后、`send` 前再次同事务重查许可/范围/目标版本/
  连接代次/写权（F5）。`Started` 可能已产生效果，不能作为零发送证明；若此
  时失权，绝不外发，保持 `unknown` 并保留写权，不自动重发。
- 其余结果不明一律保持 `unknown`，绝不自动恢复/重发/换执行方重试。
- 核对 Q：先持久登记 `pending`（提交后崩溃可能查 0 次），再至多查一次；
  同号重放只读本地；同号异参/跨主体冲突；权限（本地 read、可见性、独立
  有效读权、Run 许可未撤回）均先于去重缓存检查；撤权/过期/缺无副作用路径/
  归属或代次不明/目标版本漂移均零查询且不延长发送权；已受理/终态不重复查；
  并发同 Run 存在 pending Q 时拒绝合并。撤权后同号重放不返回旧结果。

## 回执与来源

- `dispatch_receipt` 以 `(source, account, profile, native_object, event_id)`
  去重，并保存 `native_run_id`。入账前核验：Run 存在；source/account/
  profile/route/generation/targetVersion 与冻结值一致；eventId/evidenceId/
  nativeObjectId 非空；observedAt 为合法时间戳；kind 合法；若携带
  `runRevision` 必须等于当前 Run 修订（旧/未来修订拒绝）。
- 同事件同内容忽略（内容比较含 runId、targetVersion、kind、evidenceId、
  observedAt、nativeRunId，F4）；同事件不同内容或归属冲突隔离；错配一律
  `recorded=false` 且零写入（记录/事件/修订不变），拒绝原因区分重复与冲突。
- 状态机：`unknown → not_sent|accepted|succeeded|failed|interrupted`；
  `accepted → progress（状态不变，修订+1）|succeeded|failed|interrupted`；
  `not_sent` 与终态不可覆盖；已受理不重复受理/回退；`not_sent` 后受理隔离。
- 读视图 `ReadRun` 只读本地，按 requestId/runId/messageId 三选一，无行时统一
  在 `missing` 给出选择器原因（含 messageId），不发外调。

## 审批、停止与工具交还

- `RunApproval` 由可信适配器经 `execution_record_run_approval` 登记，冻结
  路由/代次/范围/期限并去重；`AnswerRunApproval` 先占用路由与请求（状态转
  `unknown`、请求 pending）后调用一次端口；`Resolved` → `resolved`，
  `Unknown` 保留 `unknown`（重放不重答、新请求拒绝），`Rejected` → `invalid`；
  已解决/过期/撤权/旧代次/非本人均拒绝且零外调零状态变化。对端先解决经
  `execution_resolve_approval_externally` 记录。
- `StopRun` 只对已受理且连接代次当前的目标定向停止；先登记 `requested` 再
  至多一次端口；确认/拒绝/失联分别记 `confirmed`/`rejected`/`unknown`；
  不改变 Run 状态与写权，重复/新号不再发送。
- `ReturnToolResult` 要求调用者即原等待 Run 的 actor（manager 不得代披露）、
  原等待 Run 仍 `accepted`、原工具调用（`execution_record_waiting_call`）归属
  一致、连接代次当前、复核 Run 已 `succeeded` 且为其子运行、版本与同主体
  披露许可匹配；按 callId 占用唯一交还位，先记 `unknown` 再至多一次发送；
  收到 `Received` 时在事务内重读，仅当仍为 `unknown` 才以 `current.revision+1`
  更新为 `received` 并发事件（F6，避免并发更新重复记账）；只有完整匹配的
  `ReturnProof` 才改 `received` 并推进修订；`unknown` 不补送、换报告/版本/
  新号均拒绝。
  `ReconcileToolReturn` 仅按 returnId 走专用只读路径，完全匹配的证明才改
  `received`，不改 Run/写权、不恢复交还资格、不补送。

## 与既有 Core / 其他域的接线（交 #74）

- 存储：`init` 即 `store::ensure(&Connection)`，幂等 DDL，所有表以
  `dispatch_` 前缀，使用 Core 同一 SQLite 连接/事务，不新开数据库或连接，
  不 bump `PRAGMA user_version`，不改 `core/migrations/`。#74 应把这些表
  并入编号迁移（建议新 004.sql）。
- 与 #13 `core/src/execution.rs`：本模块是 #13 唯一派发入口之上的新授权/
  代次/尝试/回执规则实现，不新增第二套外部发送路径。当前 #13 的
  `grants`/`attempts`/`receipts` 表与 `Outcome` 模拟入口仍保留未接线；
  #74 应让桌面/应用经本模块（或把 #13 入口委托到本模块）并统一单写事实，
  不要同时运行两套许可/写账本。
- 单写账本缺口（合并 origin/main 后核对）：#66 chat 的
  `chat_attempts`/`chat_receipts`/`chat_queries`/`chat_impacts` 与 `GrantKey`
  `(harness_id, model_id, generation)` 仍是并行账本，缺 scope/grantId/消息/
  尝试维度；必须改用本模块的 `dispatch_one_writer` 与统一 grant/attempt/
  receipt 事实（或删除其独立放行路径），不得让 chat 与 dispatch 各自放行
  同一线程/动作；#69 harness 的 `harness_writer` 也应并入同一写权判断。
- 许可维度缺口：harness 用 `(source, account, profile)` 读权 + 自己的
  `harness_read_grant`；本模块另设 `dispatch_read_grant` 与
  `dispatch_generation`；#66 chat 的 `spend_grant` 仍是测试端口替身且未接
  生产实现。#74 应统一读权/代次/核销来源（例如由 harness 的代次事件推进
  `execution_advance_route_generation`，由本模块统一核销尝试），避免两套
  代次与许可判断。
- 目标版本：当前 `dispatch_target` 为空时回退读取既有 `tasks.current_version`
  （#13 事实）；#66 消息修订、#68 材料版本、#47 交付版本应通过
  `execution_set_target_version` 写入。
- #72 delivery：本模块只产生 `Run`/`Receipt` 事实和 `ToolReturn` 引用；
  交付版本、报告与验收仍归 #72，迟到回执仅按 Run/版本入账，不改人工决定。

## 未测边界

- 真实厂商协议/进程池/账户/并发多进程/磁盘掉电未验证；仅合成端口。
- 申请/启动期间异步撤销/过期/换代/换版由文件数据库第二连接在端口回调中
  注入验证（F5），核对 Q 先落 pending 也由第二连接在 lookup 回调验证（M4）；
  未覆盖多进程并发写与真实网络，SQLite 串行事务边界仍由单连接/文件锁假设。
- 回执 `dispatch_receipt` 新增内部列 `native_run_id` 用于 F4 内容比较；
  #74 并入编号迁移时需带上该列。
- 未接产品入口、未生成桌面 IPC/能力协商；#74 需补接线与旧端兼容回归。
- 契约缺口（action/decision/kind 枚举、ReturnToolResult 无 scopeId、
  ExecutionScope 无 source/generation、真实目标版本来源）留待 #74 与设计
  补齐，本模块未改 `contracts/` 或 `design/`。

## #74 集成后接线与补强（2026-12-25 补充）

- 模块以 `pub mod dispatch;` 正式根注册（原 #13 `mod execution;` 保持私有路径与 `Outcome` 导出不变）；17 张 `dispatch_*` 表（15 张原有 + 共享额度池 `dispatch_budget_pool`/`dispatch_scope_pool`）已并入 `core/migrations/004.sql`（含 `dispatch_receipt` 第 12 列 `native_run_id` 与原列序）。
- **单一许可与跨账本写权**：`execution_submit_run` 仍是唯一执行提交权威入口，内部单事务核销 `dispatch_grant`、写 `dispatch_run`/`dispatch_request`；新增 `pub fn execution_spend_grant_in_tx(&self, tx: &Transaction, grant_id, expected_revision, run_id)` 供调用方事务内原子核销（不开第二连接），模块自身提交路径也复用它。`SubmitRun` 写权判定除原有 `writer_by_route`/`writer_by_action` 外，接入 `crate::ledger` 联合检查 #13 `attempts` 与 `chat_attempts` 活写权（chat 内部桥显式排除其自身已提交的那一行 `chat_attempts`）；#13 `Core::dispatch` 与 chat `send_message` 同样调用该联合检查，三账本不再各自为政。`execution` 旧 #13 入口保留兼容但不再能与其他账本双发同一写者。
- **统一读权**：`execution_register_read_grant`/`execution_revoke_read_grant`（及新增按主体全撤 `execution_revoke_read_grants_for_subject`）同事务镜像维护 `dispatch_read_grant` 和 `harness_read_grant`；`ReconcileRun`/`ReconcileToolReturn` 用 `store::read_grant_effective`（有效未撤回未过期行优先，无有效行再回退最新行区分 withdrawn/expired）。
- **安全与非阻塞修复**：`execution_link_run_origin` 补 `retry_of` 同来源/账户/档案校验、已冻结不同 `retry_of` 禁改（同值幂等、`None` 保留原值）与父链/重试链防环；新增 `RunContext` 与 `execution_bind_run_context` 让 `chatId/messageId/sessionId/harnessId/botId/deliveryIds` 从 NULL 一次性绑定（不可二次改绑，不改 Run `state`/`revision`）；`ExecutionPort` 租约在闭包后统一释放，authority check 返回 `Err` 时租约也必释放一次；`manager=true` 在 `decide_grant`/`submit_run` 入口显式拒绝；`execution_set_target_version` 同步更新存在的旧 `tasks.current_version`，`target_version` 回退查询前判断 `tasks` 表是否存在；共享预算池 `execution_set_budget_pool`/`execution_bind_scope_pool` 支持兄弟 scope 共用额度并在同一事务原子扣减（ZeroSend 不退还次数）。
- 内部事务与 receiver 改为共享 `&Connection`/`&self`（事务用 safe `Transaction::new_unchecked`），使适配器可在不借用 `&mut Core` 的情况下以安全 Rust 调用。`RunContext` 绑定与 `RequestExecutionApproval` 去重顺序提示：部分动作前置状态检查早于去重，超时重试应先重读状态（见 `compose/README.md`）。

## #74 集成后核对与读权/桥接补充（R1）

- `execution_reconcile_run` 读许可选权改用 `store::read_grant_effective`（与 `execution_reconcile_tool_return` 及 harness `grant_effective` 一致），已撤回长 TTL 旧行不再遮蔽有效新许可；按主体撤读权后核对返回 `authorization_withdrawn` 且 `ReconcilePort.lookup` 0 次。
- chat 桥接提交 `execution_submit_run_for_chat` 在登记 `dispatch_run` 与核销 `dispatch_grant` 的同一事务内写入 `chat_id/message_id/harness_id` 并插入 `compose_attempt_link`：已有不同 `run_id` 返回 `request_mismatch` 整体回滚，link 写入 SQL 失败同样整笔回滚（许可 `spent_by` 不变、0 Run、0 外调），不再提交后补写或失败静默返回 `Sent`。
