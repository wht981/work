# Task · #23 第一轮试用

[直接打开原型](index.html)　[子工单 #23](https://github.com/wht981/work/issues/23)　[协调 #9](https://github.com/wht981/work/issues/9)

工作树 `/Users/hotan/.codex/worktrees/d-task/work`，分支 `research/23-task`，修订 T1。基线和离线规范快照均为 `ea649bc5d8ef6cb7afd4c943bb3b995161a6e550`。git work sync 未能在线获取，另用 GitHub API 复核 main 与本地相同。只读参考 #9 的 `981cb5f0bdf369e0197766fa2e29678af9e296af` 中 COMPONENTS.md 和 D4。实际交付版本见本分支提交。

## 两条路线

1. 选「无项目学习」→「问选中句」。看即时回答与未建任务提示，点「试一句」提出明天交还的请求。修改目标或交还条件，再确认创建。先看到 L-01 等研究助手，点「模拟接手」后改为等它交还。也可取消提议，原句回到输入区，回车可重新提议。Esc 暂离时保留未确认的修改。
2. 在「架构草稿」编辑第二段，点底部 WK-42 或在输入框按 Tab、回车。比较 C 版发送与换行的理由，暂缓判断或退回一份并写原因。Esc 返回原选区，继续写。首轮返回时 B 版通过报告迟到。点「关联任务」复查 C 仍待核实、调查仍未知、WK-43 仍等待。退回编辑中第一次 Esc 仅退到对比，保留未提交理由。

一张弹出的卡随当前材料变化。默认按需展示理由，手动展开试用依据和原话。精简档保留风险，完整档展开来源与执行环境。建议试用时比较按需和完整档，观察能否不查执行细节就知道谁等谁。按需少占草稿空间，查来源多一次操作。暂无阻塞决定。

## 静默复测

本地双击 index.html 即可试用。无需服务或安装运行依赖。自动化用 Node 25.5.0、npm 11.8.0、模块内 Playwright 1.58.2 和已安装的 Chrome 159.0.8154.108。新工作树复测先在本目录用 `npm ci --ignore-scripts --no-audit --no-fund` 安装测试依赖。以下命令在工作树根执行。

```sh
git work quiet test --dir prototypes/task
git work quiet e2e --dir prototypes/task
git work quiet visual --dir prototypes/task
git work test
git work quality
git work guard range "$(git branch --show-current)" origin/main HEAD
```

- [逻辑测试](task.test.cjs) 两组通过。覆盖取消后过期确认、重复确认、空目标、错版退回、重复退回与乱序测试。首次运行缺少任务逻辑，补齐后通过。
- [界面检查](check.cjs) 在 1280×820 和 360×640 两条路线均通过。测试 Tab、Enter、Esc、组合事件、空反馈恢复、只退一份、暂缓再打开、双确认、跨场景找回、草稿与反向选区、滚动、焦点和续写。页面 HTTP(S) 请求 0。窄窗初稿进度遮挡编辑区，改为独立占位并增加断言。刷新会重置试用，另测刷新与页内切换。
- 使用仓库 withPage、新建无头上下文与临时档案，无端口、无个人浏览器操作。运行结束关闭上下文，执行器清理临时根。最终 14 张合成截图在 `/var/folders/vd/fl75jlcn239cvhx64534dzwh0000gn/T/work-visual-pzgz8xd8`，系统临时目录可能回收，可用 visual 复现。仓库保护 38 项、静默 2 项通过。

## 边界与接续

仅合成数据。问答围绕固定选句，用关键词识别稍后交还，时间与接手均模拟。每次加载只有一项学习委托和预置 WK-42，可刷新重试。去重仅限当前页面的一次提议。无真实派发、存储、个人材料、模型或相邻组件接入。未测操作系统输入法、系统切窗、触屏、其他浏览器、跨重启或并发。未改公共契约。

本人反馈待验收，独立审查待进行。下一位按本分支 SHA 从上述两条路线复查，优先确认退回后是否能分清待补充的一方和仍在等判断的一方。由 #9 协调与其他组件的体验对照。
