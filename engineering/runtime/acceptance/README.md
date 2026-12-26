# D2 跨模块离线验收

[#166](https://github.com/wht981/work/issues/166) · [#150](https://github.com/wht981/work/issues/150) · [结果清单](results.json)

**当前离线结果为 10 条通过，T9 未通过。** T9 的五个恢复场景均无补发。另一次独立检查发现，Run 已失败、审批仍待答时，重开后旧入口允许了同一线程的一次模拟发送。保留这条失败，暂停相关接线。其余路径可分别复核。

## 在可信任务树复跑

需要 Python 3.9+ 和工作区已缓存的 Rust 依赖。下列命令从仓库根运行，测试只使用独占的临时目录、合成数据和本地测试进程。不会连接厂商客户端、账号或模型。

```sh
python3 -B -m unittest discover -s tools/runtime-acceptance -v
python3 -B tools/runtime-acceptance/run.py --only T0 T1
python3 -B tools/runtime-acceptance/run.py
```

全量命令在本次版本应返回 1。看 `paths.T9.recovery` 与 `paths.T9.writer` 两处。单跑 Rust 的 `pending_writer_observation` 仅采集计数，断言由 [独立检查器](../../../tools/runtime-acceptance/evidence.py) 执行。该测试进程正常结束不能证明旧入口正确拒绝。T9 中原生终态、审批待答和写权分开记录。

```sh
sh app/cargo.sh test --locked --offline -p records --test runtime_matrix -- --nocapture
sh app/cargo.sh test --locked --offline --workspace --exclude work-desktop
```

## 结果与反例

统一基线 `600d0daead676b0f400b67efc5abeeef046d233b`。先交拒绝用例 `8205968`，再交 Rust 探针 `9125dbc`。清单记录驱动与实测候选 `1e744ac6f050097b83d4524988579195dcfdc54d`，后续交接提交的 SHA 用 `git rev-parse HEAD` 读取。旧清单保留原版本，复验新提交须重新采集。

| 路径 | 观察边界和结果 | 必须被拒的变化 |
| --- | --- | --- |
| T0 | 真实 Core，手选、无许可和撤权均零启动零发送，决定和草稿重开一致，批准对照发送一次 | 启动一次 |
| T1 | 真实 Harness、Chat、Dispatch 与本地 SQLite，模拟目录和发送。核销、Run、消息关联与原始发送各一，重复进度和回执不增记，重开同请求零重发 | 核销两次 |
| T2 | Codex 合成出站帧只答 A 的数字 7，停止 B，中断回执未计入终态，旧连接零外发 | 把审批交给 B |
| T3 | Kimi 同号交错，A 结束后 A/B 为 1/0，B 自己结束后各一，工具仅拒绝一次 | B 在第一个采样点结束 |
| T4 | OpenCode 写出一次，虚拟时钟推进 85 秒。30 秒预算下最后证实已提交、等首帧未知，90 秒预算下仍等待。错源、旧代次及迟到正文均不能证明完成 | 断流补发 |
| T5 | 三个合成来源复用相同会话、轮次、条目与审批号，各自识别一次。撤销披露后零泄露、零新发 | 把 Kimi 结果归给 Codex |
| T6 | 临时目录内实际建文件，Git 状态为替身。检出、内容、分支或槽位漂移时零提交，重新批准只创建指定对象一次，重开可读 | 旧计划写入 |
| T7 | 菱形依赖和独立 E，查询和比较只读，选择后未确认零分派，峰值二，B 未决或撤销时 D 受阻，C、E 可继续 | D 提前就绪 |
| T8 | 完整任务集合和版本匹配。C 的已验收事实留在历史，版本 D 前进但尚无替代交付时不沿用，非作者复核不代替本人验收 | 部分重叠集合复用 |
| T9 | 真实派发账本，未获租约可证未发。登记后退出、部分写、EOF、写出后退出保持未知，错代次回执不改状态。另见下方写权失败 | 重开补发 |
| T10 | 逐步复查来源、目标、版本和能力，等待中的原工具至多交还一次，已结束和旧版均零交还，查询不交还 | 已结束仍转投 |

实测两轮采集逐字一致。11 条路径共核对 97 项观测，11 项反例均被拒绝。写权探针另有 3 项检查，其中 2 项不符。原工作区基线 657 项通过，加入 4 个采集测试后 661 项通过，独立驱动自测 18 项通过。

每条路径独立运行。驱动修改一项观测值后再跑同一组断言，反例未失败、失败字段不符、漏项、重复或零用例均不得通过。观察点见 [Rust 入口](../../../core/tests/runtime_matrix.rs)、[对话](../../../core/tests/runtime_matrix/chat.rs)、[派发与故障](../../../core/tests/runtime_matrix/dispatch.rs)、[客户端替身](../../../tools/runtime-acceptance/clients.py) 和 [协作替身](../../../tools/runtime-acceptance/workflows.py)。对照只改变脱敏观测，不改产品。独立测试另在 Rust 端注入子进程退出、断流、回执错配和重放。

### T9 写权复现

1. 用统一样例身份和同一线程受理一个 Run，登记待审批。旧入口持有单独的模拟批准，首次派发得到 `Busy`。错误轮次的失败回执被隔离。
2. 交给原轮次正确的失败回执，关闭再重开。读回 `dispatch_run` 显示 `failed` 且 `writer_held=1`。预期旧入口仍应拒绝，发送 0 次。实测未拒绝，发送 1 次。
3. [共享查询](../../../core/src/ledger.rs) 还要求状态为 unknown 或 accepted。[派发回执](../../../core/src/dispatch/receipt.rs) 在待审批终态仍保留写权。已登记 `165-166-pending-writer` 和 `166-156-pending-writer-legacy`，由 #165 协调共享入口。修复后按新 SHA 复跑 T0、T1、T9 及全量矩阵，保留原尝试和旧失败清单。

## 故障与证据重放

```sh
python3 -B tools/runtime-acceptance/run.py --only T2 T4 --inject T2
python3 -B tools/runtime-acceptance/run.py --only T2 T4 --inject T4
python3 -B tools/runtime-acceptance/run.py --only T2 T3 T4 T5 --without kimi
```

前三条均应退出 1。前两条分别只拒绝串审和补发。第三条 T3、T5 未测，不为缺席客户端编造计数。未选路径标 `not_applicable`。选中路径全部通过时，局部结果为 `partial`，全量才可为 `pass`。退出 2 表示参数、输入或提交无法核对。

在干净的任务树中复跑固定样例两次，可逐字比较并再验一次。当前全量命令会保存 T9 失败，故应逐条查看退出码。输出写在忽略的构建目录，避免更改被测版本。

```sh
mkdir -p target
python3 -B tools/runtime-acceptance/run.py --capture > target/d2-a.json
python3 -B tools/runtime-acceptance/run.py --capture > target/d2-b.json
cmp target/d2-a.json target/d2-b.json
python3 -B tools/runtime-acceptance/run.py --verify target/d2-a.json --candidate "$(git rev-parse HEAD)"
```

`--capture` 产生输入数组，[results.json](results.json) 是裁决后清单。每项记录固定基线、驱动 HEAD、候选完整 SHA、证据格式 `d2-offline/1`、场景、`fixture` 模式、受控命令、客户端、用例数、观察值和反例。前缀标出采集处，如 `wire` 表示出站边界，`ledger` 表示账本，`reopen` 表示重开读回。T9 另带写权探针结果。版本号仅用于本地证据。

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
