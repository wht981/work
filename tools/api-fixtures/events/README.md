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
# 全部十二个情景，输出确定性 JSON（任一断言失败退出码为 1）
python3 -I -B tools/api-fixtures/events/cli.py --all

# 只跑指定情景
python3 -I -B tools/api-fixtures/events/cli.py --scenario out-of-order-batches

# 同一输入与种子重放两次，验证输出字节一致
python3 -I -B tools/api-fixtures/events/cli.py --all --repeat 2

# 与固定预期结果文件对照
python3 -I -B tools/api-fixtures/events/cli.py --check

# 全量自测（含负例测试与信封映射表契约对照）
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
- `countSemantics`：计数口径说明。`pages`、`subscribes`、`batch_reads`
  等是**本地入口尝试次数**，鉴权拒绝的尝试同样计数；
  `external_queries`、`dispatches`、`evidence_writes`、
  `decision_writes` 只计**真实外部副作用**，撤权后必须保持为 0。
  联调方不得把尝试计数当作外部读取次数。
- `rejections` / `quarantine`：被拒绝操作与隔离记录（含复合
  去重键 `archive / source / account / eventId`；隔离原因含
  `same-event-different-content`、`same-revision-different-content`、
  `receipt-conflict`、`contradictory-receipt`、`unknown-run`）。
  隔离条目按完整内容去重，重投不膨胀。
- `finalState`：最终状态摘要（行、运行、关联、判断点及其当前决定
  `decisionId`、交付、决定记录 `decisions`、游标、代次及换代记录、
  日志位置）。
- `assertions`：逐条行为断言结果；`result` 全过为 `pass`。

## 事件信封归一化

候选各域的事件信封不一致：`events` 的 `ViewChanged` 身份字段是 `id`，
其余域均为 `eventId`；时间戳有 `occurredAt`（execution）、`at`
（project 的 TaskLinkChanged、coordination、files）、`recordedAt`
（delivery）三种写法，chat 全部事件及 project 的
ProjectChanged/GoalCreated/TaskChanged 无时间戳。`model.py` 的
`ENVELOPE_MAP` 逐事件类型记录身份与时间字段名，`normalize_event` 归一化
为内部 `NormalizedEnvelope`（**仅 fixture 内部表示，不冒充生产公共类型**）。
映射表之外的事件类型显式拒绝为 `unsupported`（绝不抛 `KeyError` 中断
回放）。单测 `test_mapping_table_covers_contract_event_fields` 会对照
`design/api/domains/*/contract.json` 的导出方字段重新校验整张映射表。
去重键固定为复合键 `(archive, source, account, eventId)`。模拟器声明单
档案范围：`publish_envelope` 对 `envelope.archive` 不同于本地档案的输入
在入口显式拒绝为 `foreign-archive`，绝不静默折叠进本地去重命名空间。

## 判断点决定守卫

按 delivery 设计（NoSupport、Closed、CorrectionRequired）：

- 验收必须存在支持所选标准的正向依据：空 `evidenceIds`、仅含其他
  标准/其他目标依据、或正向与无关依据混合的集合一律拒绝为
  `no-support`，判断点状态与修订均不变。
- 一个判断点至多一个当前结论。`accepted` / `returned` 终态没有普通
  决定动作，新 requestId 的再次决定拒绝为 `closed`；同一 requestId
  的幂等重放仍按原五元组去重返回原结果，不产生新决定。
- 更正必须走显式纠正路径：`supersedesIds` 须恰好引用该点当前决定
  （`decisionId`），否则拒绝为 `correction-required`；纠正动作限
  `accept` / `return`，且必须改变结论或依据，否则拒绝为 `invalid`。
  按 delivery README:83，**已退回不能再次退回**：当前结论为
  `returned` 时纠正路径的 `return` 一律拒绝为 `closed`（与终态守卫
  同码），`returned` 纠正为 `accept`（带支持依据、非空理由、结论
  改变）仍允许。所有纠正动作（不只 `return`）都要求非空理由，缺失、
  空串或仅空白字符拒绝为 `invalid`；普通非纠正 `accept` 不强制理由。
  本模拟器不支持其他纠正形式（如批量取代、非终态纠正、采纳态纠正）。
- `return` 必须给出具体理由：缺失、空串或仅空白字符的 `reason`
  一律拒绝为 `invalid`（参数错误），状态与修订不变。
- `deferred` 判断点只允许 `resume`（恢复为 `pending`）与带理由的
  `return`，不允许普通 `accept`/`defer`。
- 参数类型畸形（`action`/`reason` 非字符串、`evidenceIds` 非字符串
  容器、`supersedesIds` 非字符串容器）一律受控拒绝 `invalid`，绝不
  抛未捕获 `TypeError`，状态、修订与历史零变化。

## 回执隔离与归属矩阵

按 execution README:81（异内容、矛盾终态、未发后收到受理或归属不明
均隔离待核，不能覆盖），完整矩阵：

| 运行当前状态 | 回执 | 处理 |
| --- | --- | --- |
| `unknown` | `not_sent` | 正常推进到 `not_sent`（合法规则） |
| `unknown` | `accepted` / 成功类 | 正常推进 |
| `accepted` / `succeeded` 等 | `not_sent` | 矛盾：`quarantine`（`contradictory-receipt`）待核，状态与修订不变 |
| `not_sent` | `accepted` / 成功类（未发后收到受理） | 矛盾：`quarantine`（`contradictory-receipt`）待核，状态与修订不变 |
| `not_sent` | 佐证 `not_sent`（不同 eventId） | 终态空操作（`record_receipt:terminal`），不进 quarantine、不倒退、不递增修订 |
| 不存在（归属不明） | 任意 | `quarantine`（`unknown-run`，附回执内容）待核，**不消耗去重键**：运行登记后同一事件重投正常应用；登记前重投只去重隔离条目不重复 |

回执去重比较完整不可变内容（`receiptId`、`runId`、`kind`、目标运行
修订与来源时间 `observed`，delivery README:53）：同 eventId 不同
`observed` 走 `receipt-conflict` 冲突隔离，完全相同内容重放幂等。
`reconcile_run` 对不存在的运行在递增 `external_queries` 之前拒绝
（归属不明零查询，execution README:68），计数口径与 `countSemantics`
一致。

## 关联注册表一致性

`link_notice` / `link_commit` 的通知必填字段（`taskId`、`targetKind`、
`targetId`、`eventId`、`revision`）缺失或类型错误时受控拒绝
`unsupported`（events README:88），绝不抛未捕获 `KeyError`/`TypeError`，
且链接注册表、行投影、日志、计数零部分写入。注册表只在事件真正被
`publish` 应用时才前进：去重、冲突隔离与陈旧事件都不写注册表；注册表
与行修订随每次应用同步前进，因此 publish 的防倒退守卫同时保护注册表
（project README:45 端点对防倒退），陈旧快照无法回退任一端。
`link_commit` 两端批量提交时任一端写入被隔离（冲突）即整批回滚，冲突
记录本身保留待核，绝不把失败端当成功部分提交。

## 词映射取舍

`finding=fail` 的相反依据在本模拟器中按无支持拒绝为 `no-support`；
delivery README:83 对"分歧未说明"另设 `ExplainDisagreement`。本
模拟器不实现双方展示与取舍说明流程，拒绝行为正确、仅错误词映射从简，
在此标注以备契约定稿时对照。

## 证据与交付的关联适配

候选 `Evidence` 对象本身没有 `deliveryId` 字段，而 `EvidenceChanged`
事件信封带 `deliveryId`。本 fixture 通过 `LinkEvidence` 动作输入
（`deliveryId + expectedRevision`）加交付登记处维持关联，不在 Evidence
记录上新增字段，不修改候选类型。

## 情景与故障注入

| 情景 | 覆盖 | 关键断言 |
| --- | --- | --- |
| `out-of-order-batches` | 乱序批次、原游标重读、应用前崩溃、迟到重复 | 后批先到按 gap 拒绝且行不变；崩溃后行与游标不变；游标不倒退；最终只有已受理 |
| `duplicate-replay-idempotent` | 重复事件幂等、重放合并、同号异内容 | 重复批次忽略；同号异内容隔离且不覆盖；全量重放与现状一致 |
| `dedup-key-and-monotonicity` | 复合去重键、状态单调性（与去重分开验证） | 同键异内容隔离并记录四元组来源；另一账户同 eventId 独立不互染；较旧 unknown 不回退较新 accepted |
| `revocation-zero-reads` | 撤权穿插真分页（首页非末页）与订阅中段、重授 | 撤权后在途批、次页旧游标、核对全部拒绝，外部查询 0；看历史/订阅不等于写权，依据写入 0；旧订阅句柄不可恢复，重授必须新快照新订阅 |
| `disconnect-reconnect-resume` | 断线重连 | 暂停期间读取失败；原订阅原游标恢复，重放同批；补读不重复 |
| `epoch-change-stale-handles` | 连接代次与服务/协议代次两次换代 | 旧代批、授权、订阅句柄失效且订阅保持 closed；旧代回执与旧代事件被忽略不污染新代；两次换代均记录 |
| `envelope-source-normalization` | 信封来源差异归一化、异档案与未知事件类型 | `id`/`eventId` 归一同一身份；三种时间戳与无时间戳正确映射；缺身份字段拒绝；未知事件类型拒绝 `unsupported` 不抛 `KeyError`；异档案信封入口拒绝 `foreign-archive` 且不进隔离；归一化后按复合键去重与隔离 |
| `link-pair-snapshot-required` | 关联缺失、两端快照不完整、共用 changeId、崩溃、陈旧与错误端对 | 缺任一端整批拒绝且不部分写入；缺 `linked`/`mark` 不解绑，以两端重读快照为准；单条通知即重读本端快照，不等第二条；陈旧或错误端对快照 reset 且不动现状；共用 changeId 不合并两端；崩溃保留原关系；显式 `linked=false` 加快照才移除 |
| `same-version-different-target` | 同版本不同目标/标准/方法、旧版本 | 跨目标、跨标准、方法不匹配依据均拒绝（no-support）；旧版本依据拒绝；匹配依据才验收，另一目标点不动 |
| `late-evidence-and-receipt` | 迟到证据、迟到回执、旧修订回执、矛盾回执、未知不重发 | 迟到 B 只补 B，C 点修订与结论不变；迟到回执只归原尝试，不覆盖新尝试；旧修订回执拒绝；`accepted` 收到 `not_sent` 矛盾回执隔离待核且不覆盖状态、不递增修订；Unknown 禁止自动重发（派发数不变） |
| `revision-mismatch-rejected` | 版本与修订不匹配、墓碑 | 终态运行忽略迟到回执；旧判断点修订拒绝；旧修订事件不复活已删行 |
| `decision-guards` | 空/混合依据、终态守卫、幂等重放、显式纠正、退回理由、deferred 状态机 | 空依据与混合依据拒绝 `no-support` 且状态修订不变；终态新请求拒绝 `closed`，同 requestId 幂等重放返回原结果；错误取代引用拒绝 `correction-required`；已退回纠正再退回拒绝 `closed` 且历史不变；一切纠正空理由拒绝 `invalid`；returned→accept 带依据与理由的正向纠正通过；空白退回理由拒绝 `invalid`；deferred 只允许 resume/return |

## 负例测试

`test_events.py` 的 `NegativeCheckerCatchesBug` 向模拟核心注入单一缺陷
（`partial-write`、`infer-unbind`、`cross-target-evidence`、
`read-after-revoke`、`empty-basis`、`reopen-terminal`、`blank-reason`、
`fold-foreign-archive`、`overwrite-contradiction`），证明检查器能抓出：
部分写入（行已变而游标未推进）、误删关联（缺字段推断解绑）、跨目标串
证据（用 B 的依据验收 C）、撤权后读取、空依据验收、终态改判、空白退回
理由、异档案静默折叠进本地去重命名空间和矛盾回执覆盖终态；另有篡改
预期文件对照证明 `--check` 能发现内容不一致。直接单测另覆盖空
`evidenceIds`、终态重复决定、退回空理由、跨档案入口、真分页中段撤权、
未知事件类型与矛盾回执的正反行为。`FuzzFindingUnits` 固定独立模糊测试
发现的七个缺口（F1 注册表分歧与回退及 commit 冲突回滚、F2 归属不明零
查询、F3 未发后受理隔离、F4 归属不明回执不耗去重键且重投可补录、
F5 去重内容含来源时间、F6 通知缺字段受控拒绝、F7 决定参数类型受控
拒绝），每个缺口至少一个专门测试。

## 已知候选缺口（不修改候选类型，仅标注）

- 候选事件信封缺统一身份字段名与时间字段（见上节映射表）；`events`
  用 `id`，其余用 `eventId`，chat 无时间戳。换代所需的连接代次与协议
  代次在候选契约中只出现在 Cursor 绑定描述里，事件信封本身不带代次
  字段，本 fixture 以显式 `epoch` 参数注入并标注为合成补充。
- 建议 #63 正式公共事件信封统一身份字段名与时间字段命名。截至本提交
  #63（integration/63-api-contracts）尚无提交，此反馈先汇总在交付
  报告；#63 有提交后可经 `git work relay report` 登记。

## 边界

模拟为单进程内存演练，合成单账户、顺序注入故障。未覆盖真实数据库原子性、
持久化重启、跨进程崩溃、撤权传播延迟、真实工具或 UI。发现跨域契约问题经
`git work relay` 反馈给 #63。
