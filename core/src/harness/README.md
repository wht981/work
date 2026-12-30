# core/src/harness — Harness 能力协商与 Session 路由（#69）

## 模块边界

- 稳定约束 环境路由必须匹配当前 Chat 选择、账号档案、目录、代次和位置，本域不授予执行权限，也不管理服务进程。
- 当前实现 catalog.rs 核验当前选择和目录，mod.rs 核验目标和位置。discovery.rs 组合宿主证据，selection.rs 在原路由事务中核对普通对话选择，mode.rs 判断宿主能力。claim.rs 裁决绑定，mod.rs 持有写事务。
- 演化条件 若客户端开始返回不同的逐模型能力，先以同名模型和缺证据反例核实可信来源。跨模块类型和授权装配交集成方。
- 入口 `mod.rs#harness_resolve_target`
- 反例 `tests.rs#resolve_rejects_old_generation_and_location_drift`

## 从改动找入口

| 想改的规则 | 负责处 | 应保持的边界 |
| --- | --- | --- |
| 客户端与可用模型 | [discovery.rs](discovery.rs) 对照宿主核实的安装、身份与单模型动作，[catalog.rs](catalog.rs) 检查当前选择和快照 | [read.rs](read.rs) 仅展示已获读权的本地记录。执行授权、派发和进程仍由原模块负责 |
| 新建、恢复、分叉 | [mode.rs](mode.rs) 校验请求形态、来源、许可和独立性 | [route.rs](route.rs) 仍核验范围、代次、完整目录及模型。模型缺失时只给可选动作，不落路由 |
| 原生线程绑定 | [claim.rs](claim.rs) 区分新绑定、已绑定重放、归属冲突和可纠正错误 | [mod.rs](mod.rs) 的 `harness_bind_session` 独占事务。撞键仅隔离新意图，证据不足不消费意图。重放须通过[持久证据核对](store/sessions.rs)。同一 Run 的来源与截止点仍无法唯一确定原绑定时拒绝重放，保留原行。见[重放反例](tests/bound_replay.rs)与[历史演练](LOCALITY.md) |
| 会话状态和环境切换 | [session.rs](session.rs) 记录意图、可用性和写入者，[environments.rs](environments.rs) 更新选择、代次与读许可 | 不改写已有尝试。只读视图由 [read.rs](read.rs) 构造，路由解析只接受冻结目标 |
| 读取外部状态 | [refresh.rs](refresh.rs) 校验与合并目录，[inspection.rs](inspection.rs) 控制查看与订阅，[subscriptions.rs](subscriptions.rs) 停止与回收 | [access.rs](access.rs) 核对读权和截止时刻，[journal.rs](journal.rs) 先登记再外读，未知不重发 |
| 持久化 | [store.rs](store.rs) 保留表、序号和事件。store/ 下 registry 管环境与目录，sessions 管意图与路由，grants 管许可，reads 管去重与订阅 | SQL 使用调用者的连接或事务。独立适配只经过 [port.rs](port.rs)，不启动执行器 |

## 离线发现与故障恢复（#154）

1. 可信宿主先登记脱敏标签和不透明的来源、账号、档案引用。安装位置必须由宿主核实真实目标，按来源与允许的绝对可执行文件路径精确匹配。客户端或协议版本变化使旧选择失效，单纯改名保留代次。换账号另行登记，显式选择后才刷新。原始凭据、路径、登录输出和客户端原文不进入发现记录。引用格式检查无法鉴别伪装成普通 ID 的秘密，适配器必须只交引用。
2. 用 `harness_read` 查询同一 Chat 选过的档案。无需先绑定 Session。同名模型按环境与范围分别返回，修订号只在一个范围内排序。失联保留标时快照，撤回读权后该主体不可见。旧 Session 仍绑定原归属。旧选择的订阅在交付前停止，版本更新时保留待释放句柄，下一次带端口的 sweep 释放一次。
3. `harness_discover` 是核心内的本地读视图。传入当前 `ScopeSnapshot`、按来源限定的安装清单和宿主最新 `ClientObservation`。缺读权拒绝查询。安装、认证、可读、可执行分别判断。时钟、代次、账号档案、版本或可信路径不符时不推断身份。没有经过核实的 `ModelObservation` 时不返回动作。单模型证据须指向完整且未过期的目录 ID 和修订，动作再与目录、宿主能力取交集。目录的两个索引不能推导任意模型与动作的组合。
4. 执行状态仅供展示。可信装配方按次提供已核实的 `ExecutionScope`、`ExecutionGrant` 对。离线样例使用 `execute-chat`，`route_ref` 指向本次预览的 SessionRoute。检查原授权、当前模型和模式的独立证据，未提供、过期、撤回或已耗用都不可执行。授权核销、预算和实际发出仍归 dispatch。旧 `harness_resolve_target` 没有时钟入参，仅核路由结构和当前归属，不能代替动作前复核。
5. 刷新回写时再核选择、代次、读权与最新请求。离线、未完成或无效响应均不使旧缓存可执行。格式错误页不覆盖上次有效快照，保留纯本地预览。用新的请求号显式刷新，换选择或版本后重新预览并另取授权。未接线时停用发现入口，回退到有时间标记的本地记录与显式选择。未新增表、迁移或桌面契约。
6. 同请求号同参数只重放原结果，不改变当前目录判断。新请求遇到同修订时，核对完整性、缺页原因、证据引用、核实与截止时刻、模型和动作。冲突时不写入新快照，不恢复旧路由。若前后都是残页，仍只返回原残页，在 `missing` 标明 `revision_mismatch`。补页合并取最晚核实时间与最早截止时间，没有交集则拒绝合并。尚未生效的快照仅可标时查看，到达截止时刻立即停用。残页链过期后，显式重选环境再开始新的目录读取。

最小复跑命令为 `sh app/cargo.sh test --locked --offline -p records --lib -- harness::tests::catalog harness::tests::discovery`。查看 [账号切换、离线与缓存反例](tests/catalog.rs) 和 [单模型与授权失效表](tests/discovery.rs)。D1 仍需把实时核实接入装配层。基线 compose 按代次读路由、按环境查最高目录修订的路径不能作为新执行依据，见 relay 154-165-route-freshness。D2 负责组合验收。

## 普通对话选模型（#212）

1. 先按上面的离线流程登记、显式选择环境并刷新。按 Chat 调用 `harness_model_catalog`，每项提供环境 ID 和一份宿主核实的 `ClientObservation`。两份档案的同名模型分别保留，同一环境有两个模型就传两份逐模型证据。只读各档案最近一次选择，未获读权的档案不返回。没有匹配的模型证据时只显示环境状态。浏览不会更改选择、启动或派发。
2. 确定环境后，用当前范围、明确模型和最新宿主证据调用 `harness_preview_model`。在原预览事务内核对该模型同时支持请求的会话方式和发送，失败不留下新路由。切回历史环境须重新选择范围、刷新和预览。成功得到进程内的 `ModelSelection`，`route()` 给出原 SessionRoute，`basis()` 给出来源、账号、档案、代次、模型、目录 ID、修订和共同有效期。
3. V2 通过原有 targets 和 select_chat_target 选择该路由，按 **Chat 自己的选择序号** 提交 CatalogObservation，期限用 `expires_at_seconds()` 向下取整。使用前用新时钟和最新核实事实调用 `harness_check_model`。传 None 仅核实选择。V3 可传入可信装配方刚核实的用户 Message、chat.send 范围和许可，核对作者、对话、路由、消息 ID、十进制修订、内容引用（消息 ID@修订）及单次许可状态。旧发现入口继续只接受 execute-chat。Harness 不签发或核销许可，当前 Chat 目标、发送时的授权账本及实际出站仍须由组合层复核。
4. 缺页、切号、撤权、过期、重新刷新（含相同目录修订）或读权替换后停止使用原依据。保留草稿，显式重选并重新申请发送许可。重开进程后重新预览。接线失败时保留旧的只读展示，不按同名模型回退。

复跑 `python3 -EsB tools/git_guard/conversation.py --line V1`。J01 的[接线与可续写草稿](../compose/tests/harness.rs)覆盖无许可拒发。J02 的[同名模型与旧目录](tests/discovery/selection.rs)覆盖同账号两个档案的 m7、同环境 m7 → m8 → m7、同修订恢复和新修订拒旧。[组合测试 v1_j02_normal](../compose/tests/harness.rs) 先取得真实核心的离线许可，收窄逐模型动作后复核失败，核销与出站均为零。显式提供完整证据再复核，调用 send_message，在合成端口记录一次发送、一次释放，核对原消息版本与 Run。真实出站另验。

## 新建、接续与分叉预览（#234）

1. 每个选择窗口保留一份 `SessionChoice::default()`。用当前选择、显式模型和可信宿主提供的逐模型能力调用 `harness_preview_session(now, &mut choice, &request, &allowed, &client)`。返回的预览只在进程内有效。`request()` 给出确切的 Chat、方式、会话和选材，`basis()` 展示身份、档案、有效动作与共同截止时间，`differences()` 列出接收方、空白或原会话、获准前缀和选材数量。此时没有路由 ID，也没有写权。
2. 接续核实原 Chat 的绑定、原生线程和已知写占用。分叉只接受同一环境内另一个 Chat 的已绑定来源、非空截止点、源读权、披露及独立分叉证据。宿主须针对所选来源、截止点和选材提供已核实的范围事实。更换范围须重新选择。这里不读取历史，也不证明真实客户端能按截止点分叉。
3. `choice.cancel(&preview)` 放弃当前预览。改选调用同一窗口的预览入口，即使新请求被拒，旧预览也不能再确认。其他窗口的预览和已确认的目标保持原状。窗口重开时重新选择范围并预览。
4. 显式确认才调用 `harness_confirm_session(now, &mut choice, &preview, &allowed, &client)`。传入新时钟与当前宿主证据。确认核对同一预览并消费一次，成功后仅保存一条候选路由，返回原有 `ModelSelection`。失败后重新预览。后续选择目标仍由 Chat 负责，使用前以 `harness_check_model` 重验。旧 `harness_preview_route` 和 `harness_preview_model` 保持直接保存候选路由的行为。

复跑 `python3 -EsB tools/git_guard/continuity.py --line W2`。见[临时库和合成端口](../../tests/session_preview.rs)、[跨档案反例](tests/preview.rs)和[旧选择与线程占用](tests/discovery/selection.rs)。组合时由 W3、W4、W8 分别核对历史、订阅与独立场景。

## 单 Bot 环境复核（#246）

1. 保存显式模型时，可信会话的范围取当前 `harness_select_scope` 返回的 `scope_id`。在保存事务内按来源、账号、档案、规范 Harness、当前选择及读权查完整有效目录。旧 `model_in_harness` 没有时间参数，适配器使用本机 UTC。这个检查只能确认模型归属。
2. 由宿主传入同范围的会话、当前时间、对话固定的 Bot ID 与配置版本、已确认的 `ModelSelection`、安装清单及最新逐模型证据，调用 [Core::compose_bot_environment](../compose/ports/coordination/facts.rs)。按指定版本读配置，核对启用状态和显式环境、模型。未指定时要求重新选择。能力依据须覆盖会话方式、发送和该版全部工具。切换账号、撤权、过期或重新刷新后须重新核实，不能借用同名模型。
3. [BotEnvironment](bot.rs) 仅说明本次核对结果，包含版本、路由、目录修订和共同截止时间。模型动作不授予角色权限。选择、升级、跨环境披露确认与发送前的权限复核仍由各自入口负责。没有新路由、启动、外发或重试。

运行 `python3 -EsB tools/git_guard/bot_project.py --line B2`，见[同库保存、旧版和拒绝用例](tests/discovery/bot.rs)。相同修订刷新与同名切号另跑 `sh app/cargo.sh test --locked --offline -p records --lib discovery::bot`。

## 对外行为

实现 `design/api/domains/harness/contract.json` 的全部五个动作：ReadHarness、
PreviewSessionRoute、RefreshHarnessCapabilities、InspectNativeSession、
SubscribeNativeSession。公共请求/对象/事件/错误类型复用 `handoff::api`
（ADR 0009），本目录只定义动作结果组合、选择范围快照与接线缝类型。

- 会话唯一归属键为（来源、账户、档案、原生线程），不含 Chat；绑定在单个事务内完成，
  撞键只容一次绑定并隔离后来的意图。
- `external_read` 操作先提交去重登记（pending）再调用窄端口 `HarnessPort`，
  同 requestId 同参重放只读本地结果，同号异参返回 `request_mismatch`；
  无有效读权、撤权或过期时零外部调用。
- 能力快照按 revision 递增并与 expiresAt 区分；换代后旧代快照、路由与订阅句柄失效，
  迟到或错代响应被丢弃且不清除当前目录。补页另验、范围内合并：按冻结 scope
  （含选择序号与代次）与修订链归组，同范围未收齐（incomplete）目录接纳更高修订
  的补页时合并模型与动作集合（去重），收齐 complete 前不可用于预览/读取原生上下文；
  落到已收齐目录上的新页视为新序列整体替换，旧修订页与跨范围/其他刷新操作页不混入。
- 一切时间门控用整数 UTC epoch 毫秒比较（`time.rs` 严格 RFC 3339 解析，毫秒精度、
  小数截断、拒绝闰秒），`expires_at`/`until` 文本列仅作展示，旁存 `*_ms` 整数列；
  截止时刻起即到期（now >= deadline）。读权登记、目录响应、订阅 until 与调用方
  now 解析失败一律 fail-closed 拒绝，不产生任何外部调用。
- `harness_sweep(now, port)`：传端口时到期订阅在本地停止提交后对称释放外部句柄
  （与 cancel/poll/换代一致，恰好一次），并释放此前无端口 sweep 留下的待释放句柄；
  不传端口只做本地停止并保留待释放句柄，后续带端口入口释放一次。
- 去重参数指纹统一为递归按 key 排序的规范化 JSON 序列化，同一逻辑请求与字段
  构造顺序无关，异参必不同。
- 存储复用 Core 的同一 SQLite 连接，模块 DDL 幂等，正式建表已随 #74 迁移。

## 独立复跑测试

```sh
sh core/src/harness/run_tests.sh --lib harness::
sh core/src/harness/run_tests.sh --lib -- harness:: chat:: compose:: dispatch::
```

从仓库根目录执行。当前模块已注册，脚本直接跑 records，使用锁定的离线依赖。首条验证本域，第二条加上聊天、装配和派发。两轮故意改错与恢复见 [LOCALITY.md](LOCALITY.md)。

## #74 集成后状态（2026-12-25 补充）

- 12 张 `harness_*` 表已并入 `core/migrations/004.sql`，模块已在根 `lib.rs` 注册，`run_tests.sh` 直接运行全 crate 测试。
- 读许可与 #70 统一：`harness_register_read_grant`/`harness_revoke_read_grant`（及新增的 `harness_revoke_read_grants_for_subject` 按 `(source,account,profile)` 全撤）与 dispatch 的同名/对应接口在同一事务内同步维护 `harness_read_grant` 与 `dispatch_read_grant` 两表；`require_grant` 使用 `store::grants::grant_effective`（先取未撤回未过期的有效许可，无有效许可才回退最新行区分 `withdrawn`/`expired`），避免撤权/过期长 TTL 旧行遮蔽仍有效的新许可；`grant_revoke` 只更新 `revoked=0` 行，同一许可重复撤权不会空涨 `harness_read_grant` 或 `dispatch_read_grant` 的 `revision`（首次撤权仍两表同步 +1）。
- 代次与绑定：`harness_advance_generation(port=None)` 会推进代次、停止订阅并把本地 `handle` 清空为 `NULL`，但**不会**向原生侧发 `unsubscribe`（之后补传 `port` 也不会补发已清除的句柄）——因此只应在原生连接已终止/不可达或明确本地清理时使用；原生仍存活时必须传 `Some(port)`。代次同步推进 dispatch 路由代次可用 `Core::compose_advance_harness_generation`。
- `harness_bind_session` 核对回报的 `run_id` 必须与 `harness_register_intent` 冻结的 `intent.run_id`（若有）一致（含 `bound` 状态重放），不一致返回错误且不改变 `pending` 意图状态。`ChatPin`/`ChatTargetPin` 新增 `From<&handoff::api::chat::Chat>`/`From<&handoff::api::chat::ChatTarget>`，可直接从 #66 契约记录构造，并经 `compose_resolve_chat_route` 走 `harness_resolve_target` 核对。
