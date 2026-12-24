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
  迟到或错代响应被丢弃且不清除当前目录。
- 存储复用 Core 的同一 SQLite 连接，DDL 幂等且在模块自身事务内执行，不触碰
  `core/migrations/` 与 `user_version`；#74 接入时统一折入编号迁移。

## 独立复跑测试

```sh
sh core/src/harness/run_tests.sh
```

脚本临时在 `core/src/lib.rs` 挂载 `pub mod harness;` 运行 `cargo test -p records`，
无论成败都由 trap 恢复 lib.rs 原始字节；进入时发现 lib.rs 有未提交改动会直接退出。
