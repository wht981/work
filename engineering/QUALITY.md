# 质量检查与技术债务

先按任务的验收条件复现问题或写失败样例，记录实际命令和基线。每次修改验证目标路径、一个相邻失败路径和受影响模块。测试不得依赖真实聊天、个人档案、收费模型或可变的外部服务。涉及界面先按 [无干扰开发](QUIET.md) 静默验证键盘、输入法、窄窗口和焦点恢复。系统输入法和前台体验留给本人明确要求的预览，未测项单列。

## 仓库统一检查

```sh
git diff --cached --check
git work test
git work quality
```

交付提交后再跑 `git work guard range "$(git branch --show-current)" origin/main HEAD`。CI 使用主线版本和候选版本核对改动，在合并候选运行测试和 `quality.py --app`。若本地未更新远端引用，先核对基线。质量脚本检查已纳入 Git 的项目文档相对链接、代码块、任务记录、ADR 编号、债务与发布记录。独立原型中的 Markdown 由对应会话验收。

根目录存在 package.json 时，默认要求 package-lock.json 和 lint、typecheck、test、build 四个有效脚本。可信环境运行 `git work quality --app` 将执行 npm ci 和这四项。没有根工程时明确显示未运行。其他技术栈在引入工程的同一 PR 中提供等价检查和切换依据。新增测试框架不得静默跳过已有检查。P0 的局部工程按各自 HANDOFF.md 核对。

## 统一 lint

只在审查过脚本的独立任务树执行。先准备项目的 Rust 工具链（含 rustfmt、Clippy）及 Node.js，按锁文件运行 `npm ci`。依赖已缓存可加 `--offline`。如果 PATH 已选中 `~/.local/share/work-rust/cargo/bin/cargo` 且两个 HOME 变量均未指定，`app/cargo.sh` 会为子进程补齐 CARGO_HOME 与 RUSTUP_HOME。其他环境沿用原工具链。缺 Clippy 时在该工具链执行 `rustup component add clippy`，不更改全局默认版本。

`npm run lint` 依次执行下列五项，任一失败都阻止通过。现有 `git work quality --app` 和 CI 走同一个入口。Git 钩子仅运行静态架构保护，不在提交时加载 npm 依赖或执行 Cargo 构建。旧任务树未包含这些脚本时，仍运行 `git work backend` 及本树原检查，在交接中标明缺口，集成时用新基线复跑。

| 快速入口 | 阻断 | 提示 |
| --- | --- | --- |
| `npm run lint:arch` | [后端边界](MODULES.md)、依赖方向、可见循环、跨域私有引用和索引错误 | 规模和历史超额，详见 `git work backend --report` |
| `npm run lint:size` | 项目实现与工具新增超过 800 行或已有超长文件增长 | 超过 500 行复核职责，分类明细用 `npm run lint:size -- --report` |
| `npm run lint:base` | 契约漂移、Rust 格式与原 JS 语法检查 | 沿用已有检查 |
| `npm run lint:ui` | [Biome](../biome.json) 解析失败、重复键、重复分支、不可达代码、debugger 等 | 未用导入或变量、switch 贯穿、认知复杂度超过 25、函数超过 100 行或嵌套超过 5 层 |
| `npm run lint:rust` | 工作区所有目标的编译错误、Clippy 错误、未知规则、工具失败 | [Clippy](../clippy.toml) 常规警告、认知复杂度阈值 25、嵌套阈值 5，含测试。用 `npm run lint:rust -- --report` 查位置 |

Rust 检查同时要求 Cargo 正常退出，并且最后收到唯一一条成功的 `build-finished` 记录。空输出、截断、解析失败或失败终态都会阻断。macOS 上 Rust 检查会先构建静态页面供 Tauri 编译，无需打开窗口。Biome 仅读取 ui 与 contracts 下的脚本和 app 根脚本，跳过生成的桌面产物。发现警告先核对本次改动与测试，不机械拆散事务或增加空转发。复杂度分数依工具而异，不能用于横向排名。

主线 df0428b 的 `contracts/src/api/tests.rs` 有两处在第一个差异立即 panic 的循环。[Rust 入口](../tools/git_guard/lint.py)只将该文件中两段已知循环按内容各匹配一次并显示警告。新增、复制或改写的 `clippy::never_loop` 仍失败。后续维护契约测试时改用 `if let Some(...) = ...next()` 保持首个差异报错，并在同一受审变更中移除对应例外和更新测试。

## 公共 API 候选设计

按[八域计划](API-DESIGN.md)运行 `git work api`。当前树、暂存快照、推送提交和合并候选各读自己的声明。领域交接补跑 `git work api --peers`，汇总定稿再加 `--complete`。待对照项不可记为已验证。另按工作单复核实际语义、未声明字段及副作用次数。

## 后端分工检查

按[模块导航与变化演练](MODULES.md)核对索引、跨域私有访问、循环和规模基线。全仓增量限制见上表。Rust 历史规模基线单独报告，严格复核用 `git work backend --strict`，定位用 `git work backend --report`。

在任务树根运行 `git work backend`，会读工作区及未忽略的新文件。产品源码或清单变更在提交前检查暂存快照。推送和必需 CI 通过 guard range 检查最终提交，主线和候选各运行一次，允许返工修正历史中间版本。quality 也检查工作目录与合并候选。无产品工程时仍运行规则测试，不能把空目录通过当成产品验收。

检查五包依赖方向、工作区继承与重命名、平台与构建依赖，限制生产模拟包、库外 SQL、原始数据库连接外泄、直接启动子进程、UI 访问系统资源和 WebView 权限。桌面命令表与连接策略的变化需先单独评审规则。Rust 集成测试可用隔离探针，禁止将测试能力装进生产入口。含 Cargo 清单时用 Python 3.11 以上标准库读 TOML，系统 Python 较旧时从 PATH 调用版本化的 python3.11 至 python3.15。不会执行 Cargo 或下载依赖。

源码匹配只覆盖常见写法，无法证明动态调用、宏生成、跨进程互斥或业务状态正确。按[后端计划](BACKEND-PLAN.md)补独立运行证据。误判应附最小样例修正规则，禁止靠移动测试文件、拆字符串或关闭检查绕过。见[实现](../tools/git_guard/backend.py)和[反例](../tools/git_guard/test_backend.py)。

模块 README 由 `git work backend` 和统一 lint 校验，暂存区及送审版本单独读 Git 快照。核心领域实现改动按[模块演化](MODULES.md)提交边界判断，缺少必要说明、入口失效或漏掉独立复验时拒绝相应交付。历史与复杂度信号只提示，不按文件数量决定拆分。

## 变更与失败证据

| 变更 | 最少验证 |
| --- | --- |
| 缺陷修复 | 旧版可复现与新版通过的同一例子 |
| UI、数据、适配器 | 可试入口与返回点，重开和版本乱序，外部调用次数和权限拒绝，按影响选取 |
| 公共契约 | 新旧调用方、失败兼容、弃用窗口和回退，见 [决策记录](decisions/README.md) |
| 数据库 | 全新安装、旧库升级、失败恢复、恢复后读取和重复运行，见 [发布规范](RELEASE.md) |
| 规则与自动化 | 拒绝与通过两类样例，确认原检查仍生效，核对实际主线规则 |

未覆盖的环境明确标未知。越权、重复外部动作、数据损坏、旧证据冒充新版、无法恢复或必需检查失败时停止对应合入。修复问题后重跑，不能降低阈值或移除断言来换取通过。

## 技术债务

未解决但本人接受的长期缺口写入 `engineering/debt/<主题>.json`。owner 为跟进者，impact 为影响，trigger 为重查条件，exit 为退出标准，status 为 open。修复后改为 resolved 并补 evidence。每次发布和触及相关模块时检查未清项，达到触发条件就安排工作或由本人重定计划。短期未测项留在任务记录里。
