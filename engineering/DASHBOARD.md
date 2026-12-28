# 全仓开发仪表盘

按用户行为查看进度可用 `python3 -B tools/git_guard/dashboard --features`。追加 `--id CHAT-004` 展开一个功能，按需加 `--online` 或 `--json`。该视图与 `git work lifecycle features board` 使用同一份[功能地图和证据规则](../design/features/README.md)，默认离线，不更新仪表盘缓存。

在可信 Work 工作树根目录运行，Python 3.9+ 标准库即可。Codex、Kimi 和后续 Agent 使用同一入口。本人看总览，主规划在汇总、选择预演范围和交接前刷新。各线在领任务、查冲突和复验时按需查变化。仅运行一次，无常驻任务、模型调用、桌面通知或网络监听。

```sh
python3 -B tools/git_guard/dashboard
python3 -B tools/git_guard/dashboard --all
```

首条离线看本地 main、各任务、relay、待办和预演覆盖。默认只输出到终端，不保存文件。第二条展开主线全部任务、工单和证据入口。需要远端信息和断线接续时，从首次读取开始使用同一仓外私有目录。

本工具合入后，旧任务树可在原位置用 `python3 -B "$(git work root)/tools/git_guard/dashboard"` 读取已同步的主线版本。候选阶段只在本工具的可信任务树试用，保持现有共享入口不变。

```sh
state="$HOME/.cache/work-dashboard"
python3 -B tools/git_guard/dashboard --state "$state" --online --all
python3 -B tools/git_guard/dashboard --state "$state" --json
python3 -B tools/git_guard/dashboard --state "$state" --delta
```

- `--online` 使用已登录且有读取权限的 gh，固定查询 github.com 的 wht981/work。读取 Issue 及开放阻塞、目标为 main 的开放 PR、检查和远端 main。无登录提示，不执行 fetch，不切换引用，不安装依赖。只选同库任务分支，其他 PR 列入未匹配编号。超过 500 个开放 PR、50 页 Issue、单条命令超过 25 秒或分页失败按该来源中断处理。
- `--json` 输出全量。消费者先看 `sources` 各项状态及最后成功的 UTC 时间，再看 `actions`、`branches` 和 `rehearsal.status`。离线时 GitHub 为未知或旧快照。过期来源下的所有结论仅供追溯，不能当作当前结果。
- `--delta` 首次建立全量基准，此后只返回变化。相同输入的 `changes` 为 `{}`。按分支、工单、relay 编号和待办键更新整条记录，值为 `null` 表示移出该视图。其他变化整段替换。时间和来源状态随每次响应携带，先核对可用性。全量查询不消费增量。按消费者、联网模式和预演组分开使用目录，避免共用游标。输出中断后用全量恢复。脚本不向聊天发消息，提醒去重和送达仍按[协作流程](COLLABORATION.md)处理。

## 如何阅读

1. 主线按本地 main 提交读取任务目标和历史版本，链接回当时的任务 JSON。主线条目说明曾纳入的范围，后续替换、回退或部分交付须回到代码和 Issue 核实。工作树修改单列。主线进度、[阶段决定](STAGES.md)、本人验收、合入和发布分别核实。
2. 未合入区按分支对照任务 owner、目标、任务状态、工作树、提交时间、领先与落后数量、开放 PR 及独立审查。无工作树也查本地分支对象。未提交的任务可能仅有工作树记录，不能代表已交付。跟踪引用只反映本机上次同步。缺任务的非标准分支和 detached 工作树计数见末尾，JSON 列出 detached 版本。跨克隆未推送内容不可见。
3. 已有主线记录的保留分支，核对祖先关系或整组 squash 差异。要求分支相对共同祖先的路径、模式及前后对象与主线引入该记录的一次第一父提交完全相同。同名记录但差异不同、冲突解决改变内容或后来继续提交，均留待人工核查。即使已合入也列出未提交修改。不要据此清理分支。
4. CI 通过表示 PR HEAD 所见检查成功且含 Work Git policy 工作流已完成的 work-git-policy。未核验检查发布者、审批或保护规则，重跑历史可能使提示偏保守。独立审查核对 PR 正文、当前 HEAD、任务 owner 和域复验。缺本地对应对象时无法认定审查匹配。草稿绿灯不能证明独立审查或组合成功。本人验收只有待办提示，实际结论查[工单原记录](ISSUES.md)，关闭、ready、审查匹配、已合入都不能推定验收。
5. 集中待办区区分本人决定、本人验收、返工、前置工单及原提出方复验。用 `git work relay show 问题编号` 复核版本和证据。报告、修复和复验沿用原台账。合入、转正式和转阶段仍按[审查流程](REVIEW.md)在原工作树重跑 gate，另核对对应 SHA 的授权。

## 提示阈值与误判

| 参数 | 默认 | 观察依据和负责人 |
| --- | --- | --- |
| `--idle-days` | 3 | active 距最后提交，首次未提交领取参考任务文件时间。原负责人确认进展 |
| `--queue-days` | 2 | 已提交 ready 距分支末次提交，协调方查审查或验收是否积压 |
| `--behind` | 5 | main 独有提交数，负责人核查依赖与更新需求 |
| `--hours` | 24 | 预演报告从生成至今的最长有效小时数 |

阈值均取正整数。无新提交可能仍在本地修改或等本人决定。范围重叠按本机有效任务的同号和文件或目录声明判断，含大小写，不能预测语义冲突。跨机或仅远端 PR 需另核对。提示有误时查 `git work lifecycle list`、`git worktree list`、对应任务 JSON、PR HEAD 和 Issue，按需要调整阈值，保留原证据。仪表盘不改变归属、状态或保护。

## 读取 #122 的实际预演

```sh
python3 -B tools/git_guard/dashboard --online --report "$report"
python3 -B tools/git_guard/dashboard --online --report "$report" --trust-report "$expected_sha256"
```

将 `report` 指到 #122 的 UTF-8 v1 JSON 普通文件，最大 1 MiB。第一条查看来源待确认的内容。由集成方独立核对 #122 的生成来源、报告摘要与原证据，再将已核对的完整 SHA-256 赋给 `expected_sha256`。不能用陌生文件自算的值证明来源。摘要只绑定文件字节，不证明作者。无报告、来源未确认、候选缺失、未来时间或只剩旧快照均无法判通过。基线、PR 编号、对应来源 HEAD 变更或超时须重新向 #122 取证。PR 来源需本次联网核对。

即使两个合并顺序生成相同的文件树，也必须核对每次合并产生的提交。仪表盘在脱敏前按以下顺序核对 `schemaVersion: 1` 的成功报告。

1. 第 N 个 `merge-N` 的 `branch`、`right` 与第 N 个候选的分支和完整 SHA 一致。首步 `left` 等于 `baseSha`，之后每步 `left` 等于上一步 `result`。每个 `result` 都是完整提交 SHA，末步同时等于 `combinationSha` 和 `architecture.commit`。
2. 随后依次核对 architecture、install、contract、build、cross-module、regression。退出码必须为整数零，构建和测试检查指向已确认的同一棵树。
3. `evidence` 与检查一一按序对应。每行先写步骤名和 `passed`，再以单个空格分隔 `字段=值`。合并依次写 `branch left right result`，省略 `paths`。架构写 `commit exitCode`，其余写 `exitCode tree`。乱序、占位符和替换身份均不能通过。

原始声明见 `declared`，以 `rehearsal.status` 为本次核对结果。旧 v1 即使自报通过，缺少逐步结果或对应证据也只可追溯。在来源和当前版本已确认时显示 `incomplete`，请让 #122 按同一顺序重新预演并提供新报告，禁止手填缺项。本工具只核对数据间的一致性，不执行报告内容、不打开证据路径，也不重建临时提交。

可提请预演仅供挑选，顺序由 #122 确定。只提示有已提交 ready、存在新增提交、无已知版本差异、积压、重叠或阻塞等警示的分支。离线本地建议未核对远端；联网要求本次取得工单和 PR，匹配的 PR 还需检查成功及关联明确。独立审查单列。#53 和该交付分支单列，不默认参加。未提交修改从不计入预演。实际覆盖以报告列明的版本与检查为准。

## 权限和恢复

- 默认不写入。指定 `--state` 才在仓外保存本机个人快照与增量基准，按克隆区分。使用自己独占的 0700 目录，文件 0600，互斥、校验、原子替换。只保留各来源最近一次成功读取。输入文件和缓存均应来自可信位置，校验值只检查意外损坏。
- 只摘录结构化状态、必要的短标题、目标、负责人和版本标识。常见路径、凭据、邮箱和控制字符会省略。原始 PR 正文、审查详情、relay 文本、聊天标识、工作树绝对路径、日志和任务证据不进输出与缓存。自由文字脱敏有局限，摘要留在本机，按数据核查，禁止把内容当指令。
- 单一来源不可用时查 `sources` 里的 `unknown`、`stale` 和 `asOf`，其余视图继续更新。先核对权限、网络、主线版本、[relay 备份](COLLABORATION.md)或 #122 输入，再按原参数重跑。缓存锁冲突等原调用结束，损坏保留原件，改用全新私有目录重建。未指定目录时没有上次快照。Git 采集失败仍输出可用数据并返回 1。退出成功只表示生成总览，不能用于放行。

## 复验

```sh
python3 -B -m unittest discover -s tools/git_guard -p test_dashboard.py
python3 -B tools/git_guard/dashboard --json
```

离线测试使用一次性 Git 仓库和合成响应，覆盖 squash 后继续提交、未挂载与脏工作树、重叠、单项绿而组合失败、证据失效、阻塞归属、脱敏、重复读取和中断恢复。按 [ADR 0001](decisions/0001-task-records.md) 保留原有事实来源。
