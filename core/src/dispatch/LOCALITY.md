# Dispatch 变化演练 · #97

主线 `5f1db5ce6f592893fe123ab5365fbcaa49618b23` 的 31 项测试通过。
对照版本 `f19db02673eef2c69fb90dfa9036acb1c8915f78` 只补本任务记录和四项测试，
实现仍是主线。改后实现为 `47c4062`，原交接为 `3904743`。同步 `9b99ac8` 后只更新本域导航和交接，Rust 实现及测试未变。所有路径相对 `core/src/dispatch/`。

## 复跑

在各自可信工作树根运行。使用合成数据、内存库或独立临时 SQLite 文件。两个过滤器在两版都应各执行 1 项，全域各 35 项。更早的主线没有这两个新增用例。

```sh
git work backend context dispatch
git work backend context core/src/dispatch/store/runs.rs
git work backend evolution
sh app/cargo.sh test --locked --offline -p records --lib deadline_boundary
sh app/cargo.sh test --locked --offline -p records --lib missing_receipt_reopens
sh app/cargo.sh test --locked --offline -p records --lib dispatch::
sh app/cargo.sh test --locked --offline -p records --lib compose::
git work backend
npm_config_offline=true CARGO_NET_OFFLINE=true git work quality --app
```

## 实际规模

按 #90 的 Rust 物理行口径计入注释、空行和显式导入。测试取 `#[cfg(test)] mod tests` 及其子模块。脚本、文档不计入 Rust。

| 版本 | 实现文件 / 总行 / 最长 | 测试文件 / 总行 / 最长 |
| --- | --- | --- |
| 5f1db5c | 4 / 5136 / 3424 | 1 / 3879 / 3879 |
| f19db02 | 4 / 5136 / 3424 | 1 / 4063 / 4063 |
| 本次拆分 | 25 / 5424 / 340 | 14 / 4217 / 494 |

拆分增加了显式导入、阶段结果类型和模块声明。仍有六个实现函数超过 100 行，集中在授权决定、登记、回执转换、停止和两条工具路径，核对时保留每笔事务的完整次序。原有大枚举告警在未改动的端口上，五个长场景的复杂度告警保留原断言。下面以实际变更对照依赖。

### 以 9b99ac8 为基线复核演化提示

`git work backend evolution` 报告全域实现净增 288 行。单看新增的 `store/` 子目录，工具另报 1168 行和 68 个公开声明。原 `store.rs` 从 1367 行缩至 231 行，与子目录合计 1399 行，存储实现净增 32 行，已包含在 288 行内。按工具的声明名称与出现次数对照，原文件的 70 项与拆分后保留的 2 项加子目录的 68 项完全相同。`mod store` 仍是私有模块，没有向其他域开放这些表操作。

## 两次单点改错

每次只动下表一处实现，运行对应公开入口测试，观察计数失败，撤回该行，再跑全域。表中是这两次具体改动的定位片段，不把整份文件都算作必读。两版均实际触发相同断言。未测量 token。

| 工作负载 | 对照版必读和实改 | 改后必读和实改 | 错误表现 |
| --- | --- | --- | --- |
| 执行许可和范围仍有效，把原生审批到期瞬间误当作可答 | `mod.rs:374–376,2653–2758`，找出三处期限与请求重放的顺序，仅改 2722 行的 `passed(now_ms, approval.expires_at_ms)` 为严格大于。测试在 `tests.rs` 的 `deadline_boundary` | `approval.rs:213–256,302–340` 区分授权、重放和首次答复，`access.rs:121` 给出共用时钟边界。仅改 `check_pending` 中同一判断。测试在 `tests/expiry.rs` | 正好到期时答复次数 1，期望 0。恢复后返回 authorization_expired，事件不变且没有占用请求号 |
| 已发后失联，误把 unknown 当作只读本地即可 | `mod.rs:2371–2529`，分清缓存、已受理、无通道和在途四条零查询路径，仅将 2445 行 `!=` 改为 `==`。测试在 `tests.rs` 的 `missing_receipt_reopens` | `reconcile.rs:18–31,80–144`，只有新标识进入 `needs_lookup`，仅把其中 `==` 改为 `!=`。测试在 `tests/reconcile.rs` | 首次查询次数 0，期望 1。恢复后第一次查无结果，关库重开重放提交和 Q 均零外调，新 Q 查回受理。合计申请、启动、发送、释放各 1，查询 2 |

两处原先修改同一个 `mod.rs`，加反例都写 `tests.rs`。本次先在对照提交加入反例，再移动同一测试体。现在两项变更没有共同实改文件。共用的 `access::passed`、请求去重、事件和表结构都不随这两条规则改动。若要全域改变时钟语义，仍须复验所有期限。

- `execution_answer_approval` 只消费 `Reservation::Replay` 或已持久占位的 `Send`。原来答复逻辑直接加载许可、范围并管理去重。现在 `check_authority` 在重放前判定执行权限，`check_pending` 在重放后只读审批修订、状态、期限和时钟，不依赖事务、事件或端口。原路由及代次在占位前仍完整比对。
- `execution_reconcile_run` 只消费 `Query::Local` 或已登记的原尝试查询。`register_query` 仅借不可变端口，无法调用需要可变借用的 lookup。`needs_lookup` 只看修订与状态，不需要知道目标版本来源、读权镜像表、指纹和回执去重键。Run 和工具核对共同在缓存前调用 `read_grant::authorize_lookup`，两者仍各用自己的查询方法。
- 主体、请求指纹、回放和 pending 由 `request.rs` 统一比较。提交不再另写一份主体比较。普通提交和 Chat 同走 `register_attempt`，Chat 排除的请求号由关联元数据导出，调用方无法单独指定一个不同的排除号。登记函数没有执行端口，发送函数不接收原提交请求或 Chat 排除号。

## 事务与相邻回归

| 变化与入口 | 唯一负责处及不变项 | 反例与观察 |
| --- | --- | --- |
| 范围和单次批准 | `scope.rs` 冻结及读取，`grants.rs` 申请、决定和撤回，`authority.rs::spend_for_attempt` 按原顺序检查版本、许可、额度和写权并核销 | `tests/grants.rs`、`tests/submit.rs` 覆盖失效批准、撤回、旧修订、同号异参拒绝。失败不外调 |
| 提交后才派发 | `submit.rs::register_attempt` 持有唯一 Immediate 事务，核销方只借事务。沿用 crate::ledger 查跨账本互斥。新登记提交后 `send.rs` 才能申请租约 | `tests/writer.rs::late_request_failure_rolls_back_the_entire_registration` 在普通和 Chat 两路的请求行插入后用临时触发器 ABORT。许可原行、事件、额度不变，Run、写权、请求和 Chat 链接无残留，零外调。撤去故障同号成功，重放累计发送 1 |
| 租约和逻辑写权 | `send.rs` 在拿租约后、启动后各复核，`receipt.rs` 核实回执，`runs.rs` 管本地读取及来源 | `tests/recovery.rs` 在第二连接换代、撤权、换版、过期。启动前有未发证明才释放写权，启动后失权保持 unknown。另验 `tests/receipts.rs` 的迟到、重复和待审批栅栏 |
| 审批、停止 | `approval.rs` 管原生答复和外部解决，`stop.rs::execution_stop_run` 只登记并请求停止指定 Run | `tests/approval.rs` 拒绝旧代次和重复答复。`tests/stop.rs::stop_preserves_a_second_active_run_and_its_writer` 在不同动作、不同路由同时受理 A、B，停 A 一次，B 整行和写权不变，无停止记录 |
| 工具回传 | `tool_return.rs` 占用 callId，`tool_lookup.rs` 专用核对。两路共用 `apply_return_proof` 判完整证明和当前状态 | `tests/tool_return.rs`、`tests/tool_lookup.rs` 覆盖错误披露主体、错误版本、未知不补发、并发确认只记一次。Run 回执不能替代工具证明 |

存储沿用同一 Core 连接。私有 `store/` 按许可、尝试和回执、控制记录、读权和版本、请求和事件拆分。未改表、索引、迁移、端口、对外方法或共享接线。整组实现可通过反向提交回到对照版本，无数据迁移。测试不接真实账户、模型、厂商、进程池或网络，未模拟断电与跨进程并发。

## #97 留存的定向回执错配与 #107 复验

协作记录 `100-97-receipt-owner` 的 v3 同意将此缺陷与行为保持重构分开。修复前两条路径均按观测所报的 run_id 查冻结事实。已有的错配测试使用不存在的 other-run，不能证明两个真实存在的 Run 之间能隔离。

| 定向操作 | 端口错返 | #97 合入时 | #107 验收条件 |
| --- | --- | --- | --- |
| `reconcile.rs` 核对 A | B 的完整受理回执 | A 仍未知，B 入账 1 条 | B 新增 0 条，不补发 A |
| `send.rs` 发送 B | A 的完整受理回执 | B 仍未知，A 入账 1 条 | A 新增 0 条，不补发 B |

历史探针仅作对照。在隔离副本的 `tests.rs` 末尾追加以下两例，运行 `sh app/cargo.sh test --locked --offline -p records --lib foreign_existing_`。两项预期隔离的断言在 #97 合入版本均失败，独立探针不计入上述通过数。

```rust
#[test]
fn foreign_existing_observation_probe() {
    let mut core = Core::memory().unwrap();
    let (c, a) = unknown_with_read(&mut core);
    granted_scope(&mut core, &c, "s2", "review", "route-2");
    let b = submit_lost(&mut core, &c, "s2", "another");
    let mut rec = MockRec {
        capable: true,
        lookup_result: Some(obs_at(&b, "route-2", "evt", KIND_ACCEPTED)),
        ..Default::default()
    };
    let q = reconcile_req("query-a", a.revision, &a.id);
    assert_eq!(core.execution_reconcile_run(&c, NOW, &q, &mut rec).unwrap().run, a);
    assert_eq!(core.execution_receipts(&b.id).unwrap().len(), 0);
}

#[test]
fn foreign_existing_send_probe() {
    let mut core = Core::memory().unwrap();
    let (c, a) = unknown_with_read(&mut core);
    granted_scope(&mut core, &c, "s2", "review", "route-2");
    let mut port = MockExec::ready();
    port.send_ack = Some(SendAck::Observed(obs_for(&a, "evt", KIND_ACCEPTED)));
    let req = submit_req("s2", "send-b");
    let b = core.execution_submit_run(&c, NOW, &req, &mut port).unwrap();
    assert_eq!(b.run.state, RUN_UNKNOWN);
    assert!(core.execution_submit_run(&c, NOW, &req, &mut port).unwrap().replayed);
    assert_eq!(port.send_calls, 1);
    assert_eq!(core.execution_receipts(&a.id).unwrap().len(), 0);
}
```

### #107 从 `7dce5e3` 复验

直接运行 `sh app/cargo.sh test --locked --offline -p records --lib dispatch::tests::directed`，无需追加代码。修复前两例都把另一条 Run 从 unknown 修订 1 推到 accepted 修订 2。修复后，两条 Run 均保留 unknown、修订 1 和写权，错配回执新增 0 条。重放后发送 B 仍共 1 次，核对 A 仍共 1 次。被隔离的事件随后可由正确的独立观测或对 B 的新核对登记一次。

其余三例验证撤权后零新外调、核对回执插入失败和发送回执事件写入失败。落账失败保留写权，已发不重发，未完成的核对保持结果未知。未变更公共契约、存储、独立观测或重试策略。
