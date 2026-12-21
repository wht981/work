# Work 会话协议

## 先定位

运行 `git status --short --branch`、`git worktree list`、`git rev-parse HEAD`。只读咨询和独立审查不改工作树，审查按 [REVIEW](engineering/REVIEW.md) 绑定实际提交。产品语义见 [共同用语](design/CONTEXT.md)。

## 运行前

所有会话默认后台执行。启动应用、测试、截图、浏览器操作或独立复核前，先读 [无干扰开发](engineering/QUIET.md)。Web 用无头浏览器，Electron 用隐藏窗口，需要独立浏览器交互时用 ego(lite) 专属 Space。不得抢占焦点、系统输入、剪贴板或个人标签页。只有本人明确要求查看时才启动可见预览。静默路径不可用时保留失败证据，继续其他验证。

## 写入前

1. 先读 [Issue 流程](engineering/ISSUES.md)，核对主工单、实际阻塞与开放 PR。每个写入分支绑定一张工单，使用 `类型/编号-主题`。用户指派既有工单时按约更新其进度标签，未获授权不新建或关闭远程记录。读 [Git 规范](engineering/GIT.md) 和 [任务归属](engineering/OWNERSHIP.md)。运行 `python3 tools/git_guard/guard.py doctor`。全新克隆从已核对主线安装。若有效规则与当前分支有差异，先核对主线版本，保留已有保护。
2. P0 读 [任务书](engineering/FIRST-WAVE.md)，其余工作查 [开发计划](engineering/DELIVERY.md)、相关 [ADR](engineering/decisions/README.md) 和已确认反馈。先用 `python3 tools/git_guard/lifecycle.py list` 查活跃分工。
3. 每个写入会话独占一个任务分支和工作树。主工作树只读或快进同步。按宿主要求从 main 创建并关联工作树，在新路径执行 `python3 tools/git_guard/lifecycle.py start --help`，按任务归属文档领取范围。接手已有任务读对应 JSON、提交、测试和未测项，保留他人的工作。范围冲突先协商，继续独立部分。

## 实现与交付

- 按 [质量规范](engineering/QUALITY.md) 测试。契约改变补 ADR 与兼容方案，迁移补恢复测试。修改保护规则需明确授权。在 [发布和回滚](engineering/RELEASE.md) 涉及的情形先核对目标、备份、恢复命令和独立授权。
- 暂存自己的任务记录和明确路径，检查暂存差异和敏感材料，按独立结果本地提交。P0 维护本目录 HANDOFF.md。停工前更新接续点，交付前执行 `lifecycle.py finish`，随提交保存实际证据、风险和下一步。回复给分支、SHA、可试入口、实测、未知和待决定事项。
- 禁止绕过保护、在 main 提交、擅改规则。未经授权不重写历史、强推、丢弃改动、删分支或工作树、接管其他会话、推送、创建远程记录、合并或发布。
- 获准后开草稿 PR。正文首行顶格写 Refs 加井号工单编号表示部分交付，或 Closes 加井号工单编号表示最终交付。Squash 正文保留 Refs 引用。按 [审查流程](engineering/REVIEW.md) 取得独立意见，不伪造审查人或验收。集成会话核对最新 HEAD、必需检查和本人对相应版本的合入授权，版本变化重新核对。合并不授予发布权限。
