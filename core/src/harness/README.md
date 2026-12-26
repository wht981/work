# core/src/harness — Harness 能力协商与 Session 路由（#69）

## 模块边界

- 稳定约束 环境路由必须匹配当前代次和位置，本域不授予执行权限，也不管理服务进程。
- 当前实现 mod.rs 核验目标代次和位置。route.rs 核验快照，mode.rs 判断宿主能力。claim.rs 裁决绑定，mod.rs 持有写事务。
- 演化条件 如果新环境导致多个入口各自解释代次，先用旧代次反例验证是否该集中解析。
- 入口 `mod.rs#harness_resolve_target`
- 反例 `tests.rs#resolve_rejects_old_generation_and_location_drift`

## 从改动找入口

| 想改的规则 | 负责处 | 应保持的边界 |
| --- | --- | --- |
| 新建、恢复、分叉 | [mode.rs](mode.rs) 校验请求形态、来源、许可和独立性 | [route.rs](route.rs) 仍核验范围、代次、完整目录及模型。模型缺失时只给可选动作，不落路由 |
| 原生线程绑定 | [claim.rs](claim.rs) 区分新绑定、已绑定重放、归属冲突和可纠正错误 | [mod.rs](mod.rs) 的 `harness_bind_session` 独占事务。撞键仅隔离新意图，证据不足不消费意图。重放须通过[持久证据核对](store/sessions.rs)。同一 Run 的来源与截止点仍无法唯一确定原绑定时拒绝重放，保留原行。见[重放反例](tests/bound_replay.rs)与[历史演练](LOCALITY.md) |
| 会话状态和环境切换 | [session.rs](session.rs) 记录意图、可用性和写入者，[environments.rs](environments.rs) 更新选择、代次与读许可 | 不改写已有尝试。只读视图由 [read.rs](read.rs) 构造，路由解析只接受冻结目标 |
| 读取外部状态 | [refresh.rs](refresh.rs) 校验与合并目录，[inspection.rs](inspection.rs) 控制查看与订阅，[subscriptions.rs](subscriptions.rs) 停止与回收 | [access.rs](access.rs) 核对读权和截止时刻，[journal.rs](journal.rs) 先登记再外读，未知不重发 |
| 持久化 | [store.rs](store.rs) 保留表、序号和事件。store/ 下 registry 管环境与目录，sessions 管意图与路由，grants 管许可，reads 管去重与订阅 | SQL 使用调用者的连接或事务。独立适配只经过 [port.rs](port.rs)，不启动执行器 |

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
