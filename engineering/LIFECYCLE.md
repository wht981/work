# 分支生命周期 · 开工与交接

[父项 #174](https://github.com/wht981/work/issues/174) 的[第一阶段 #175](https://github.com/wht981/work/issues/175) 已提供开工与交接入口。分支的创建、备份、合入和恢复仍按 [Git 规范](GIT.md) 操作。此页按需查阅。实际版本以 `git work root` 为准。

## 第二阶段 · 按任务查看

先用 [inventory 盘点分支和工作树](lifecycle/INVENTORY.md)，按需查看同步、集成或回收的适用条件。下列入口分别随对应交付进入主线。未安装的子命令会停止，不能借此跳过检查。同步规范只更新工具，保留任务代码和未提交内容。

| 命令 | 负责工单 | 目的 |
|---|---|---|
| git work lifecycle inventory | [#177](https://github.com/wht981/work/issues/177) | 查看归属、远端覆盖及变化 |
| git work lifecycle backup | [#178](https://github.com/wht981/work/issues/178) | 查看同步、备份与接续条件 |
| git work lifecycle queue | [#179](https://github.com/wht981/work/issues/179) | 检查依赖、送审与集成顺序 |
| git work lifecycle archive | [#180](https://github.com/wht981/work/issues/180) | 分开预演工作树、本地分支与远端分支的归档和恢复 |

真实项目仅只读预演。写操作仅在各自的临时仓库或合成环境演练，不代替后续逐项授权。

## 找到相邻任务

```sh
git work lifecycle list --brief --guide --scope core/src/chat/
git work lifecycle list --issue 151
```

范围索引中的数字表示实际路径数。可多次给出 `--scope`。按仓库相对路径比较目录、文件及父子关系，命中的其他分工、同号或互相重叠的分工均展开。已领取时自动纳入当前任务范围及本地修改。尚未领取时要带上拟改的路径。歧义或异常查完整的 `git work lifecycle list`，原 JSONL 和领取时的完整冲突检查保持不变。导航可指定 `--guide review`、`policy`、`backend`、`design` 或 `release`，实际变更涉及其他领域时叠加相应约束。

## 记录检查和接续点

在任务树按[质量规范](QUALITY.md)选择检查。可用以下包装命令直接执行原检查并记录结果，同一版本无需为记录再跑一遍。

```sh
git work lifecycle check policy
git work lifecycle check quality
git work lifecycle evidence
git work lifecycle finish --evidence auto --risks "填写实际未测与例外" --next "填写实际下一步"
```

`policy`、`quality`、`backend` 对应 `git work test`、`git work quality`、`git work backend`。`lint` 运行 `npm run lint`，`records` 运行 records 库离线测试。保留原退出状态。只记录干净的已提交版本。无记录的专项测试可沿用原先的 `--evidence` 文字说明。自动摘要绑定交接前版本，不能为之后的提交作证。提交交接记录后在实际 HEAD 再核查。

```sh
git work lifecycle evidence --online --json
git work relay gate
```

本地结果只存在公共 Git 目录的 `work-measurements`，按分支和检查项保留最近一次观测。提交、树、主线、规范、工作区或命令变化会标过期或未知。`--online` 只读查询 GitHub 的 PR、最新对应运行和必需检查。来源不明、离线、缺项时保持未知。`--json` 给出来源、路径、测试命令和反馈版本。复核和本人验收仍取[独立记录](REVIEW.md)。本机观测不能用于 CI 复用。

## 判断影响

按路径、变更行、相邻声明和模块范围取最高级别。L0 普通文档，L1 域内实现，L2 公共接口、依赖或跨域，L3 权限、迁移、执行、保护规则或信息不足。只作检查提示。静态规则可能误判，遇到未识别的行为影响按更严格路径复验。

同步后给 `evidence` 加 `--previous` 和同步前完整 SHA。分别核对任务起点、补丁和上游差异，保留复核要求。即便补丁一致，主线改变公共接口或权限仍需复验。任何级别都不能省略当前版本的独立审查、原提出方签回、CI 或本人授权。

## 核对本人授权

仅绑定主规划会话在干净的 main 上使用 `git work lifecycle permit --help`。先核对本人原话明确指定的工单、动作、版本及期限。引用必须能回查原消息，不复制聊天内容或凭证。每项只绑定一个精确版本。扩大范围、无法确认期限、只有计划同意或缺少原始依据时停止。

- `record 编号` 需要 `--issue`、`--branch`、`--action`（push、draft 或 merge）、`--base`（主线完整 SHA）、`--head`（候选完整 SHA）、`--expires`（Unix 秒）和 `--user-reference`（本人消息或审批编号）。这些参数只登记已经获得的授权。
- `check 编号` 与 `consume 编号` 重传工单、分支、动作和两个 SHA。重新核实执行单、任务依赖、归属、工作树、远端和 PR。只在所有[放行条件](REVIEW.md)另行核实后消费。版本、归属、依赖、工单或 PR 更新时间变化时重新核对。`revoke 编号` 撤回未消费项。
- 引用与动作组合只能使用一次。原子写入本克隆公共 Git 目录下 `work-relay/permits.json`。丢失、结果不明或中断时停下核对记录和远端事实，禁止重放。无跨克隆互斥，不能自动认证本人或代替真实授权。命令不会推送、建 PR 或合入。集成队列留待第二阶段。

## CI 重跑与回退

[工作流](../.github/workflows/git-policy.yml) 在 PR 事件上总用基线规则核对工单和范围。正式 PR 还检查当前版审查和 relay 回执，草稿不能凭 CI 获得合入资格。同一 PR 和 HEAD 串行调度。主线推送始终全量验证。最终 `work-git-policy` 要求两项前置任务均成功。

复用仅接受 24 小时内同仓、同一 PR 和工作流、同基线、同 HEAD、同合并树、同锁文件、规则、运行环境和工具版本的原始全量成功记录。仅用受信基线脚本读取 GitHub 运行和步骤结果。重复使用不能延长原始有效期。首次上线、修改保护工具、重试、缺项、失败或信息矛盾都全量执行。无需上传本地结果。

怀疑漏检时暂停整合，在 GitHub 重新运行全部作业，核对全量步骤。保留任务记录和分支。需回退工具时按授权另开回退变更，走全量审查，不改主线保护。详见[样本与复跑](lifecycle/MEASUREMENTS.md)。
