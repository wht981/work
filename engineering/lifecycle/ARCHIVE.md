# 分支归档与恢复

[#180](https://github.com/wht981/work/issues/180) 给 [#174](https://github.com/wht981/work/issues/174) 提供只读预演。工作树、本地分支、远端分支分别判断。关单或合入都不授予删除权限。真实仓库没有执行或恢复开关。

## 用一个分支核对

合入分发入口后运行以下命令。省略分支时按 Work 任务分支命名规则盘点，非任务分支、主线及 detached HEAD 留给全量清单。离线默认保留现场。

```sh
git work lifecycle archive --online --branch feature/163-swarm-coordination
git work lifecycle archive
git work lifecycle archive --drill
```

未合入时，在任务树根目录直接调用候选模块。只在可信副本运行。在线选项仅向固定仓库读取 PR 与分支，不更新 Git 引用。

```sh
python3 -EsB -c 'import sys; sys.path.insert(0,"tools/git_guard"); from flow.archive import command; sys.exit(command(sys.argv[1:]))' --online
python3 -EsB -m unittest discover -s tools/git_guard -p test_archive.py -v
```

## 判断方法

1. 比对本地主线与 GitHub 的 main。用同仓库原分支、PR 原 HEAD 和合入 SHA 核实主线可达性。对照原 HEAD 相对合入前主线共同祖先的完整改动与主线落点相对第一父提交的改动，含文件模式、路径和完整对象号。无需提交标题带 PR 编号。再核对原提交、合入时及当前 main 的同一任务记录。对象缺失、历史歧义、补丁不同或缺少合规 PR 关联均无法确认完整交付。
2. `squash` 表示补丁吻合且原 HEAD 并非主线落点祖先，`merged` 表示原提交可达。首行 Refs 对应 `partial`，沿用原工单继续核对。合入后追加为 `post_merge`，分叉为 `diverged`。关闭未合入的 PR 仅标记 `closed_unmerged`，放弃仍要本人确认。最近提交和 PR 更新时间只用于 90 日未动提示，不能证明分支无人占用。
3. `localOnly` 计算本地主线及线上同名分支都不可达的本地提交数，未检查其他副本。按工作树锁、未完成 Git 操作、变更、未跟踪及忽略文件、未决反馈、开放 PR 和当前版本判定阻塞。仅报告计数与工作树路径摘要。忽略目录按 Git 的匹配条目计数。未知、离线、部分交付或独有成果均须保留现场。
4. 每个对象分别给出 `objects`。缺失为 absent，无法核实为 unknown，禁止处理为 blocked，部分交付仅保留为 keep。archive_first 表示仍需建立恢复锚点，worktree_first 提示本地分支仍有工作树。仅当 `refs/archive/work/分支/完整提交号` 完整名称精确匹配且直接指向原版本才考虑 recoverable。子引用、符号引用及其他版本均不满足，隔离演练也按同一标准核对。仍须人工核对真实占用、备份可靠性和恢复演练，逐对象重新取证并授权。`plan` 是观察摘要，不能当作授权。检查期间可能并发写入，结果不提供锁。

## 隔离演练和失败恢复

`--drill` 不接受分支、外部路径或在线参数。只在自建临时库创建工作树、裸库和恢复引用，使用 [单次授权](../../tools/git_guard/flow/permit.py) 的内存规则，为每个动作和对象分别生成合成许可。操作前核对原版本及恢复锚点，先在临时日志写入对象、预期版本、责任方、许可和未知状态。每次操作故意丢弃回执，重读日志和实际引用，比对期望后才继续。重复消费许可须拒绝。按远端、本地、工作树的顺序重建，核对提交、Git 树、文件内容和干净状态。演练结束输出归档记录，临时库销毁。

临时日志只用于演练中的接续，不提供真实持久化恢复。真实结果不明时停止，保留原引用、原工作树和操作记录，由负责人核对当前状态、备份与授权后另行决策。未验证断电、真实远端写入或真实回收。任何真实应用均需另立交付并授权。
