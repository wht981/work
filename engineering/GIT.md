# Work 并行开发的 Git 规范

## 开工检查

在仓库根目录核对当前分支、工作树列表、基线和工作区。用 `python3 tools/git_guard/guard.py doctor` 核对生效的 Hooks。只读查阅无需安装。首次克隆时从已核对的 main 安装，规则更新后由集成会话在同步主线后重新安装。

```sh
git status --short --branch
git worktree list
git rev-parse HEAD
python3 tools/git_guard/guard.py install
python3 tools/git_guard/guard.py doctor
```

需要 Python 3.9+ 和支持 reference-transaction 的 Git。安装只改当前仓库的本地配置，把脚本复制到 Git 公共目录下的 work-hooks。所有关联工作树共用这份副本，切分支不会从任务目录加载另一份 Hook。独立克隆不继承本机配置。遇到现有其他 Hooks 或版本差异先核对来源，勿覆盖其他工具。不要在尚未验收的任务分支上更新共享副本。

## 领取范围

每个写入任务先核对 [主 Issue](ISSUES.md)，再按[任务归属](OWNERSHIP.md)运行 start，暂存分支专属的任务 JSON。下表为业务范围，任务 JSON 是唯一共同例外。固定范围自动带入，新增模块用明确路径申领。任务文件随主线留存，分支名不要复用。P0 汇总后续修订用 integration/42-p0-review 等新分支，范围限定在原汇总文件。

同一批工作从同一主线提交开始，记录完整 SHA。主工作树保持 main。新写入会话使用独立工作树和分支，已有专属工作树先核对身份、分支、基线和未提交内容。若同名任务已有负责人，改做只读评审或确认交接。按宿主约定创建工作树并关联到当前会话。不要复用他人的端口、数据库、临时档案和用户凭证。

| 分支 | 允许的交付范围 |
| --- | --- |
| `p0/6-a-desktop`、`p0/7-b-records`、`p0/8-c-codex` | 分别只写 `engineering/p0/A/`、`B/`、`C/` |
| `p0/9-d-experience`、`p0/10-e-references`、`p0/11-f-validation` | 分别只写 `engineering/p0/D/`、`E/`、`F/` |
| `docs/12-p0-review` | 集成会话只写 `engineering/p0/REVIEW.md` |
| `feature/14-return-to-reading` | 01 只写 `ui/` |
| `feature/15-evidence-and-decisions` | 02 只写 `core/`，迁移放在模块内 |
| `integration/16-codex-read-only` | 03 只写 `adapters/codex/` |
| `foundation/13-first-handoff`、`integration/17-overnight-return` | 00、04 由集成会话按工作单维护公共入口与契约 |

其余分支按 `类型/工单号-小写短横线主题` 命名。允许 feature、fix、test、docs、chore、refactor、foundation、integration、research 和 ci。已分工的任务使用上表的指定分支，不得换名扩大权限。普通模块改动涉及根依赖、锁文件、Git 规则、公共类型和跨模块样例时，先交集成会话处理。用任务记录为新分支声明范围。长期固定职责由集成会话维护 [SCOPES](../tools/git_guard/guard.py) 和回归测试。声明范围不代表获得业务授权。

## 本地交付

1. 运行本任务测试，检查 `git diff` 和 `git status --short`，逐个路径暂存。排除依赖目录、临时数据、账号材料和秘密。检查 `git diff --cached`、`git diff --cached --check`。
2. 每个可独立验收的变化单独提交，例如 `git commit -m "feat(ui): 保留返回草稿时的光标位置"`。类型允许 feat、fix、docs、test、refactor、build、ci、perf、style、chore 和 revert。范围可省略。commit-msg 自动补充工单引用，CI 检查每个新非合并提交。修订用新提交保留已验收版本。
3. P0 各线把验收入口、基线、修订号、反馈和未测项写进自己目录的 HANDOFF.md，随交付提交。最终提交 SHA 在回复中给出。集成会话用 `git worktree list` 找到各交付，按提交读取，未提交结果标明草稿。
4. 执行 finish 并提交交接记录。推送前运行 `python3 tools/git_guard/guard.py range "$(git branch --show-current)" origin/main HEAD` 和 `python3 -m unittest discover -s tools/git_guard -v`。若引用缺失或过期，先获取主线再核对。默认仅做本地提交。获准后只推送当前 HEAD 到同名分支，并开草稿 PR，附基线、改动、实测、未测和验收方法。按[独立审查](REVIEW.md)补充与 HEAD 对应的证据。

## 集成和失败处理

- 变更主线只能通过 PR。保持分支与 main 同步，解决讨论，等待 GitHub Actions 的 work-git-policy 和相关业务测试通过。个人仓库不要求作者自行批准自己的 PR。本人明确验收对应 SHA 后，由获授权的集成会话复核最新 HEAD 再合入。用户授权依靠流程记录，GitHub 无法辨认共用同一账号的人和 AI。
- 主工作树干净且位于 main 时用 `git fetch origin main` 和 `git merge --ff-only origin/main` 同步。若出现分叉、冲突、未知改动，停止受影响操作，保留双方提交和工作树。清理工作树和分支另需授权。
- 禁止用 `--no-verify`、改 hooksPath、改检查上下文或伪造状态等方式跳过失败。不要擅用 `reset --hard`、`clean -fd`、覆盖文件、rebase、amend 或强推。检查失败先找出违规路径或规则，正常修复后重试。
- 本地检查拦截主线提交和改写、错误分支、指定任务越界、部分常见凭证、错误标题和危险推送。远端 [主线规则](../.github/main-ruleset.json) 绑定 GitHub Actions，要求 PR、最新基线、讨论已解决和必需检查，禁止删除与非快进。规则 JSON 是配置快照，修改文件不会自动更新 GitHub。[CI](../.github/workflows/git-policy.yml) 用基线与候选版本分别检查提交和路径，在合并候选上运行 Hook 测试。
- Git Hooks 在提交或推送时生效，不拦截任意文件写入或所有破坏性命令。Git 工作树共享对象、分支和配置。需要真正隔离时使用独立账号、受限凭证和文件系统权限。没有受信任的外部授权者时，不能把本地规则当成不可绕过的安全边界。

[开发计划](DELIVERY.md) · [首批任务书](FIRST-WAVE.md)
