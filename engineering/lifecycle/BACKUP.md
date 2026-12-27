# 分支同步与备份交接

[#178](https://github.com/wht981/work/issues/178) 检查当前任务工作树。真实项目仅预演。命令没有指定写入目标、推送或同步真实分支的参数。仓库全量盘点和短命令分发归 #177。

## 核对当前任务

在有任务记录的工作树根目录使用。主线包含 #177 与 #178 后可运行第一组命令。

```sh
git work lifecycle backup
git work lifecycle backup --online --json
```

候选评审只在可信副本使用独立入口，不从任务分支重装规范。将末尾的参数换成 `--online` 可实查同名分支。默认不联网。

```sh
python3 -EsB -c 'import sys; sys.path.insert(0,"tools/git_guard"); from flow.backup import command; sys.exit(command(sys.argv[1:]))' --json
```

- 先看 `attention`。它列出脏树、未完成操作、依赖异常、未核实的工单与规范等。列表为空也不授予权限。
- `head` 是当前提交，`base` 是领取起点，`main` 是本地主线，`policy` 是运行本工具的规范版本。独立入口显示 candidate。远端主线与本地主线不一致时，合并预演仅代表本地版本。先核对[规范同步](../SYNC.md)和[Git 流程](../GIT.md)。
- `impact.sync` 的 ahead、behind 是相对本地主线的提交数。task_paths、upstream_paths 和 overlap 对照共同祖先，since_start 保留领取后主线变化。dependencies 核对前置提交是否已进入领取起点。risk 沿用[第一阶段](../LIFECYCLE.md)静态提示。合并树只在新的临时对象库产生，Git 不支持 merge-tree 所需参数时结果为 unknown。没有文本冲突仍需复验行为。
- `remote.source` 区分 tracking、github 与 unknown。tracking 只读本地缓存，backup.tracking 供参考。只有显式在线查询才报告实查状态。命令通过已有 GitHub CLI 登录对固定仓库执行 GET，要求 origin 读取与推送地址均指向本仓库。未取回的提交对象、离线或证据矛盾不能当作无分支。
- `task`、`owner` 和 `next` 指向接续点。按原任务记录核对证据和未测项。relay.pending 列出待查反馈编号及版本，不含聊天标识或反馈正文。取证期间任务版本或反馈变化需重跑。实查结果仅代表查询时刻，多次查询不构成远端事务。

| backup.state | 含义与后续操作 |
| --- | --- |
| no-remote | GitHub 未找到精确同名分支。先确认本人是否授权首次备份。 |
| local-only | 远端是当前提交的祖先，本地还有未备份提交。核对差异和授权。 |
| backed-up | 远端 SHA 与当前提交相同。停止重复推送。工作区草稿仍只在本地。 |
| remote-ahead 或 diverged | 远端领先或已分叉。保留双方现场，先核实来源，不强推。 |
| unknown | 证据缺失。回读远端和原操作结果，不推断失败，不自动重发。 |

## 中断与恢复

1. 建工作树后未交接时先查 [Issue](../ISSUES.md)、开放 PR、[任务记录](../OWNERSHIP.md)与现任负责人。同一克隆的 start 持锁互斥。记录已存在就从原文件接续。远端已领取但本地记录缺失时先按 Issue 恢复流程核对归属。离线演练不证明跨克隆互斥。
2. 有冲突、脏树、依赖变化或授权不明时保留原提交与未提交内容。同步须由持有者按本人授权处理。新提交重新核实差异、测试、[原方反馈](../COLLABORATION.md)及[独立审查](../REVIEW.md)。需要回退时保留历史，另走获准的回退变更。
3. 真实备份须由集成方另核工单、动作、本人依据、有效期、主线和候选 SHA。只允许同名非强推。中断后先以原候选 SHA 对照同名分支。已一致则结束，不一致或未知则停止，保留原记录。当前工具不会读取或消费真实授权。

## 演练和复验

```sh
python3 -EsB -c 'import sys; sys.path.insert(0,"tools/git_guard"); from flow.backup import command; sys.exit(command(["--rehearse"]))'
python3 -EsB -m unittest discover -s tools/git_guard -p test_backup.py -v
```

演练只接收固定合成样例。每轮新建并清理私有目录，隔离 Git 配置，仅允许本地文件传输。两个离线 start 同抢一单，胜者中断后从原记录继续。落后 12 次的文档改动可合并并保留双亲。只落后一次契约变更时，旧样例无法通过新约束。另测未授权、版本变化、脏树及文本冲突均停止。独立的临时裸仓模拟同名备份，送达后丢弃回执，再读两次确认 SHA，发送次数应为 1。模拟不代表真实 GitHub 交付、网络超时、审核授权或用户验收。
