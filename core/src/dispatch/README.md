# core/src/dispatch · 授权、单写与尝试回执（#70 / P2-I）

## 模块边界

- 稳定约束 核销许可、扣减额度、占用写权、登记尝试和关联请求必须一起提交或回滚。已发但缺回执时保留写权，不自动重发。
- 当前实现 Core 经 `register_attempt` 登记后才调用执行端口。主动核对先查独立读权，重放只读本地，只有已登记的新查询才可按原尝试调用只读端口一次。
- 演化条件 若新增回执来源会改变授权核销或写权释放，先核对定向响应和独立观察的归属，再复验事务回滚与审批未决时的互斥。厂商协议和进程回收仍由相邻模块负责。
- 入口 `reconcile.rs#execution_reconcile_run`
- 反例 `tests/reconcile.rs#reconcile_run_at_most_once_per_q_and_replay`

从 [#97 变化演练](LOCALITY.md) 查审批到期、缺回执的前后对照和 #107 的定向错配复验。写权释放见[存储层说明](store/README.md)。

设计依据 #43（`design/api/domains/execution/README.md`、`contract.json`、
`test_execution.py`、`rehearsal.py`），公共类型复用
`handoff::api::execution` 与 `handoff::api::ApiError`（ADR 0009），不另建
第二套公共类型，不改 `contracts/`。

审批到期从 `approval.rs` 的
`check_pending` 进入，缺回执核对从 `reconcile.rs` 的 `needs_lookup` 进入。
提交路径为 `mod.rs` → `submit.rs`（同一事务借给 `authority.rs`）→
`send.rs`（只接收新登记结果）。公共方法仍在 Core 上。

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
sh app/cargo.sh test --locked --offline -p records --lib reconcile_run_at_most_once_per_q_and_replay
sh app/cargo.sh test --locked --offline -p records --lib dispatch::
```

当前树已注册 Dispatch。也可运行 `sh core/src/dispatch/run_tests.sh --lib dispatch::`。
只用合成数据和模拟端口。文件库探针在独立临时目录中验证重开、第二连接可见性与竞态。

### #156 单次派发与故障复跑

```sh
sh app/cargo.sh test --locked --offline -p records --lib dispatch::tests::concurrent
sh app/cargo.sh test --locked --offline -p records --lib dispatch::tests::faults
sh app/cargo.sh test --locked --offline -p records --lib dispatch::tests::reconnect
```

两个 SQLite 连接竞争同一线程时，只有取得写权的一方核销、发送并释放租约。异线程用通道固定
交错顺序，A 仍在发送时 B 已获受理。定向停止 B 的确认不改变 Run，只有原 B 的
中断回执才记终态。A 仍可答复原审批并完成。测试不启动厂商进程。

| 中断位置 | 模拟方式 | 重开时可核对的事实 |
| --- | --- | --- |
| 登记前 | 临时触发器拒绝 Run 插入 | 核销与额度回滚，发送 0，原请求未登记 |
| 登记后 | 进入 acquire 后中断 | 已核销且保留写权，发送 0，重放不申请 |
| 发送后 | 模拟端口计数后栈展开 | 发送 1，原请求仍未知，新写者被拒绝 |
| 回执入库前 | 临时触发器拒绝回执插入 | 发送 1，回执事务回滚，保留未知和写权 |

中断后停止新派发，按原请求读取本地尝试。确认读许可与原归属后，用新的查询号主动核对。
没有可靠原生轮次关联时，适配器应返回无结果，不能按最近一轮拼接证据。
已有核对仍为 pending 时保持阻塞，不能重放查询或改派。进程强杀、掉电和真实接线另验。
旧执行入口对终态仍有审批的写权过滤见 relay `156-165-terminal-approval-writer`。
旧入口经原线程与接续路由的双向互斥见下文 #237。

## 类型复用与契约缺口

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
  跨账户、跨来源、跨主体或许可主体不符一律拒绝且零外调（F3）。真实披露许可来源由集成方核实。
- `ExecutionScope` 契约没有来源/代次字段。内部表 `dispatch_scope` 额外保存
  `source_id` 与冻结 `generation`，`Run`/`ReceiptObservation` 按此核验。
- `Run.messageId/chatId/sessionId/harnessId/botId/parentRunId/retryOf/deliveryIds`
  由可信的 Chat 桥接或上下文绑定提供，缺少来源时留空。可用 `execution_set_target_version` 接真实目标版本。
  `parentRunId`/`retryOf` 不由任何公开动作接受，由可信缝
  `execution_link_run_origin(child, parent, retryOf)` 在来源已登记后冻结并
  校验同来源/账户/档案、自指与重复绑定；测试不直接改 SQL。
- `RequestExecutionApproval` 没有“缩小范围”字段；预览不可变，缩小范围由调用
  方生成新 scopeId 再申请/批准，旧批准不沿用。
- 主体与 manager 语义（F1）：manager 仅可读与撤回（read/write/revoke），不得
  代他人执行或披露；`StopRun` 与 `ReturnToolResult` 均要求 `caller.actorId`
  等于原 Run/等待 Run 的 `actorId`，跨主体拒绝且零外调零写入。

## 窄端口（不新增派发路径）

- `ExecutionPort`（`port.rs`）：“申请实例（`acquire` 返回 `None` 即可信零
  发送）→ 启动（`ZeroSend` 零发送）→ 发送一次（`send`）→ 释放租约”；以及
  `answer_approval`、`stop`、`return_result`。每次登记只调用一次；不自动
  重试、不重发。本域仅依赖端口。
- `ReconcilePort`：“`supports_reconcile`/`supports_return` 必须纯检查，未
  通过时零查询”；真正外调 `lookup`/`lookup_return` 在核对标识 Q 持久登记
  之后至多一次。`ReconcileToolReturn` 走专用 `lookup_return`，不接受 Run
  回执替代。真实接入另验。
- 除 `SubmitRun` / `StopRun` / `AnswerRunApproval` / `ReturnToolResult` 这些
  独立动作外，本模块没有任何第二条外部发送入口；`Reconcile*` 永不发送。

## 单写、许可与发前持久化

### #237 多窗口接续同一原生线程

两个窗口分别预览接续同一会话，会得到两个不同的路由编号。
[写权检查](writer.rs)在核销许可前，用同一笔 SQLite 写事务读取接续目标，
核对原生键中的来源、账户、档案和线程，以及会话归属、状态和服务代次。
原生线程名和会话编号也按同一归属核对。分叉只引用源会话，不占用其写权。
同名显示标签、窗口和租约都不参与身份判断。归属冲突或已有占用时不扣额度、不申请实例。

已绑定的尝试会保存目标会话编号，出站、核对和回执仍使用原始路由。
[跨账本检查](../ledger.rs)在同一事务内用原生键查找会话。旧入口用原线程提交时，
即使先前的写者使用另一条接续路由，只要仍持有写权就返回 Busy，保留许可，不登记尝试、不申请实例。
反向提交时，SubmitRun 同时传入原生线程和冻结路由，旧入口已持有的线程同样阻止核销。
旧记录可从不可变的接续路由核对。新建后已收到 SessionBound、尚未补记 Run 上下文时，
也按原尝试检查占用。释放沿用 writer_held 和原审批事务，处理重复回执不会释放后来者。
启动后若失去原生写入条件，保留未知并停止发送。

运行 `python3 -EsB tools/git_guard/continuity.py --line W5`。在[双连接测试](tests/session_writer.rs)中，
同一原生线程的两个独立请求只有一个核销和出站。重开后仍有未知尝试或未解决审批时，
另一别名不能接管。用 `sh app/cargo.sh test --locked --offline -p records --lib dispatch::tests::session_writer`
复跑[新旧入口](tests/session_writer/legacy.rs)、独立线程交错出站、旧记录和换代反例。
互斥范围限于同一可信核心数据库中经过跨账本检查的入口，
外部直连和没有可信绑定的任意别名不在保证范围内。

### 登记与发送

- 逻辑写权事实：`dispatch_run.writer_held` + 部分唯一索引
  `dispatch_one_writer(source_id, account_id, profile_id, route_ref)
  WHERE writer_held=1`。同一线程上不同动作也互斥。跨线程按同来源、账户、档案
  查在途同类动作。原始操作 `originId` 或目标 `targetId` 相同、旧范围缺失时仍阻止改派。
  独立消息的来源操作和目标均不同时，两个线程可以并发执行相同的 `send`。
  该索引只覆盖相同路由，别名按上述会话归属核对。装配方应提供稳定的操作、目标和线程引用。材料分支与目录是否重叠仍由材料域核对。
- `unknown` 保留写权，`not_sent` 释放。已受理的 Run 进入终态后，只有原审批全部
  `resolved` 才释放写权。审批解决时释放写权不推进 Run 修订。
- `SubmitRun` 在同一事务内完成：权限/可见性/目标版本/许可（未撤回、未过期、
  未耗、目的 execute）/限额/写者检查 → 条件核销许可 `spent_by=runId` →
  限额扣减 → 登记 `Run=unknown` 与 `RunChanged` → 登记 `requestId` 账本。
  提交成功后才调用端口；事务失败零外调。
- 登记前查路由当前代次，旧代或缺失时拒绝核销和申请。重登记相同代次幂等，禁止倒退。
  取得租约后校验租约号非空及来源、账户、档案、线程、代次与本次申请一致。
- 拿到可信零发送证据（`acquire` 失败、租约错配未启动、`start`/`send` 的 `ZeroSend`、
  `acquire` 后、`start` 前的同事务重查发现撤权/过期/换版/换代/写权丢失）才
  条件更新为 `not_sent`，写入带证据的 `not_sent` 回执并释放写权；已耗许可
  保留，重开同请求仍 `not_sent`，换新 requestId 复用旧许可返回
  `authorization_spent`。
- `start` 返回 `Started` 后、`send` 前再次同事务重查许可/范围/目标版本/
  连接代次/写权（F5）。`Started` 可能已产生效果，不能作为零发送证明；若此
  时失权，绝不外发，保持 `unknown` 并保留写权，不自动重发。
- 已取得的派发租约由 `send.rs` 持有到本次回执提交或回滚，返回、错误和栈展开都释放一次。
  断线或 EOF 不证明终态。未获确证时保持 `unknown`，不自动恢复、重发或换执行方重试。
  本次调用返回后需持续监听的连接归适配器与池装配，进程被强杀时不能依赖析构释放。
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
  observedAt、nativeRunId，F4）；同事件不同内容或与所报 Run 冻结事实冲突时，
  `recorded=false` 且不写回执、事件或修订。
- 定向回执（#107）。`send.rs` 和 `reconcile.rs` 用 `ReceiptObservation::matches_run_id`
  比对本次请求的 Run，错配不入账，不重发。匹配结果和独立观测仍由
  `receipt.rs::apply_observation` 在事务内统一核验。反例见 [定向回执测试](tests/directed.rs)。
- 原生运行标识（#133）。在同一个 Run 内，`receipt.rs::apply_observation` 只接受首次有效的
  `nativeRunId` 或与它完全相同的值。省略字段的旧版回执仍可入账，保留已有标识。
  以后可凭有效证据补入缺失标识。空白或冲突的标识不消耗事件编号，不释放写权。
  见[同一 Run 的错配与补录测试](tests/directed.rs)和[成功接续样例](../compose/tests/chat_flow.rs)。
- 状态机：`unknown → not_sent|accepted|succeeded|failed|interrupted`；
  `accepted → progress（状态不变，修订+1）|succeeded|failed|interrupted`；
  `not_sent` 与终态不可覆盖；已受理不重复受理/回退；`not_sent` 后受理隔离。
- 读视图 `ReadRun` 只读本地，按 requestId/runId/messageId 三选一，无行时统一
  在 `missing` 给出选择器原因（含 messageId），不发外调。

## 审批、停止与工具交还

- `RunApproval` 由可信适配器经 `execution_record_run_approval` 登记，冻结
  路由/代次/范围/期限并去重；`AnswerRunApproval` 先占用路由与请求（状态转
  `unknown`、请求 pending）后调用一次端口；`Resolved` → `resolved`，
  `Unknown` 保留 `unknown`（重放不重答、新请求拒绝），`Rejected` → `invalid`。
  路由拒收后禁止重答，原审批仍未决，写权继续保留。
  新答复前重查原尝试仍受理、持有写权且目标版本未变。答复期间如果对端先解决，
  迟到响应不能覆盖已有决定或重复推进修订。
  已解决/过期/撤权/旧代次/非本人均拒绝且零外调零状态变化。对端解决后由受信适配器
  核实原归属，按本地审批 ID 经 `execution_resolve_approval_externally` 记录。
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

## 与既有 Core 和其他域的边界

- 目标版本优先读 `dispatch_target`，无记录时回退到 `tasks.current_version`。
- 本模块只产生 Run、Receipt 事实和 ToolReturn 引用。报告、交付版本与人工验收仍归交付域。
- 真实厂商协议、账户、进程池、网络、并发多进程与掉电恢复均未验证。未改桌面 IPC、契约、迁移或共享装配。

## #74 集成后接线与补强（2026-12-25 补充）

- 模块以 `pub mod dispatch;` 正式根注册（原 #13 `mod execution;` 保持私有路径与 `Outcome` 导出不变）；17 张 `dispatch_*` 表（15 张原有 + 共享额度池 `dispatch_budget_pool`/`dispatch_scope_pool`）已并入 `core/migrations/004.sql`（含 `dispatch_receipt` 第 12 列 `native_run_id` 与原列序）。
- **单一许可与跨账本写权**：`execution_submit_run` 仍是唯一执行提交权威入口，内部单事务核销 `dispatch_grant`、写 `dispatch_run`/`dispatch_request`；新增 `pub fn execution_spend_grant_in_tx(&self, tx: &Transaction, grant_id, expected_revision, run_id)` 供调用方事务内原子核销（不开第二连接），模块自身提交路径也复用它。`SubmitRun` 写权判定除原有 `writer_by_route`/`writer_by_action` 外，接入 `crate::ledger` 联合检查 #13 `attempts` 与 `chat_attempts` 活写权（chat 内部桥显式排除其自身已提交的那一行 `chat_attempts`）；#13 `Core::dispatch` 与 chat `send_message` 同样调用该联合检查，三账本不再各自为政。`execution` 旧 #13 入口保留兼容但不再能与其他账本双发同一写者。
- **统一读权**：`execution_register_read_grant`/`execution_revoke_read_grant`（及新增按主体全撤 `execution_revoke_read_grants_for_subject`）同事务镜像维护 `dispatch_read_grant` 和 `harness_read_grant`；`ReconcileRun`/`ReconcileToolReturn` 用 `store::read_grant_effective`（有效未撤回未过期行优先，无有效行再回退最新行区分 withdrawn/expired）。
- **安全与非阻塞修复**：`execution_link_run_origin` 补 `retry_of` 同来源/账户/档案校验、已冻结不同 `retry_of` 禁改（同值幂等、`None` 保留原值）与父链/重试链防环；新增 `RunContext` 与 `execution_bind_run_context` 让 `chatId/messageId/sessionId/harnessId/botId/deliveryIds` 从 NULL 一次性绑定（不可二次改绑，不改 Run `state`/`revision`）；`ExecutionPort` 租约由发送路径统一释放，授权复查返回 `Err` 时也释放一次；`manager=true` 在 `decide_grant`/`submit_run` 入口显式拒绝；`execution_set_target_version` 同步更新存在的旧 `tasks.current_version`，`target_version` 回退查询前判断 `tasks` 表是否存在；共享预算池 `execution_set_budget_pool`/`execution_bind_scope_pool` 支持兄弟 scope 共用额度并在同一事务原子扣减（ZeroSend 不退还次数）。
- 内部事务与 receiver 改为共享 `&Connection`/`&self`（事务用 safe `Transaction::new_unchecked`），使适配器可在不借用 `&mut Core` 的情况下以安全 Rust 调用。`RunContext` 绑定与 `RequestExecutionApproval` 去重顺序提示：部分动作前置状态检查早于去重，超时重试应先重读状态（见 `compose/README.md`）。

## #74 集成后核对与读权/桥接补充（R1）

- `execution_reconcile_run` 读许可选权改用 `store::read_grant_effective`（与 `execution_reconcile_tool_return` 及 harness `grant_effective` 一致），已撤回长 TTL 旧行不再遮蔽有效新许可；按主体撤读权后核对返回 `authorization_withdrawn` 且 `ReconcilePort.lookup` 0 次。
- chat 桥接提交 `execution_submit_run_for_chat` 在登记 `dispatch_run` 与核销 `dispatch_grant` 的同一事务内写入 `chat_id/message_id/harness_id` 并插入 `compose_attempt_link`：已有不同 `run_id` 返回 `request_mismatch` 整体回滚，link 写入 SQL 失败同样整笔回滚（许可 `spent_by` 不变、0 Run、0 外调），不再提交后补写或失败静默返回 `Sent`。
