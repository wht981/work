# core/src/harness — Harness 能力协商与 Session 路由（#69）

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
- 存储复用 Core 的同一 SQLite 连接，DDL 幂等且在模块自身事务内执行，不触碰
  `core/migrations/` 与 `user_version`；#74 接入时统一折入编号迁移。

## 独立复跑测试

```sh
sh core/src/harness/run_tests.sh
```

脚本临时在 `core/src/lib.rs` 挂载 `pub mod harness;` 运行 `cargo test -p records`，
无论成败都由 trap 恢复 lib.rs 原始字节；进入时发现 lib.rs 有未提交改动会直接退出。
