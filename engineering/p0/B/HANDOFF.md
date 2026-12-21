# P0-B · 工作记录与判断 · r1

```sh
python3 -B /Users/hotan/.codex/worktrees/p0-b-records/work/engineering/p0/B/replay.py
```

[工单 #7](https://github.com/wht981/work/issues/7) · 分支 `p0/7-b-records` · 基线 `e0341d11ca1b000a43853b5f1812c8a70ca1d73e`
工作树 `/Users/hotan/.codex/worktrees/p0-b-records/work`。交付目录为本树的 `engineering/p0/B/`。仅用 Python 标准库和 SQLite，查询需要 JSON 运算符 `->>`。演示每次新建内存库，无外部调用。

## 如何验收

[实测输出](output.txt) 与下表一致。先看前三步，再看末尾独立的纠正演练。所有人物和决定均为[合成输入](scenario.py)。

| 操作 | 应看到的事实 |
| --- | --- |
| 重放开场 14 个事件两次 | 回执相同。前端 work 只有一个待决定问题，短消息建议发送，长文建议换行。另一个前端 other 没有待决定项。调查员接手后断线，执行结果未知。 |
| 本人在 C 试用并接受 | 待决定归零。C 有人工接受记录，自动测试无证据。 |
| B 的测试迟到 | 只有 B 的输入法测试通过。A 仍退回，C 的查询结果逐字段不变，runB 仍待核对。 |
| 纠正刚才的判断，撤回 editor | 同一问题重新待决定，旧判断仍可追溯。仅 editor 依据显示已撤回，另一份仍可读。 |

## 模型和取舍

[建表与查询视图](schema.sql) 只有两张表。[回放脚本](replay.py) 在同一事务中验证引用、写入回执、保存或删除证据正文。同一事件标识和相同规范化内容返回原序号，内容冲突整批回滚。序号表示本地受理次序。事件需先有被引用的对象，未知引用拒绝，补齐后可重放。

- `events` 记录稳定标识、项目、类型、内容摘要及引用。委托写责任方、范围和交还条件，一次受理产生一条独立尝试。只有同一尝试的核对事件能解除断线未知。版本可以来自手选导入，没有本地尝试也能成立。
- 项目标识与产物共同定位当前版本。新增版本核对上一版，判断核对当前版本与前一次判断。报告按显式问题标识归组，意见逐条保留。历史查询以判断的受理序号为界，只能说明当时可见哪些材料。
- `bodies` 单独保存意见、测试结果和依据。撤回按项目与证据来源删除正文并拒收新证据，留存引用、回执摘要和本人判断。无派生缓存。重放旧回执不会恢复正文。此处只验证逻辑删除，未验证磁盘安全擦除、备份或外部副本删除。
- 两表便于小样本验证，代价是事件引用依赖单写入者校验，视图会扫描历史。没有测大数据量、并发写入、进程崩溃或旧库升级。每次尝试仅演示一次断线与核对。样例未做正式迁移、窗口、来源同步、真实客户端或授权派发。

## 给 00 的最小读写建议

可信进程先限定项目、账户及用途，按来源和外部对象生成稳定标识，显示名只用于展示。以下为建议，界面不直接传 SQL、任意事件或自报身份。基于同一问题和版本展示分歧，避免让人对两份报告重复决定。

| 入口 | 输入与返回 |
| --- | --- |
| `inbox(projectId)` | 同一快照返回待决定问题、版本、等待原因、前次判断标识，另列未知尝试、最后核实时间和原因。对应 pending 与 unknown。 |
| `inspect(projectId, artifactId, versionId?, judgmentId?)` | 省略版本时找当前版。返回确切版本、是否当前、人工判断、逐条自动测试、问题及可展开的来源和依据。历史回看保留撤回标记。对应 current_version、status 和 evidence。 |
| `importSelected(requestId, selection, expectedPrevious)` | 可信入口核对选定材料范围、来源、外部对象、版本和可选尝试。仅明确切换版本时校验前一版。迟到测试只追加到指定版本。 |
| `judge(requestId, questionId, versionId, priorId, verdict, reason)` | 本人提交，纠正时带原判断标识。过期拒绝并重新读取。人工接受不产生发布许可。 |
| `withdraw(requestId, projectId, sourceId)` | 先停用该范围的新读取，再清理证据正文、索引与缓存。返回清理范围和无法代删的副本说明。 |

写入成功返回稳定回执。标识内容冲突、引用不符、过期或撤回均明确拒绝，零外部执行。00 可以先接手选 C、重复导入和迟到 B。02 再验证拆分问题、暂缓与更大规模的索引方案。

## 验证与接续

在专属工作树根目录运行，实测 Python 3.9.6、SQLite 3.51.0。

```sh
python3 -B engineering/p0/B/replay.py | diff -u engineering/p0/B/output.txt -
python3 -B -m unittest discover -s engineering/p0/B -v
TMPDIR="$PWD/engineering/p0/B" PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s tools/git_guard -v
python3 -B tools/git_guard/quality.py
```

输出无差异。[12 项断言](test_replay.py) 通过，含首次外部导入 C、相反意见、拒绝串项目与过期写入、失败回滚、重开重放、完整性及外键检查。首次正向隔离样例沿用了错误项目标识，触发拒绝，修正输入后通过，反向拒绝仍覆盖。仓库保护测试 24 项通过，质量检查通过，根工程尚未创建，未运行应用检查。

**需要本人决定**　无阻塞决定。两表方案只用于验证数据边界。

**本人反馈**　r1 待独立审查、待本人验收。未收到实际反馈。

**交接**　下一位按提交复跑上面命令，优先核对 test_accepted_c_never_inherits_b_test 和撤回后重放，再由 00 评估接口。无已知本地阻塞。
