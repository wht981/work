# 盘点本地成果和远端覆盖

[父项 #174](https://github.com/wht981/work/issues/174) 第二阶段的[只读盘点](https://github.com/wht981/work/issues/177)从仓库根目录运行。适用于在手工整合前找未备份的成果、确认 PR 版本以及给定时检查提供增量。保留现有[生命周期流程](../LIFECYCLE.md)。

```sh
git work lifecycle inventory
git work lifecycle inventory --online
git work lifecycle inventory --online --branch research/23-task --json
```

本地扫描所有分支、附属工作树、已登记的 detached HEAD 和 origin 跟踪引用。工作树用稳定的本机路径摘要区分，未在输出中列出个人路径、文件名或内容。用 `git worktree list` 按分支或提交定位。无工作树的分支同样查提交中的任务记录。`mainDelta` 为本地 HEAD 相对本地 main 的领先与落后。仅有远端版本时按远端提交计算。`committed` 是提交时间，`recorded` 是任务记录的本地修改时间。工作树 `modified` 是当前改动文件最近的修改时间。时间均为 UTC。时间与落后数量不能证明任务废弃、同步安全或没有冲突。

## 怎样判断

- 默认离线。`cachedHead` 仅代表本机记录。`--online` 才只读查询本仓库 origin 的分支与 GitHub 开放 PR，外部 PR 单列。不会 fetch、改工作区或引用。`remoteDelta` 对照同名分支，`upstreamDelta` 对照 Git 实际配置的上游。未配置上游不代猜。无本地对象、远端不可用或数据缺失会显示 `?` 或 `null`。缺少远端快照时不能推断备份或删除。
- `unpublished` 是该 HEAD 可达且所有 origin 分支均不可达的提交。包括无工作树的分支及 detached HEAD，不含只在暂存区或未提交的内容。汇总按提交去重。同名远端落后不等于提交未备份，其他分支也可能包含它。浅克隆或缺少计算所需的对象时保留未知。远端标签和其他仓库不计入覆盖。
- `integration` 复用 #123 的祖先与主线首父补丁对照。`squash` 只说明补丁匹配，`at-main` 只说明指针相同。`prs` 保留开放 PR 的版本和更新时间。检查是否能安全归档还需查原始 PR、追加提交、工作树占用、忽略文件、恢复证据和授权。`next` 是调查建议。盘点不消费授权。
- 引用、上游配置、工作树挂载或观测期间远端分支变化会要求重新盘点。工作区与开放 PR 是逐项采样，无法锁住其他会话。重复挂载同名分支等歧义会报错。任何后续操作前都要再查真实版本和现场。

## 增量

```sh
snapshot_dir="$(mktemp -d)"
git work lifecycle inventory --online --json > "$snapshot_dir/first.json"
git work lifecycle inventory --online --since "$snapshot_dir/first.json"
```

第二条命令成功且没有输出表示观测项无变化。变化包含来源降级、主线变化、新增、修改或消失的记录。`--since` 只接受此前完整 JSON，拒绝分支子集、增量结果、符号链接和校验不符的输入。校验仅发现意外损坏。比较的是可观测状态、Git 文件状态、大小和修改时间，不逐个读取文件内容，不保证发现保持所有元数据不变的改动。快照由调用方保存在仓库外的私有目录。切换游标前核对来源与结果。本单不修改现有每日任务，不发送消息。

## 验证和回退

```sh
python3 -B -m unittest discover -s tools/git_guard -p test_inventory.py -v
```

隔离 Git 样本覆盖 detached、同名远端落后、分叉、无工作树和远端独有分支、忽略文件、跨分支覆盖、快照变化与不变、缺对象、来源异常、外部 PR 同名及读取前后索引与引用一致。另用合成图重现 `b064761` 的 46 个头、24 个已包含、52 个独有提交和三个各领先 1 的分支。历史数字不作当前结论。出现异常时停止依赖本次输出，保留上次快照，按主线规则重新执行。不会清理任务。
