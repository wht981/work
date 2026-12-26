# Harness 的两次变化演练 · #110

要验证两件事。宿主不能独立新建时，预览会不会放行。收到错误 Run 时，会不会消耗别人的意图。两条规则共享公开类型，各自改变时不应修改另一条规则。

## 对照版本

- 主线 `9b99ac820e1631bc08d54ee9e9b5fd37e96cc256`，原域测试 41 项通过。
- 改前 `20ad90139557f59517e5ab43e2a989d8bee993e1`，仅加入 [两条反例](tests/locality.rs) 与任务记录，域内 43 项通过。
- 改后 `e22539f5170252785d156af8028b9477912d1838`，保持 21 个 `harness_*` 公开方法签名。先对新实现做故障注入，再按场景移动原测试、显式导入所需类型。无新增依赖包、跨域调用、表或迁移。

在各版本的隔离副本中从仓库根运行以下命令。每次只改一处，跑第一条，恢复后再开始另一轮。第二条同时复验相邻模块。使用合成目录、内存 SQLite 和模拟端口，不启动真实执行器。

```sh
sh core/src/harness/run_tests.sh --lib harness::
sh core/src/harness/run_tests.sh --lib -- harness:: chat:: compose:: dispatch::
```

## 变化一 · 目录宣称 new，宿主无法证明独立

`harness_preview_route` 面对可用目录、当前范围和 `can_create_independent=false`，无论模型是 m7 还是缺失，都须拒绝且零写入。恢复已有会话仍可行，可选项不得出现 new。

| 版本 | 必读和依赖 | 实际注入 |
| --- | --- | --- |
| 改前 | `mod.rs:1126–1147,1185–1234` 核对模式、快照和直接拒绝。`1337–1367` 两种模型分支调用 `2055–2066`，再次解释独立性 | 只在 `mod.rs:1229` 去掉 ` \|\| !facts.can_create_independent`，让“可直接选”和“可选列表”分歧 |
| 改后 | [mode.rs](mode.rs) 第 8–16、76–100 行以同一谓词过滤目录，再检查选项。`route.rs:77–98,120–125` 只消费一次判断的结果 | 只在 `mode.rs` 将 `MODE_NEW => facts.can_create_independent,` 改成 `MODE_NEW => true,` |

两版均 42 过、1 失败。仅 `new_requires_host_independence_even_when_catalog_advertises_it` 收到成功，期望 `capability_missing`。恢复后 43 过。调整宿主条件只改一个谓词，可跳过路由快照落库、外部刷新与绑定裁决。目录过期、兼容性和模型门槛仍由路由入口处理。

## 变化二 · 首次绑定的回报 Run 与冻结 Run 不同

经 `harness_register_intent` 冻结 owner。以 other 调 `harness_bind_session` 应返回 `target_mismatch` 且零写入。以 owner 绑定时向 SessionBound 事件插入注入 SQLite 故障，检查会话与事件均未留下，再用原意图成功绑定。绑定后换 Run 重放返回 `request_mismatch`，同参数重放返回原记录，不增加写入。

| 版本 | 必读和依赖 | 实际注入 |
| --- | --- | --- |
| 改前 | `mod.rs:765–891` 混合 pending、bound、别名冲突、原生键冲突及成功写入。必须识别 839、852 两个提交冲突的分支，避免把错 Run 当撞键消费 | 只在 `mod.rs:822` 将 `expected != run_id` 改为 `expected.is_empty()` |
| 改后 | [claim.rs](claim.rs) 第 8–74 行判断状态与 Run，返回重放、冲突、新绑定或错误。对照 `mod.rs:266–277`，只有冲突可提交失败状态 | 只在 `claim.rs` 对 pending 分支做相同替换 |

两版均 42 过、1 失败。仅 `binding_rejects_wrong_run_and_retries_after_event_rollback` 收到成功，期望 `target_mismatch`。恢复后 43 过。改 Run 判断无需读会话插入、事件序列化和冲突 SQL。裁决与写入仍在同一立即事务内，核对原子性时必须继续看 `mod.rs:250–311`。别名与撞键只剩一处失败提交。

## 邻居和成本

改前、改后相同过滤各 141 过，Harness 43、Chat 39、Compose 28、Dispatch 31。重点核对以下行为。

- `resolve_rejects_old_generation_and_location_drift` 拒绝旧代次和位置漂移。
- `corrected_target_routes_new_attempts_while_preserving_history` 更正目标后保留历史尝试。
- `e2e_loop3_revocation_unknown_no_resend_generation_advance_cross_env_isolation` 复验撤权、未知不重发与跨环境隔离。
- `unified_read_grant_revoke_syncs_harness_dispatch_events_both_directions` 复验跨域授权同步。

实现净增 195 行，主要新增显式导入、类型化模式和裁决结果。最大实现文件从 2265 行降为 377 行，最大测试文件从 2842 行降为 414 行。两个演练减少了必须一起理解的规则，但跨入口追踪要打开更多文件，未测 token 节省比例。

## 额外探针 · 同一 Chat 多线程重放

`106-110-bound-thread` 由 #127 接续。#110 的两版另用隔离副本复现，独立于上面通过的测试。用同一 Chat W 和环境 A 登记两个 new 意图 a、b，分别冻结 Run one、two。先成功绑定 a 到 thread-one，b 到 thread-two，再调用：

```rust
core.harness_bind_session(&a, "thread-two", "one", true)
```

期望拒绝错配。两版均返回第二条 Session。已绑定分支只核验 Run 和查到的原生线程是否属于同一 Chat，无法据此确认该线程就是原意图绑定的线程。#110 保留 #69 的原行为。未验证真实账户、外部进程或原生协议。

## #127 原线程与会话重放

从 `ee7e55e` 复验，旧版实际返回 `hsession-2`，SQLite 变更 0 次。零写入仍可能交回错误会话，须同时断言返回的 Session 身份。新版从仓库根运行以下命令。

```sh
sh core/src/harness/run_tests.sh --lib bound_replay
sh core/src/harness/run_tests.sh --lib -- harness:: chat:: compose:: dispatch::
```

[重放裁决](claim.rs)先核对调用方的 Run 和原生证明。[持久证据核对](store/sessions.rs)在同一事务内比对已绑定意图、SessionBound 事件和会话。只接受能够按 Chat、环境、Run、源 Session 和截止点唯一对应的记录。重放还须命中同一原生键和同一 Session。失联只读原状态，冲突时拒绝重放。

- 旧表的 SessionBound 不含意图标识。同一 Run 的两个新建意图只交换绑定顺序，保留其余输入，逐行对照含 rowid 的 12 张 Harness 表，两份数据相同。不能按插入顺序推断归属。
- 同一 Run 的两条分叉可凭不同源 Session 或不同截止点区分。不同环境即使同线程名和 Run，也应重放各自的会话。目标不符、证据缺失、矛盾或重复时拒绝，原行与事件不变。
- 独立副本用 `ee7e55e` 先写入两个可区分的绑定、两个同 Run 同来源的新建绑定。新版重开后前者按原绑定重放，错线程和错 Run 被拒，后两者保持不可判定。无新增表、索引、契约或数据修订。
