# #112 发送冻结和迟到回执的变更演练

| 版本 | 验证基础 |
| --- | --- |
| `9b99ac820e1631bc08d54ee9e9b5fd37e96cc256` | 原对话域 39 项通过 |
| `70ae9a9aef862ef76368c3d9468b807cf9b8b2b9` | 只加三项公开入口回归和任务记录，产品代码不变，42 项通过 |
| `cb32bc2411e09c46b06963d0622817cc42f390c0` | 拆分后保持同一组 42 项、同一组数据。文中路径相对 `core/src/chat/` |

在仓库根目录运行。将版本换成上表的对照版和重构版，各用自己的临时目录。每次只改错一个条件，重跑后从同一版本恢复这一个文件，再跑同一组测试。不要把演练改动带回正常开发目录。

```sh
copy=$(mktemp -d)
git archive 70ae9a9 | tar -x -C "$copy"
(cd "$copy" && CARGO_TARGET_DIR="$copy/target" CARGO_BUILD_JOBS=2 sh core/src/chat/run_tests.sh --lib chat::)
```

## 两个变更如何定位

### 发送只有引用的消息

[用例](locality_tests.rs) `freeze_only_saved_message_references_in_original_order` 保存只有引用的原消息，再把草稿替换成别的引用。检查冻结的引用顺序、去重结果、消息修订和空正文。移除路由再重放同一请求，许可和发送累计各一次。

- 对照从 `send.rs:127–137` 进入，核对 138–186 的重放早退、187–265 的消息与路由、387–413 的入账与提交。引用是来自已存消息、重建当前稿还是重放请求，须沿同一方法追到执行端口。只把 254 行的 `message.reference_ids.clone()` 换成 `vec![]`。
- 改后从 [send.rs](send.rs) 的 `send_message` 分清重放和新请求，沿 [freeze.rs](send/freeze.rs) 的 `resolve` 检查第 12–15、74–89 行。只把第 79 行的 `message.reference_ids` 换成 `vec![]`。解析者只接收本地连接、请求及一次路由读取，不持有许可或派发端口。[登记](send/registration.rs)序列化整份快照，无需理解草稿版本、引用解析或目标回退。
- 两版都只有该例失败，实得空列表，期望 `["z", "a"]`。各自撤回后 42 项通过。

### 迟到终态回执的代次

[用例](locality_tests.rs) `foreign_generation_cannot_release_writer_or_consume_evidence` 只改变终态回执的连接代次，核对状态、修订与写权不变。相同证据恢复正确代次后只入账一次并释放写权。

- 对照读取 `send.rs:437–521` 的证据去重、冻结行读取、状态机和两次写入，辨别 606 行主动查询中的另一次代次比较。只删除 469 行 `|| frozen.generation != receipt.generation`。
- 改后读取 [receipt.rs](send/receipt.rs) 的 `transition` 第 9–51 行和调用处的拒绝返回。只删第 20 行同一条件。判断不需要数据库、路由解析、查询标识或执行端口。主动查询仍在 [reconcile.rs](send/reconcile.rs) 独立检查实时路由和读权。
- 两版都只有该例失败，实得 `Applied(Succeeded)`，期望 `Foreign`。各自撤回后 42 项通过。

## 原子性与相邻复验

- 以前两项规则都要编辑 `send.rs`，现在两轮分别只改 `send/freeze.rs` 和 `send/receipt.rs`。共享的 `FrozenSend` 格式及调用者均没变。写权的两次检查共用 `require_writer`，保留事务前后各检查一次和原有报错。发送与核对从同一快照提取 `grant_key`。没有新增跨域调用。
- 真实接线在 Chat 事务中预留许可、记录未知尝试和请求。事务提交后才允许执行端口调用，派发端独占实际核销及 Run。模拟器的内存许可没有 SQLite 回滚能力，不将它作为生产核销证明。
- `failed_receipt_insert_rolls_back_state_and_writer` 在写权释放后、插入证据前用临时 SQLite 触发器中断，核对原尝试完全不变。移除触发器后重放发送累计一次，同证据可再次处理。
- 42 项包含旧草稿拒绝、重开、A→B→A、错误归属、撤权、同号查询、确认未发和失联不重发。相邻 `compose::` 28、`dispatch::` 31、`harness::` 41 项通过。分别在仓库根执行 `sh app/cargo.sh test --locked --offline -p records --lib compose::`，替换最后的过滤词，检查执行数。
- [对话动作](actions/README.md)和[发送](send/README.md)原来两份文件分别 1664、829 行，现在入口各 199、198 行。域内生产文件最长 493 行。按物理行统计实现净增 149 行，含显式导入、私有模块与测试注册。对比动作和发送两组源码，去除无关空白及路径限定后 15 个公开函数签名、61 处查询与写入 SQL 字符串一致。无新外部依赖或迁移，未实测 token。
- 仅验证本地合成端口、单写和临时 SQLite。未测原生厂商、账户、外部执行、并发多进程、掉电和可见桌面。授权回退时反向提交 `cb32bc2` 并同步还原导航，保留前置回归及账本。未知状态仍只读核对。
