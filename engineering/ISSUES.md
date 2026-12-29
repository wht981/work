# 用 Issue 管理并行交付

[项目总览](https://github.com/users/wht981/projects/1/views/1) · [待本人决定](https://github.com/wht981/work/issues?q=is%3Aissue+is%3Aopen+label%3Astatus%3Aneeds-decision) · [待本人验收](https://github.com/wht981/work/issues?q=is%3Aissue+is%3Aopen+label%3Astatus%3Aacceptance) · [可领取](https://github.com/wht981/work/issues?q=is%3Aissue+is%3Aopen+label%3Astatus%3Aready) · [里程碑](https://github.com/wht981/work/milestones)

Issue 记录目标、阻塞、本人反馈和验收。分支的任务 JSON 保存可重放的范围、基线、测试和接手点。PR 保存本次差异、独立审查和合入结果。每项事实有一个维护位置，其余位置引用编号或提交。项目表按里程碑分组，进度认准 Labels 中的 status 标签，模板自带的 Status 列独立于工单标签。

## 创建和分解

新增产品功能先按[功能地图](../design/features/README.md#正式派工)查已有依据和同目标 Issue，再决定接续或拆单。使用 `feature/` 分支，每张执行单以唯一的 `Work-Feature: CHAT-001` 这种首行绑定一个主功能，编号换成实际值。多个工单可以交付同一功能的不同部分，验收动作分别写清楚。新功能尚无编号时先在已授权范围登记并合入地图。模糊或延期的产品选择由本人决定。

规划方核对查重候选后再派工。GitHub 搜索、同号开放 PR 和工单状态在正式预检时读取，领取再查即时归属。实际 PR 检查用可信主线脚本核对工单首行与任务，合入前复查工单是否有改动。普通重构、文档、基建和原有工作线无需补这个首行。

纯讨论、只读审查和临时查询可以不建工单。要修改仓库时先搜索本库所有状态的 Issue，复用同一目标的未完成工单。新建远程工单需要相应授权。使用模板写明本人能执行的验收动作、边界和失败恢复。选择 P0–P4 里程碑与类型。缺陷和技术债另建 Issue，引用原任务和受影响版本。

大型目标作为 type:epic，按独立验收单元建子 Issue。父子关系用于聚合，只有确实无法推进时才设置 GitHub 的 Blocked by。前置代码合入后另用 start 的 --depends 指明实际主线 SHA。不要把未完成的可选接入设成整条路径的阻塞。

[实现 Epic 与设计工单](API-IMPLEMENTATION.md)分别验收。完整候选以部分交付合入后，汇总方核对独立审查和版本，将待本人验收的设计标为 acceptance。不要按 ready 误领已经交付的候选稿。Kimi 在同一克隆用[专属入口](KIMI.md)调用相同的领取检查。

派工前依[派工预留](OWNERSHIP.md#派工预留)在同一克隆独占工单。规划者不代领，执行者确认绑定后用原入口领取。返工沿用原聊天。

## 领取和接续

1. 在 [首批任务书](FIRST-WAVE.md) 或 [开发计划](DELIVERY.md) 找到所负责的 Issue。执行 `git work issues 6` 查看工单和阻塞，再读工单正文与评论。先检查活跃任务和开放 PR。
2. 独立工作树的分支必须为 `类型/正整数编号-主题`。固定任务使用 [指定分支](GIT.md)。其他示例为 `fix/42-ime-enter` 和 `research/71-editor`。同一时刻一个工单只由一个写入会话主责，可另开只读审查。接手续用原记录，不重新抢占。
3. 依 [任务归属](OWNERSHIP.md) 运行 start。工具从分支提取编号，在公共目录锁内检查本地范围与重领，使用当前 gh 登录验证 wht981/work 的开放 Issue、阻塞和 ready 状态，更新为 in-progress。只更新本人指定的工单。需要 GitHub CLI 和仓库 Issue 写入权限。跨克隆领取没有分布式锁，发现重复先协调，CI 拒绝同号并行 PR。
4. 离线时可用 --offline 仅准备本地记录，不声称远端已领取。联网后先确认没有其他执行者，再运行 `git work issues 6 claim`。远端领取成功但写文件中断时，核对现状后用离线模式恢复本地记录。不可用离线选项绕过送审检查。
5. 任务 JSON 的 issue 必须与分支一致。正常执行 git commit 时，Hook 自动补独立一行 `Refs #42`。错号、重复引用和提前关闭会被拒绝。推送和 CI 检查所有新增非合并提交。只读历史记录不回填。Squash 合并时把同一行保留在主线提交正文，PR 编号与 Issue 编号分别记录。

## 状态与权限

每项工作只保留一个 status 标签。使用 `git work issues 6 needs-decision` 可以显式设置特殊状态，参数换成真实编号和下表中的状态名。保留其他类型和业务标签。未解决的决定在 Issue 中写清候选、代价和影响，不能把授权推断为已同意。默认不向他人发消息。

| 状态 | 触发与责任 |
| --- | --- |
| backlog → ready | 新工单默认待规划。验收条件清楚、无阻塞后由规划会话标记 ready |
| in-progress | start 领取，或退回意见处理完后由原会话继续 |
| in-review | 草稿 PR 检查成功，等待独立审查。未推送时由执行者按实际情况更新 |
| acceptance | 当前 HEAD 已有独立审查证据且非草稿 PR 检查成功，等待本人验收 |
| needs-decision、changes-requested、deferred | 由对应会话明确设置。解决后主动恢复，自动流转不会覆盖这些状态 |
| blocked | 有真实阻塞。前置工单完成时重新查全部阻塞，最后一项解除才转为 ready |
| done | 仅 GitHub 已按 completed 关闭的工单。取消记录为 deferred，重开后重新分派 |

## 部分交付后继续

`Refs` 合入只交付本批范围。合入事件保留开放工单的当前状态，即使重放也不能覆盖后续分工。已有独立审查和正式检查的保留在 `acceptance` 等待本人验收。若仍在 `in-review` 或 `in-progress`，先对照最新 PR 的 HEAD、审查、检查与主线落点，证据齐全再由汇总方标为 `acceptance`。合入本身不代表本人验收。

有下一批工作时，规划方先写清剩余范围和验收动作，核对原会话已交还、没有同号在途 PR、阻塞已解除，再执行 `git work issues 42 ready`（替换实际编号）。原分支的归档和工作树回收另行核对。发现旧版误标时按上述证据逐单校正，不批量关单。

## 关联和关单

PR 正文首行顶格写 `Refs #42`（部分交付）或 `Closes #42`（最终交付），只选一条。其他关联用普通链接，不要写额外关闭指令。部分交付合入后工单保持开放，下一分支沿用同一编号。固定分工在原分支名后追加短横线和主题，继续受原目录限制。最终 PR 必须覆盖全部验收标准，核对本人针对当前版本的授权，再按 [审查规范](REVIEW.md) 合入 main。GitHub 自动关闭工单，验收记录附 PR、提交与本人实际结论。未确定时用普通引用。不要手工关联会导致部分交付自动关单的关闭关系。

必需检查使用主线的只读代码核对 Issue 和审查证据。标签写入由独立的 Work issue status 工作流执行，只检出主线，不运行 PR 代码。它根据已通过的 PR 检查、主线合入和 Issue 事件更新状态。工作流失败时先核对具体 SHA 与 GitHub 当前状态再重试。只改本库 Issue 标签，不自动批准、自动合并、派工或发布。
