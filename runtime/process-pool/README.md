# 统一进程池（#26）

按需管理 Work 自己创建的零到多个实例（Orca 式统一进程池）。

## 边界

- 池**独占**进程句柄与实例生命周期：启动、兼容合并、实例代次、健康状态、退出检测、安全回收、逐条故障通知。
- 池**不**解析业务协议、不发送业务请求、不代审批、不恢复或重发任务、不判断业务授权，也不释放业务写权（归 core）。
- 池只终止自己经 `ProcessFactory` 创建的进程，绝不接管或结束外部进程。
- 未申请时池保持零进程；`maintain` 与 `release` 都不会启动进程。
- 与 #16（`adapters/codex/`）解耦：本 crate 只依赖 `contracts`，自定义兼容键与进程句柄/工厂端口，后续由 #17/#74 装配对接。

## 租约和存活检查（#126）

| 变化 | 入口和唯一判断 | 失败时 |
| --- | --- | --- |
| 启动与共享 | [acquire.rs](src/pool/acquire.rs) 合并同键申请，新进程首次探测通过才签发 | 启动探测失败清理本次句柄，释放占用并通知等待方 |
| 释放、退役和负载 | [leases.rs](src/pool/leases.rs) 按实例、代次、租约编号核对当前持有者 | 不改索引、负载、计时和原租约，不触发回收 |
| 复用前与周期探测 | [monitor.rs](src/pool/monitor.rs) 的 `probe` 统一判定退出，维护时也检查空闲期限 | 旧实例状态未明则拒绝本次复用，保留原租约，等待再次探测。确认退出才逐条通知 |
| 何时能回收 | [pool.rs](src/pool.rs) 的 `idle_decision` 核对使用者、在途和待审批 | 任一未清零时不进入空闲计时 |

每个实例只保存活跃编号，最后一份使用权释放时仍有负载才另留一个上报编号。仅允许它继续报告实例总量，清零或新申请即撤销。已释放编号不能退役实例。较旧实现收紧了“同代次任意已释放租约均可上报”的约定，避免旧通知清空新使用者的待审批负载。可信核心仍需按顺序上报总量，有待核对的任务应保留各自租约，池无法从总数还原业务身份。

复用前无法确认存活时返回现有 `StartFailed`，上次探测失败的实例对持有者显示 `Health::Invalid`。仅凭此结果不能推断已经退出。确认退出时只给仍持有租约的使用者发故障事件，按代次汇总一次 `Exit`。旧租约仍可释放，不能再更新负载或退役。新申请可按需另开，不恢复旧请求。探测成功不能保证进程此后一直存活。

## 接口摘要

- `LeaseKey`：兼容键。档案（profile）、账户、协议版本、命令、启动参数、环境范围、工作位置任一不同即不兼容；`Sharing::Exclusive` 表示无法证明兼容，fail-closed 永不共享。`From<handoff::Config>` 提供契约映射。
- `ProcessFactory` / `ProcessHandle`：进程工厂与句柄端口。`SystemFactory` 用 `std::process::Command` 按键启动，标准流置空；`LaunchError.partial` 携带半成品句柄由池清理。
- `Clock`：`SystemClock` / `ManualClock`（可控时钟，回收计时测试用）。
- `Policy`：`max_instances`（默认 4，**未定值**占位）、`idle_timeout_ms`（默认 30_000，**未定值**占位）。容量与回收期限待本产品实测确定；聊天数与风险标签不直接映射进程数。
- `ProcessPool::acquire(&LeaseKey) -> Result<Lease, PoolError>`：相同 Shareable 键并发申请合并为一次启动（single-flight，等待者挂起在条件变量上）；启动失败以同一 `StartFailed` 解除全部等待者并清理槽位与半成品句柄，不自动重试。
- `release(&Lease)`：释放 B 不影响 A。实例在零使用者、零在途、零待审批时进入空闲计时；Draining 实例满足条件立即回收。
- `retire(&Lease)`：实例停止接收新任务（Draining），现有使用权继续用到完成，新申请另开实例。
- `update_load(&Lease, in_flight, pending_approvals)`：调用方（可信核心）上报实例级在途与待审批计数，覆盖语义；活跃租约可上报，最后带负载释放的租约仅保留上述清理能力。池不自行判断业务审批内容。
- `maintain()`：探测实例退出→代次立即失效、按租约逐条 `PoolEvent::LeaseFaulted` 通知（`take_exit` 另按代次聚合为契约 `Exit`），执行到期空闲回收。不重启、不补发；已完成证据由调用方保留。
- `health(&Lease) -> Ready | Draining | Invalid`、`instance_pid`、`stats`、`take_event`。
- 回收前提：无使用者、无在途任务、无待审批（以调用方传入计数与租约状态为准）；重新申请立即撤销空闲计时。回收/销毁只终止并 `reap` 池自己的句柄，避免僵尸残留。
- `PoolStub`：确定性夹具（无进程、无计时器），供 core 等消费方作开发依赖。

## 工作区挂载

根 `Cargo.toml` 已把 `runtime/process-pool` 列入 workspace members（包名 `mock-pool`，`mock-pool.workspace = true` 供 core 开发依赖注入）。本任务未改根清单与 `Cargo.lock`；包是否更名、正式对外命名留给集成会话（如 #74）统一处理。

## 测试

先运行完全内存模拟的[边界测试](tests/lease_boundaries.rs)和单元测试。可在隔离副本对照 `f0d0514`，该版本只加测试，原 18 项通过，新 14 项有 12 项失败。修复后两组应全部通过。例子包括错代次拒绝后仍能释放、跨租约不能清掉待审批、八方共享后只有五个未完成租约收到故障。另用相邻模拟域核对授权、故障归属与不重发。

```sh
sh app/cargo.sh test --locked --offline -p mock-pool --lib --test lease_boundaries
sh app/cargo.sh test --locked --offline -p mock-codex --lib
sh app/cargo.sh test --locked --offline -p records --lib -- boundary:: compose:: dispatch:: harness::
```

下列完整包测试还会运行真实隔离子进程，仅在允许启动子进程的环境执行。

```sh
sh app/cargo.sh test --manifest-path runtime/process-pool/Cargo.toml --offline
```

- 单元测试（`src/pool.rs`）：模拟工厂 + 可控时钟，覆盖并发合并只启一次、启动失败清理（含半成品句柄）、启动即退判失败、不兼容隔离、未知配置不混用、释放互不影响、停一留一、负载未清零不回收、空闲超时回收、重新申请撤销计时、崩溃代次失效逐条通知不补发、容量上限与恢复、零申请零启动、无效租约拒绝、contracts 端口往返。
- 集成测试（`tests/subprocess.rs`）：自建 `/bin/sh`、`sleep` 隔离子进程，核对真实启动次数、退出检测回收、退役回收、池销毁清理、外部进程不受影响；每个用例以 `kill -0` 核对零残留。
