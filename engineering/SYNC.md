# 并行会话的规范同步

## 每轮开工

收到需求、恢复旧会话或交接时，先看本轮是否已有 Work 钩子返回的规范目录。没有就从当前工作树运行 `git work sync`。使用输出中的主线会话协议，按需从同一目录读取规范。核对输出 SHA、当前分支与任务归属。仓库业务文件、设计和实际改动仍从当前工作树读取。

```sh
git work sync
git work doctor
policy="$(git work root)" && cat "$policy/engineering/QUIET.md"
git work lifecycle list
```

工具作用于调用它的工作树。进入该工作树根目录后执行。不要把候选分支的代码复制到共享目录。

| 工作 | 主线入口 |
| --- | --- |
| 规范、运行检查 | `git work sync`、`git work doctor`、`git work root` |
| 工单及任务记录 | `git work issues 编号`、`git work lifecycle start --help`、`git work lifecycle finish --help` |
| 验证与范围 | `git work test`、`git work quality`、`git work guard range "$(git branch --show-current)" origin/main HEAD` |
| 桌面、Web 与浏览器 | `git work quiet --help`、`git work ego --help` |

脚本参数与之前一致。主线工具验证实际任务，修改这些工具的维护分支另外用本地候选脚本跑回归测试。合入前继续遵守 [Git 规范](GIT.md) 与 [审查流程](REVIEW.md)。规范版本更新不会改变任务的业务基线、反馈或审查绑定的 SHA。

## 安装与信任

- 新克隆先确认 origin 是本项目，主工作树在已核实的 main 且与 origin/main 一致，执行 `python3 tools/git_guard/guard.py install`。已安装的同一仓库只需 `git work sync`。安装只设置该仓库的 git work 别名和共享 Hooks，保留其他仓库与用户级配置。
- [Codex 项目钩子](../.codex/hooks.json) 在 UserPromptSubmit 调用 `git work prompt`。由本人在 Codex 的 Review hooks 或 CLI 的 `/hooks` 核对并信任。它不读取提示词，不转发聊天内容。钩子未加载、未信任或当前客户端不支持时，按本页首段执行。不得自行改信任记录或绕过审核。
- 旧于本入口的分支首次采用时，从已核对主线接入新入口。先看状态、变更范围和占用。不能安全合并时，直接用共享 `git work` 命令，在原工作树保留所有修改。不要用旧脚本重装。重新独立克隆、保护程序版本改变或他人已有同名别名时先核实配置。

## 更新、失败与恢复

多个会话同时等待同一次拉取时共享结果，之后的新请求重新获取。同步只获取 origin 的 main 引用，不检出、合并或重写任务分支。规范文件与工具按 Git 提交对象提取到公共目录 work-policy 下，校验后加锁原子切换。已启动的程序继续使用原版本，后续调用读取新版本。旧快照可供并行任务继续使用。Git Hooks 直接调用共享工具，不依赖任务分支的脚本。推送前复核已获取的主线版本和快照完整性。

- 断网时明确标记离线，仅沿用此前已核对且仍匹配本地 origin/main 的版本。可用 `git work sync --offline` 复查，不代表已确认远端最新。联网后重试同步再送审。
- 来源变化、分叉、回退、快照不完整或校验失败时停止受影响的写入。保留现场，不跳过 Hooks。核对远端与主线历史，需撤回规则时走前向修复 PR。只有集成会话在主线确认可信版本后才能修复安装。
- Git 保护不能更改正在执行的对话上下文。回到原会话时按本轮提示核对。规范更新不授予额外权限，也不自动发消息、推送、批准或合并。
