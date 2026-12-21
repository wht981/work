# P0-E · 参考项目与多会话组织

## 交付版本与位置

- 工单 [#10](https://github.com/wht981/work/issues/10)，修订 E1，分支 `p0/10-e-references`。
- 基线 `e0341d11ca1b000a43853b5f1812c8a70ca1d73e`。工作树为 `/Users/hotan/.codex/worktrees/p0-e-references/work`。
- [阅读报告](README.md) · [运行反例](check_preview.py) · [任务记录](../../tasks/p0/10-e-references.json)

## 如何验收

```sh
python3 /Users/hotan/.codex/worktrees/p0-e-references/work/engineering/p0/E/check_preview.py
```

只需 Python 3 和 Git。预期对照组索引为空，反例增加一个意向条目，重复后条目仍在且提交与文件内容不变。实测与预期一致，退出码为零表示复现了风险。脚本在临时空仓工作，不操作当前仓库的索引。

打开报告，先点第一段下方的两个固定链接。对照 Orca 的按任务和按派发两种查法，再看 Claude Squad 未选中实例如何做摘要。验收重点是能解释为什么 B 的旧报告不能通过任务号寻找当时版本，为什么后台预览也要验证索引不变。最后核对共同场景中的同名项目、两份分歧、一项未知和返回草稿。

## 验证依据和限制

- 固定到 Orca v1.4.291 与 Claude Squad v1.0.20。Orca 浅克隆传输停滞，改用公开 GitHub Git Trees 与固定提交原始文件，按 Git blob ID 核对。Claude Squad 从标签浅克隆并核对 HEAD。报告中 97 处源码和文档行号链接对应 40 个文件，已逐项检查提交、路径和行号上下界。此为文件核对，未逐一在浏览器加载。
- Python 3.9.6，Git 2.50.1。上述反例普通模式与 `python3 -O` 均通过。另用 SQLite 3.51.0 内存表直接运行 Orca 的单条查询，四次检查返回无记录、B、C、C。复核时按报告表格建合成数据，查询取自链接中的 `getDispatchContext`。第三方源码和提取工具仅在隔离临时目录。
- `python3 -B -m unittest discover -s tools/git_guard -v` 通过 24 项。`python3 tools/git_guard/quality.py` 和 `git diff --cached --check` 通过，根应用尚未创建。质量脚本跳过 P0 Markdown，本目录相对链接、表格列数和代码围栏另行核对通过。提交后按 Git 规范运行 range。
- 两款完整应用、真实键鼠与焦点、真实账号、远程重连、并发锁和规模压测均未测。没有调用模型。状态与导航的端到端行为为代码推断，局部实验范围见报告。未验证 Work 成品。

## 本人决定与反馈

没有阻塞本轮的决定。三项取舍供 00–03 评估，未修改公共契约。E1 待独立审查，待本人验收，尚无本人反馈。

## 交接

下一位先按本页复跑，再对实际提交核对报告中的两条路径。00 可先用手选报告区分“查看这次”和“定位当前”，02 可用迟到的 B 测试核对版本归属，03 可将预览前后索引一致及断线后零重发列入检查。后续追加项目沿用报告的两张表。没有已知外部阻塞。
