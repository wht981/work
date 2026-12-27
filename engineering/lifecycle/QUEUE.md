# 送审与集成队列

[#179](https://github.com/wht981/work/issues/179) 只提供下一步建议。真实仓库没有提交、建 PR、合入或消费许可的入口。集成方须逐单执行[独立审查与合入](../REVIEW.md)，任何一次合入后都要按新主线重建队列。

## 先查顺序，再核对同一批次

在可信树根目录执行。以下分支是示例，请替换为已领取的本地分支。候选单独复跑用 `python3 -IB tools/git_guard/flow/queue`。主线包含共享入口和本模块后，改用 `git work lifecycle queue`。

```sh
python3 -IB tools/git_guard/flow/queue --local test/1-left test/2-right
python3 -IB tools/git_guard/flow/queue --local test/1-left test/2-right \
  --after test/2-right=test/1-left --state "$STATE"
```

沿用 [#122 组合预演](../REHEARSAL.md) 的本地分支列表、顺序和可重复的 `--after 子分支=前置分支`。依赖还包括记录内的基线、depends 和候选祖先。waves 是可同时复验的批次，只有首项可作为当前主线的下一候选。缺对象、循环或依赖未入选时先修正输入。独立分支可另取一组重新预演，不能挪用旧组合的结果。

STATE 指向操作者在工作树外创建的私有预演目录。队列按原工具核对归属、校验和、工具版本、基线、顺序、每个提交及依赖，在临时对象库重新计算合并链和树，不运行候选程序。只接受本地来源的完整通过报告。不得读取他人提供的状态目录。校验和不能证明签发者身份。

- `text` 由作者修正文本冲突。涉及契约、构建或行为失败时，分别按 `contract`、`compile`、`behavior` 交对应模块复现。查看原 report.json 的 checks 和失败路径。
- `missing`、`stale`、`unknown`、`incomplete` 以及安装、架构失败均须停下。更换顺序、提交、主线或依赖后重新预演。旧结果保留作对照。
- 查看 rows 中的 SHA、前置项、阻塞及责任方。退出码 2 表示无可建议项或输入不完整。0 只表示有待人工复核的首项或合成演练执行结束。

## 核实线上依据

默认离线，不能凭本地报告放行。集成方从已同步的主工作树追加 `--online` 和可重复的 `--permit 分支=许可编号`。只核对已存在的[单次许可](../LIFECYCLE.md)。当前会话和许可不匹配、工作树不干净、未同步主线或本机无法确认记录时不建议合入。真实项目不会根据缺失的 PR 自动建单。

核对同仓工单、PR 实际分支和提交、是否草稿、唯一的 Refs 或 Closes、未完成子项、当前审查记录和反馈回执、原方阻塞复验、GitHub 必需检查、合并状态及未解决讨论。讨论截断、版本改变或来源不明均停止。审查记录只能确认格式和声明，不能认证审查人。检查和放行之间仍可能变化，执行前须复核实时状态及原始授权。

## 故障演练

```sh
python3 -IB tools/git_guard/flow/queue --simulate
python3 -B -m unittest discover -s tools/git_guard -p test_integration_queue.py -v
```

模拟仅用程序内置的虚构工单、审批引用、合成目标和时钟。草稿和合入分别核销一次。发出前登记，超时后只查原尝试，不能新发。目标端按预期 HEAD 核对，合入后检查对应主线提交的必需 CI、PR、工单关闭或保留状态。失败暂停，保留现场和原版本，修正另走新变更。测试用序列化快照模拟重开，未实现生产持久队列、跨进程互斥或真实操作恢复。
