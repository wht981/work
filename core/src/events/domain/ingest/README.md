# 摄入与去重

## 模块边界

- 稳定约束 同一档案、来源、账户和事件号只接受同一份不可变内容。来源前进后再送原通知，不得重复更新投影或清理关联。
- 当前实现 [Batch::stage](../ingest.rs) 先排除旧代并重读来源。[Ledger::check](ledger.rs) 对照已持久化与批内暂存指纹，只有新通知进入[投影判断](projection.rs)。
- 演化条件 若改变迟到修订的处理，先核对各行是否接受和是否要登记事件号。若只变更同批重复的返回值，不应触及锚点清理或游标有效期。
- 入口 `domain/ingest/ledger.rs#check`
- 反例 `tests/replay.rs#duplicate_in_same_batch_and_after_source_advance_keeps_first_projection`

从仓库根运行 `sh core/src/events/run_tests.sh --lib events::tests::replay::`。
两次投递同一批次，来源已前进仍只留原行和一笔日志。另跑 `events::tests::dedup::` 核对低修订不会复活已删除行。
投影和去重写入只能借用同一笔事务。关联批次发生冲突时只提交隔离证据。

## 已归属的消息流（#157）

从仓库根运行 `sh app/cargo.sh test --locked --offline -p records --lib events::tests::stream::`。
入口在 [stream.rs](stream.rs)。`reordered_messages_fill_gap_once_then_resubscribe_at_snapshot`
逐次投递 1、3、2、2。四次补读依次得到 1、空、2 和 3 同批、空。重订阅取新快照后只收到第 4 条。

- 通用 `ingest_events` 仍按到达顺序处理失效通知。`MessageSaved.revision` 是单条消息的修订，不能用来判断缺号。
  需要排序时，核心内部用 `EventsDomain::message_stream` 绑定已登记的 Chat 进度查询、读者、授权修订、当前代次和已核过的 Run。
  每条流保留一个实例。给 `ingest` 的序号是该流从 1 起连续的投递位置，独立于行版本、日志位置和订阅游标。
  装配方负责从可信来源核对来源、连接、Run、序号与事件的对应关系。不要把同一流再经通用入口投递一次。
- `gap()` 返回首个缺号。暂存最多向前 64 个序号的契约通知，不缓存消息正文。缺口补齐后重读本地来源，
  核对消息、锚点、范围、修订与行权限。连续部分复用原投影和去重事务。写入中断原位重试，冲突保留隔离证据。
  排序只影响增量。组合视图快照仍按可见更新时间倒序和稳定行键升序排列。
- 丢失内存进度、超过窗口、无法核对的旧序号或换代时，停止旧流。撤权后清空在途通知，重授也要重新绑定。
  按[订阅恢复](../subscription/README.md)取得获准的完整快照，以同一截点核实的连续序号作为 `after` 创建新流。
  不能证明截点完整时保持暂停。这里不持久化原生句柄，不外查、不创建 Run，也不据此认定执行完成。
- D1、B2 接线前只验证核心内合成来源。聊天快照覆盖范围见 relay `157-165-chat-snapshot`。

[返回 Events](../../README.md)
