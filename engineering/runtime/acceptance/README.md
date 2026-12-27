# D2 跨模块离线验收

[#166](https://github.com/wht981/work/issues/166) · [#150](https://github.com/wht981/work/issues/150) · [历史结果清单（4bf8b80）](results.json)

**含主线写权修复 `b064761` 的版本，正常全量验收应退出 0，`offline=pass`，11/11 通过。** Run 终止但审批未决时，重开后旧入口必须拒绝发送，Chat 同账号的线程和 `route_id` 别名均须零新增尝试、零预留、零派发。任一项回归都应判失败，暂停相关接线。

原版 `04f2194` 基于未修复的 `600d0da`，本次仅修订说明和交接记录。旧版独跑 10/11，单跑 T9 和全量均退出 1，仅供复现旧故障。

## 在可信任务树复跑

需要 Python 3.9+ 和工作区已缓存的 Rust 依赖。下列命令从仓库根运行，测试只使用独占的临时目录、合成数据和本地测试进程。不会连接厂商客户端、账号或模型。

```sh
python3 -B -m unittest discover -s tools/runtime-acceptance -v
python3 -B tools/runtime-acceptance/run.py --only T0 T1
python3 -B tools/runtime-acceptance/run.py --only T9
python3 -B tools/runtime-acceptance/run.py
```

含修复的版本正常单跑 `--only T9` 应退出 0，整套为 `offline=partial`，其余 10 条未选。核对 `paths.T9` 下的 `recovery`（14 项）、`writer.verdict`（旧入口 3 项）、`chat_writer.verdict`（Chat 54 项）均为 `pass`。两个写权测试负责采集原始事实，[独立检查器](../../../tools/runtime-acceptance/evidence.py) 逐项判定，缺少任一观测按失败处理。下方 Cargo 命令通过只说明采集和原有回归正常。

```sh
sh app/cargo.sh test --locked --offline -p records --test runtime_matrix -- --nocapture
sh app/cargo.sh test --locked --offline --workspace --exclude work-desktop
```

## 结果与反例

统一基线 `600d0daead676b0f400b67efc5abeeef046d233b`。先交拒绝用例 `8205968`，再交 Rust 探针 `9125dbc`。[历史清单](results.json) 对应干净的驱动与候选 `4bf8b803d9a6f468a33bcad7121f634c176f26db`。上一版可用 `git show 3ba5d5b:engineering/runtime/acceptance/results.json` 追溯。新 SHA 必须重新采集。

清单中 `coverage=rust_core` 的 T0、T1、T9 调用真实 Rust Core 和本地账本，端口为替身。`python_simulation` 的 T2–T8、T10 只验证 Python 场景和断言，T6 另用临时文件。

| 路径 | 观察边界和结果 | 必须被拒的变化 |
| --- | --- | --- |
| T0 | 真实 Core，手选、无许可和撤权均零启动零发送，决定和草稿重开一致，批准对照发送一次 | 启动一次 |
| T1 | 真实 Harness、Chat、Dispatch 与本地 SQLite，模拟目录和发送。核销、Run、消息关联与原始发送各一，重复进度和回执不增记，重开同请求零重发 | 核销两次 |
| T2 | Codex 合成出站帧只答 A 的数字 7，停止 B，中断回执未计入终态，旧连接零外发 | 把审批交给 B |
| T3 | Kimi 同号交错，A 结束后 A/B 为 1/0，B 自己结束后各一，工具仅拒绝一次 | B 在第一个采样点结束 |
| T4 | OpenCode 写出一次，虚拟时钟推进 85 秒。30 秒预算下最后证实已提交、等首帧未知，90 秒预算下仍等待。错源、旧代次及迟到正文均不能证明完成 | 断流补发 |
| T5 | 三个合成来源复用相同会话、轮次、条目与审批号，各自识别一次。撤销披露后零泄露、零新发 | 把 Kimi 结果归给 Codex |
| T6 | 临时目录内实际建文件，Git 状态为替身。检出、内容、分支或槽位漂移时零提交，重新批准只创建指定对象一次。目录编号不变但父目录改变时零创建，重开只读核对拒绝同名同内容的异址对象 | 旧计划写入 |
| T7 | 菱形依赖和独立 E，查询和比较只读，选择后未确认零分派，峰值二，B 未决或撤销时 D 受阻，C、E 可继续 | D 提前就绪 |
| T8 | 完整任务集合和版本匹配。C 的已验收事实留在历史，版本 D 前进但尚无替代交付时不沿用，非作者复核不代替本人验收 | 部分重叠集合复用 |
| T9 | 真实派发账本，未获租约可证未发。登记后退出、部分写、EOF、写出后退出保持未知，错代次回执不改状态。审批未决时仍持写权 | 重开补发 |
| T10 | 逐步复查来源、目标、版本和能力，等待中的原工具至多交还一次，已结束和旧版均零交还，查询不交还 | 已结束仍转投 |

原版 `04f2194` 独跑与历史清单一致。两轮采集逐字相同，11 条路径共核对 99 项观测，11 项反例均被拒绝。另查写权，旧入口 3 项有 2 项不符，Chat 54 项有 30 项不符。原工作区基线 657 项通过，加入 5 个采集测试后 662 项通过，驱动自测 21 项通过，包含逐一翻转 54 项观测值的拒绝对照。

每条路径独立运行。驱动修改一项观测值后再跑同一组断言，反例未失败、失败字段不符、漏项、重复或零用例均不得通过。观察点见 [Rust 入口](../../../core/tests/runtime_matrix.rs)、[对话](../../../core/tests/runtime_matrix/chat.rs)、[派发与故障](../../../core/tests/runtime_matrix/dispatch.rs)、[客户端替身](../../../tools/runtime-acceptance/clients.py) 和 [协作替身](../../../tools/runtime-acceptance/workflows.py)。对照只改变脱敏观测，不改产品。独立测试另在 Rust 端注入子进程退出、断流、回执错配和重放。

### T9 旧版故障复现

下列故障和表中实测值均来自 `04f2194`。恢复组通过，写权两组分别报 `pending_writer` 和 `pending_chat_writer`。

1. 用统一样例身份和同一线程受理一个 Run，登记待审批。旧入口持有单独的模拟批准，首次派发得到 `Busy`。错误轮次的失败回执被隔离。
2. 交给原轮次正确的失败回执，关闭再重开。读回 `dispatch_run` 显示 `failed` 且 `writer_held=1`。预期旧入口仍应拒绝，发送 0 次。旧版未拒绝，发送 1 次。
3. 旧版[共享查询](../../../core/src/ledger.rs) 还要求状态为 unknown 或 accepted。[派发回执](../../../core/src/dispatch/receipt.rs) 在待审批终态仍保留写权。该问题见 `166-165-t9-held-after-terminal`，已在含修复的 #165 `7ee8ecf` 上独立复验通过。

[Chat 探针](../../../core/tests/runtime_matrix/chat_writer.rs) 在独立数据库中准备两个不同动作和许可。先对原 Run 登记待审批，再接收同轮次的 `succeeded`、`failed` 或 `interrupted`。关闭数据库，查证审批未决且写权仍在，初始 Chat 尝试、预留和新增 Run 均为 0。重开后从 Chat 发送，三种终态各自得到下表结果。计数均排除原 Run。

| 观察路径 | 返回 WRITE_LOCK_HELD | 新增尝试 | 预留 | 新增 Run | 申请租约 | 启动 | 发送 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 同账号预期 | 是 | 0 | 0 | 0 | 0 | 0 | 0 |
| 线程实测 | 否 | 1 | 1 | 0 | 0 | 0 | 0 |
| route_id 别名实测 | 否 | 1 | 1 | 1 | 1 | 1 | 1 |

每组还有两项正对照。`released` 从发送前已关闭的同一数据库副本解除原审批，确认写权释放后用新请求发送，避免错误预留污染对照。`other_account` 只更换原 Run 的账号并保持审批未决。两项各 6 次均通过，每次恰有一次尝试、预留、登记、申请、启动和发送。

### 仓外复跑两个版本

从具备下列两个提交的本地仓库根执行。只把原版探针和驱动放到含修复的 `173f097` 上。临时提交用于绑定采集版本，不能代替正式候选。

```sh
(
  set -eu
  tmp=$(mktemp -d)
  git clone --quiet --local --no-hardlinks --no-checkout . "$tmp/repo"
  cd "$tmp/repo"
  d2=04f2194bd8f943fec8e2de7bb9fe2970a9bf542c
  git switch --detach 173f09710aa5137c0787e8e1c534d2ff3b800522
  git restore --source="$d2" --staged --worktree -- core/tests/runtime_matrix.rs core/tests/runtime_matrix tools/runtime-acceptance
  git -c user.name='Offline fixture' -c user.email='offline@example.invalid' commit -qm 'test(runtime): isolated D2 probes on fixed baseline'
  pwd
  git rev-parse HEAD
)
```

在输出的临时目录运行上方单跑、全量和下方采集、重放命令。实测两轮一致，全量 11/11，T9 三组通过，旧入口持有写权、返回 Busy、发送次数分别为 1、1、0。

先把采集文件另存到仓外，再在该临时目录执行 `git switch --detach 04f2194bd8f943fec8e2de7bb9fe2970a9bf542c`，重跑同一组命令复现旧版。复核结束后清理临时副本。

### 早期临时副本对照

- 从 `2529f4c8a84cebc420956a4afe431c352f01c81e` 导出源码，只应用参考 `ledger-fix.patch` 的 `core/src/ledger.rs` 差异。原文件 Git 对象 `6fc36b277f6217f2403515349d4a72c073008218`，实验副本 `ae677a337d7df668a1e38141620776d95c3370a2`。分别运行 `pending_writer_observation` 和 `pending_chat_writer_observation`，按同一检查器复算，3 项和 54 项均符合预期。实验未进入产品、清单或接线结论。
- 按 `156-166-rejected-answer-terminal` 另导出 #156 的 `ed26c21073bc3d89ed7d42a1c2c81f58ce4bd1ab`，使用 D2 端口和独立临时探针。原 Run 受理后登记审批，答复一次返回 `AnswerAck::Rejected`，实得审批状态 `invalid`。原轮次收到 `failed` 后写权为 0。重开同账号同线程，换动作、许可和请求，派发申请、启动和发送各 1 次，预期均为 0。该路径在派发层已提前释放写权。
- #156 的 `8cf8bdc11aa37235087a2c21dd0edfb9c1dee271` 上用相同临时探针独立复验。审批答复仍标记 `invalid`，写权保留为 1，同线程返回 `write_lock_held`，申请、启动和发送各 0。原审批外部解决后发送 1 次。该副本上另跑 D2 两个写权测试，旧入口 2 项和 Chat 30 项仍不符。以上两版 #156 均只加载临时测试，未合入本树。

## 故障与证据重放

```sh
python3 -B tools/runtime-acceptance/run.py --only T2 T4 --inject T2
python3 -B tools/runtime-acceptance/run.py --only T2 T4 --inject T4
python3 -B tools/runtime-acceptance/run.py --only T9 --inject T9
python3 -B tools/runtime-acceptance/run.py --only T2 T3 T4 T5 --without kimi
```

在含修复的版本上，上述四条命令均应退出 1。前三条分别只拒绝 T2 串审、T4 补发和 T9 重开补发。注入 T9 后 `recovery` 因 `wire.replays` 失败，两个写权组仍通过。第四条 T3、T5 未测，不为缺席客户端编造计数。未选路径标 `not_applicable`。选中路径全部通过时，局部结果为 `partial`，全量才可为 `pass`。退出 2 表示参数、输入或提交无法核对。

在干净的任务树中复跑固定样例两次，逐字比较后按同一 SHA 重放。正常验收时两次 `--capture`、`cmp` 和 `--verify` 均应退出 0。仅复现上述旧版故障时，采集和重放均退出 1，两轮文件仍应相同。输出写在忽略的构建目录，避免更改被测版本。

```sh
mkdir -p target
python3 -B tools/runtime-acceptance/run.py --capture > target/d2-a.json
python3 -B tools/runtime-acceptance/run.py --capture > target/d2-b.json
cmp target/d2-a.json target/d2-b.json
python3 -B tools/runtime-acceptance/run.py --verify target/d2-a.json --candidate "$(git rev-parse HEAD)"
```

`--capture` 产生输入数组，[results.json](results.json) 是裁决后清单。每项记录固定基线、驱动 HEAD、候选完整 SHA、证据格式 `d2-offline/1`、场景、`fixture` 模式、受控命令、客户端、用例数、观察值和反例。前缀标出采集处，如 `wire` 表示出站边界，`ledger` 表示账本，`reopen` 表示重开读回。T9 另带旧入口和 Chat 两组写权观测。旧清单缺少 Chat 或 T6 换址字段，无法用作本次通过证据。

实测用 `--only T2 --capture` 导出的同一份证据，`--only T2 --verify` 指定对应候选退出 0，指定统一基线退出 1 且仅报 `candidate`，保持正确候选但修改工作树时退出 2。单独核对 T2 可隔离其他路径的失败。

逐条接收候选时，限定 `--only`，从候选交付记录独立取得完整 `--candidate`。校验器核对本仓已有提交、基线祖先关系、驱动 HEAD 和每项版本及字段。外来 JSON 仅作为数据，不能触发其中的命令。重放只能证明记录符合约定，无法证明采集者身份，也不会执行其他分支。需要另在对应可信提交上核对采集过程，缺席仍为未测。

另在隔离目录独立导出 #165 的 `695938c89c82bda70bf46df1418e8a00d88aad8a`，运行 `sh app/cargo.sh test --locked --offline -p records --lib compose::runtime::`，实际执行 5 项并通过。只覆盖 D1 的桌面兼容、只读权限、定向回执、租约短读与 EOF，未将 D1 分支并入本树。

## 变化与恢复

```sh
python3 -B tools/runtime-acceptance/impact.py adapters/acp/src/kimi_code/mod.rs
python3 -B tools/runtime-acceptance/run.py --changed adapters/acp/src/kimi_code/mod.rs
```

[影响映射](../../../tools/runtime-acceptance/impact.py) 总保留 T0，多个文件取并集，改名同时传入新旧路径。Kimi 改动加 T3、T5，OpenCode 加 T4、T5，公共 ACP 加 T3、T4、T5。任务图加 T7、T8、T10。空清单、非法或未知路径、公共装配、构建和验收工具变更均回退到全量。路径筛选只安排复验，不放行接线。

核心独占授权、写权和持久化。D1 单写公共入口，D2 只在测试中观察和裁决。新增来源先扩展同号冲突和缺席测试，保持相邻来源及进程策略不变。新增故障点先明确是否可能已写出，再核对重开、原动作计数及迟到回执。正式端口变化交 D1 评估兼容。

故障时保留原始脱敏记录和对应版本，停止受影响接线，继续运行原工作区基线。未接 CI，未修改保护配置或产品，撤回验收入口无需回滚产品数据。尚未实测三方组合、新工作线整体装配、真实客户端、账户、模型、真实 Git 操作或 #17 端到端路径。独立审查和本人验收均待另行记录。
