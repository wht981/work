# 事件、证据与回执故障模拟器（#65 / P1-M）

纯 Python 3.9+ 标准库的离线命令行工具。对主线 `design/api/` 候选样例
（events #48、delivery #47、execution #43、project #44，设计基线
`9560bc3a2153ad7e4fac63c71bcbd9bc844d69b0`，消费时主线
`2dc0a7a1abc7082fca297cbef78d294ba8e339fb`）做确定性事件回放与故障注入。
不使用外部依赖、网络、真实账户、真实模型、适配器或文件；时间为合成逻辑
滴答。本目录不定义、不复制正式生产公共类型，只消费脱敏合成数据。

## 复跑

在仓库根目录或本目录运行：

```sh
# 全量九个情景，输出确定性 JSON（任一断言失败退出码为 1）
python3 -I -B tools/api-fixtures/events/cli.py --all

# 只跑指定情景
python3 -I -B tools/api-fixtures/events/cli.py --scenario out-of-order-batches

# 同一输入与种子重放两次，验证输出字节一致
python3 -I -B tools/api-fixtures/events/cli.py --all --repeat 2

# 与固定预期结果文件对照
python3 -I -B tools/api-fixtures/events/cli.py --check

# 全量自测（含负例测试）
python3 -I -B tools/api-fixtures/events/cli.py --selftest
python3 -I -B -m unittest discover -s tools/api-fixtures/events -v
```

`--seed N` 可换种子（默认 `20261224`）。`--write-expected` 仅在语义有意
变化时显式重建 `expected/*.json`，并须重新通过 `--check` 与自测。

## 输出

每个情景输出一个 JSON 对象（`expected/<情景名>.json` 为固定预期）：

- `sources`：来源版本（设计基线与消费时主线 SHA、域清单）。
- `scenario` / `seed`：情景名与随机种子。
- `sideEffects`：副作用计数（`pages`、`subscribes`、`batch_reads`、
  `cancels`、`external_queries`、`dispatches`、`evidence_writes`、
  `decision_writes`；未发生则不出现）。
- `rejections` / `quarantine`：被拒绝操作与同号异内容隔离记录。
- `finalState`：最终状态摘要（行、运行、关联、判断点、交付、游标、代次、
  日志位置）。
- `assertions`：逐条行为断言结果；`result` 全过为 `pass`。

## 情景与故障注入

| 情景 | 覆盖 | 关键断言 |
| --- | --- | --- |
| `out-of-order-batches` | 乱序批次、原游标重读、应用前崩溃、迟到重复 | 后批先到按 gap 拒绝且行不变；崩溃后行与游标不变；游标不倒退；最终只有已受理 |
| `duplicate-replay-idempotent` | 重复事件幂等、重放合并、同号异内容 | 重复批次忽略；同号异内容隔离且不覆盖；全量重放与现状一致 |
| `revocation-zero-reads` | 撤权、重授 | 撤权后在途批、取页、核对全部拒绝，外部查询 0；看历史/订阅不等于写权，依据写入 0；旧游标拒绝，重授后只显示最新 |
| `disconnect-reconnect-resume` | 断线重连 | 暂停期间读取失败；原订阅原游标恢复，重放同批；补读不重复 |
| `epoch-change-stale-handles` | 服务实例/连接换代 | 旧代批、旧代授权、旧句柄全部失效；新代重建后一致 |
| `link-pair-snapshot-required` | 关联缺失、两端快照不完整、共用 changeId、崩溃 | 缺任一端整批拒绝且不部分写入；缺 `linked`/`mark` 不解绑，以两端重读快照为准；共用 changeId 不合并两端；崩溃保留原关系；显式 `linked=false` 加快照才移除 |
| `same-version-different-target` | 同版本不同目标/标准/对象、旧版本 | 跨目标、跨标准依据拒绝；旧版本依据拒绝；匹配依据才验收，另一目标点不动 |
| `late-evidence-and-receipt` | 迟到证据、迟到回执、旧修订回执、未知不重发 | 迟到 B 只补 B，C 点修订与结论不变；迟到回执只归原尝试，不覆盖新尝试；旧修订回执拒绝；Unknown 禁止自动重发（派发数不变） |
| `revision-mismatch-rejected` | 版本与修订不匹配、墓碑 | 终态运行忽略迟到回执；旧判断点修订拒绝；旧修订事件不复活已删行 |

## 负例测试

`test_events.py` 的 `NegativeCheckerCatchesBug` 向模拟核心注入单一缺陷
（`partial-write`、`infer-unbind`、`cross-target-evidence`、
`read-after-revoke`），证明检查器能抓出：部分写入（行已变而游标未推进）、
误删关联（缺字段推断解绑）、跨目标串证据（用 B 的依据验收 C）和撤权后
读取；另有篡改预期文件对照证明 `--check` 能发现内容不一致。

## 边界

模拟为单进程内存演练，合成单账户、顺序注入故障。未覆盖真实数据库原子性、
持久化重启、跨进程崩溃、撤权传播延迟、真实工具或 UI。发现跨域契约问题经
`git work relay` 反馈给 #63。
