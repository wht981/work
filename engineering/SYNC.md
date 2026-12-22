# 并行会话的规范同步

见[跨会话反馈](COLLABORATION.md)。逐轮入口从本克隆的共享记录附加待办编号，聊天从主目录打开时也按已登记的聊天 ID 查收。提示不含问题正文，不授予修改权限。工作树内用 `git work relay inbox` 补查。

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
| 后端分工与静态检查 | `git work backend`，见[后端开发计划](BACKEND-PLAN.md)与[质量检查](QUALITY.md) |
| 验证与范围 | `git work test`、`git work quality`、`git work guard range "$(git branch --show-current)" origin/main HEAD` |
| 桌面、Web 与浏览器 | `git work quiet --help`、`git work ego --help` |

脚本参数与之前一致。主线工具验证实际任务，修改这些工具的维护分支另外用本地候选脚本跑回归测试。合入前继续遵守 [Git 规范](GIT.md) 与 [审查流程](REVIEW.md)。规范版本更新不会改变任务的业务基线、反馈或审查绑定的 SHA。

## 安装与信任

- 新克隆先确认 origin 是本项目，主工作树在已核实的 main 且与 origin/main 一致，执行 `python3 tools/git_guard/guard.py install`。已安装的同一仓库只需 `git work sync`。安装只设置该仓库的 git work 别名和共享 Hooks，保留其他仓库与用户级配置。
- [Codex 项目钩子](../.codex/hooks.json) 在 UserPromptSubmit 调用 `git work prompt`。由本人在 Codex 的 Review hooks 或 CLI 的 `/hooks` 核对并信任。它不读取提示词，不转发聊天内容。钩子未加载、未信任或当前客户端不支持时，按本页首段执行。不得自行改信任记录或绕过审核。
- 旧于本入口的分支首次采用时，从已核对主线接入新入口。先看状态、变更范围和占用。不能安全合并时，直接用共享 `git work` 命令，在原工作树保留所有修改。不要用旧脚本重装。重新独立克隆、保护程序版本改变或他人已有同名别名时先核实配置。

## 更新、失败与恢复

### 聊天无需等待网络

每次触发 `git work prompt` 时先核对来源、共享保护、引用与本地快照，返回固定版本的完整 AGENTS.md。所有工作树共享最近的核对时间。15 分钟内已成功核对同一版本时不再联网。首次、到期或缓存记录无效时，由下一条消息启动一个短时后台进程，其他会话继续使用已校验快照。没有消息就没有轮询。后台成功后，后续请求自动使用新版。主工作树已经快进到 origin/main 时，下一轮可直接校验并采用本地新版。

拉取失败或超时会标记离线，后续消息按 1、5、15、30 分钟的间隔尝试，最长 30 分钟。成功后恢复 15 分钟间隔。后台刷新中的提示只表示已使用本地快照。来源变化、已观测到的主线回退、损坏或缺少文件均须排查，不允许用缓存绕过。

### 交付前联网核对

- 手动 `git work sync` 忽略缓存和退避，联网失败时仍可明确标记离线。只复查本地用 `git work sync --offline`。
- 推送前 Git Hook 自动强制联网核对。若检查期间切换了规范，需要按新规范复查后重试。提交仍在本地验证。开 PR、转为可合入、合入之前执行 `git work sync --require-online`，失败时暂停该操作。远端继续要求最新基线与必需检查。
- 该机制不改项目钩子命令、信任配置或聊天。更新期间旧进程可读原快照，已开始的回合不强制重载。回退通过前向修复 PR，保留当前快照和旧快照。

同步只获取 origin 的 main 引用，不检出、合并或重写任务分支。规范文件与工具按 Git 提交对象提取到公共目录 work-policy 下，校验后加锁原子切换。已启动的程序继续使用原版本，后续调用读取新版本。旧快照可供并行任务继续使用。Git Hooks 直接调用共享工具，不依赖任务分支的脚本。

- 断网时明确标记离线，仅沿用此前已核对且仍匹配本地 origin/main 的版本。联网后重试同步再送审。
- 来源变化、分叉、回退、快照不完整或校验失败时停止受影响的写入。保留现场，不跳过 Hooks。核对远端与主线历史，需撤回规则时走前向修复 PR。只有集成会话在主线确认可信版本后才能修复安装。
- Git 保护不能更改正在执行的对话上下文。回到原会话时按本轮提示核对。规范更新不授予额外权限，也不自动发消息、推送、批准或合并。
