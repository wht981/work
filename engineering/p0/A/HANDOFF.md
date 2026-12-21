# P0-A · 桌面选型与多 Agent 进程管理

## A4 · 统一进程池与真实 Codex App Server 验证

**本人已确认 Work 采用 Orca 式统一进程池。** [架构图、Orca 多实例原因与验收场景](A4.md) 已按反馈修订，接续实测提交 `c7a345cbfdecc7f952d05fef8a77523632b5f659`。本次只更新建议、交接和任务记录。下方 A3、A2 保留当时的实验记录，Codex 进程分配以本节为准。

- 00 手选报告路径不启动 Codex。获准接入后由可信核心独持连接，同一池按需管理零到多个实例。兼容的不同线程共享服务，档案或启动条件不兼容时另开。多账号是其中一个原因。风险控制优先使用 Codex 原生沙箱与审批，不固定安排另一套服务。
- Work 跟踪线程写权、实例代次、审批归属与回执。释放一个聊天不能误停其他聊天。服务换代后逐条只读核对，未知不重发。P0-C 复核线程归属与单写，P0-E 核对实例选择和回收，原规划聊天在 #12 和 00 中区分已确认方向、实验结果和待实现行为。
- 下一步验证同配置并发启动只开一个服务、跨配置分开、交错审批归属、停一留一和空闲回收。当前脚本只验证固定进程布局与恢复，尚未实现动态池。此次确认不包含独立审查、产品验收或合入授权。

```sh
cd /Users/hotan/.codex/worktrees/p0-a-desktop/work/engineering/p0/A && python3 -E -s -B test/a4.py
```

默认使用实际 Codex 0.178.0 服务与本机模型替身，不用登录，预期三轮六场景后显示 PASS a4-local。[实测报告](A4.md) · [脱敏样本](a4-results.json) · [复跑脚本](test/a4.py)

四条在途时，一个服务约 35 MiB，四个服务约 100 MiB。强杀一个进程后分别中断 4 条和 1 条。原来已完成的回复重启仍在。三轮共 63 个本机请求，无额外重发。上述实测比较固定布局，其他厂商继续单独验证。结合 C3 的双写反例复查权限，不依据订阅状态判断写权。

本人授权超短真实对话。首组两条超时，用量与结果未知。第二组两条临时线程均返回预期文本，重叠约 8.76 秒，已知共 12,330 token。真实模型仅用于并发冒烟。未对生产会话注入故障，未验证真实工具副作用、长时泄漏、多端外部互斥或跨平台。实测的并发是独立线程级别。回执库属于隔离实验，未改变公共契约。

2026-12-21，按本人追加要求接续 #6 的 A3 `12d05e583596520e18dafb3aef87bb3b160a1b54`，原分支、工作树与业务基线不变。主线规则已同步至 `ea649bc5d8ef6cb7afd4c943bb3b995161a6e550`，git work test 的 38 项 Python 与 2 项 Node 测试通过。已与 P0-C 对齐分工并核对 C3。下次先复跑默认命令，再检查服务换代与缺回执两例。无阻塞决定，独立审查和本人验收待进行，未推送。

## A3 · 关窗、退出与接续

在本机运行以下静默实验，或阅读 [A3 报告与 00 进程图](A3.md)、[逐轮数据](a3-results.json)。

```sh
cd /Users/hotan/.codex/worktrees/p0-a-desktop/work/engineering/p0/A && sh a3.sh
```

A3 当时建议先内嵌 Rust 核心，按身份隔离进程，同一进程默认一次处理一个任务。Codex 的进程分配已由 A4 更新。真实 Tauri 窗口销毁后，内嵌版完成了 8 个合成任务。完全退出界面进程后继续运行需要独立后台或外部托管，本次独立后台完成了 8 个任务，新界面读回原核心结果。强杀核心后，9 个未知、4 个待确认、0 次重发。100 个会话最多并发 8 个，共享和独占两组均约 2.2 秒。强杀单个工作进程时，共享组有 4 个未知，独占组有 1 个。

2026-12-21，按本人追加要求在 A2 提交 `13b7b6eee208765e8c94ce2fb1e1a8fbf373e05e` 上继续 #6，分支、路径与主线基线同下。已向 C、E 和原规划聊天分别发送衔接提示。只验了本机合成进程和隐藏窗口。真实厂商、跨客户端互斥、长时常驻、睡眠和进程树清理仍待验证。未获独立审查或本人验收，未推送。下一位先复跑 A3，核对收件次数、未知状态和子进程退出，再结合 C2、E2 确认各接入的共享条件。

A3 预期结尾为 PASS，依次核对两种故障影响、空闲回收、核心重启、关窗与退出重连，再看 10、30、100 会话的两种布局。复测原有开发与打包 Electron 各 2 项、Rust 单测、类型检查、两包坏库与写入冲突、分支保护 24 项、主线保护 31 项和静默运行时 2 项均通过。主线仍为 `5c40839`，共享 Hooks 与之相符。当前没有阻塞决定。可暂缓独立后台，代价是完全退出内嵌版时在途执行不能保证继续。若要求退出后持续执行，建议单独评审后台的权限、升级和停止入口。

## A2 · 同一份草稿在 Electron 和 Tauri 2 上的表现

**建议 00 在 Mac 上先试用 Tauri 2 + Rust，保留 Electron 作为回退。** 这条单机路径里两版都能可靠地保存和拒写。若 Work 通常一开就是半天，Tauri 每次启动多等约 80 ms，换来短时空闲少用约 32 MiB、应用包少约 245 MiB。若主要是高频开关、需要立即跨平台或团队想保持全 TypeScript，则优先 Electron。实测没有证明 Rust 让交互更快或业务授权更安全。

## 直接试

在本机终端选一行执行。包已经建好，留在原位，均使用合成数据。

```sh
"/Users/hotan/.codex/worktrees/p0-a-desktop/work/engineering/p0/A/out/Work A Rust.app/Contents/MacOS/work-a-tauri"
"/Users/hotan/.codex/worktrees/p0-a-desktop/work/engineering/p0/A/out/Work A.app/Contents/MacOS/Electron"
```

1. 在版本 C 的「输入框的回车行为」下，写「如果两个会话都在等……」。点「保存草稿」或按 ⌘S，等到「已保存到本机」。未保存的编辑会在退出时丢失。
2. ⌘Q 完全退出，再运行同一行。查看「已从本机恢复」、原文和末尾光标。点击「模拟非法写入」，主进程拒绝修改标题，页面回读确认标题、草稿、修订未变。
3. 换另一行重复体验。两版手动档案分别为 A 下的 `.local/tauri/manual/draft.sqlite` 和 `.local/manual/draft.sqlite`，不会互相覆盖。仅实验性支持 macOS 原位包，不能当作安装程序搬走。

## 结果

预热一轮后各 8 轮。数值为中位数，括号内是最小至最大。[逐轮数据](measurements.json) 保留第 0 轮预热、实际进程号、启动毫秒数、各进程三次物理占用字节和包字节数。

| 指标 | Electron | Tauri 2 + Rust |
| --- | ---: | ---: |
| 新档案启动，含建库 | 452 ms（367–962） | 527 ms（410–661） |
| 退出后重开，含草稿读回 | 414 ms（287–436） | 493 ms（364–1003） |
| 短时空闲进程组内存 | 101.0 MiB（99.5–101.4） | 69.0 MiB（68.0–74.7） |
| 未压缩 .app 文件总量 | 252.90 MiB | 7.91 MiB |

重开 8 轮均为 Electron 更快，新档案 5 轮为 Electron 更快。Tauri 进程组内存 8 轮均更低，中位数低 31.7%，包小 96.9%。Tauri 第 3 轮重开耗时 1003 ms，保留该样本，尚未确定原因。两种启动的波动都值得继续观察。此结果不能外推到多个 Agent 或常驻一整天的占用。

## 怎么测的

- 2026-12-21，Apple M4、32 GiB、macOS 26.6.2 arm64。Electron 45.8.2 自带 Chromium，Tauri 2.13.1 + Rust 1.100.1 使用系统 WKWebView 和 rusqlite 0.38.0（内置 SQLite 3.51.1）。React 19.3.1 和 TypeScript 5.9.3 共用。两个本地包的 UI 脚本和样式输入逐字节相同，Tauri 另加 IPC 桥和 CSP 连接规则。共用一份 [SQL](src/schema.sql)，各自独占独立档案。
- [测量脚本](test/compare.py) 串行启动本地包，预热一对后取 8 对，每轮交换先后顺序。每个应用每轮都创建新档案、保存、等进程退出、独立只读查库、再开新进程。新档案含首次建表。未清理系统缓存，不能代表重启电脑后的首次冷启动。
- 计时从父进程启动同一个 [测试辅助程序](test/launch.c) 到收到就绪信号。此时 React 已读出记录，编辑框有布局和 DOM 焦点，重开时另核对原文与修订。两边都是隐藏且不可取得系统焦点的真实窗口，未测屏幕首帧或真实输入延迟。
- 只抽样本次启动在 macOS 下负责的进程。辅助程序将应用与调用方的进程归属分开，计入由 launchd 拉起的 WebKit 内容、网络、GPU 等进程。就绪后第 2、3、4 秒读取每个成员的 ri_phys_footprint，相加后取三次中位数，再取 8 轮中位数。缺失必要进程或无法读取就报错。使用 macOS 非公开归属接口，仅供本机测试，未链接进应用。这个口径不包含系统共享框架的全部成本，无法推断可见长会话或多个终端的峰值。
- 包体按 .app 内普通文件的逻辑字节总量统计，排除符号链接。Electron 复制运行时，Rust 以 release 编译并内嵌前端资源。两者均是原位运行的本地实验包，无发布签名、公证或安装器。系统 WebKit 未随 Tauri 打包。

## 相同的产品边界

```mermaid
flowchart LR
  UI["React 编辑器"] -->|"read / save"| Bridge{"宿主桥"}
  Bridge -->|"preload + IPC"| E["Electron 主进程"]
  Bridge -->|"Tauri command"| R["Rust 主进程"]
  E -->|"校验来源、字段和修订"| A[("Electron 档案")]
  R -->|"校验来源、字段和修订"| B[("Tauri 档案")]
```

- [Electron 入口](src/main.ts) 核对窗口、顶层帧和地址，隔离 preload，禁页面 Node。[Tauri 入口](src-tauri/src/main.rs) 限定主窗口和本地 URL，拒绝另开窗口和外部导航，使用非持久 WebView，未给页面文件或 SQL 插件权限。两者正常使用时只提供读记录和改草稿两种业务操作。自动化档案另有固定状态回报，手动档案禁用。页面仍能提交合法草稿，本机其他进程直接改文件不在此边界内。
- [TS 存储](src/store.ts) 和 [Rust 存储](src-tauri/src/store.rs) 检查字段、类型、编码、4096 个 UTF-16 码元与安全整数范围。交付版本 C 独立于草稿修订。单条带条件的 UPDATE 防止旧修订覆盖，主进程返回新修订号。只做一条合成记录，完整模型留给 B。
- 00 最小目录建议为 `ui/`、`desktop/`、`core/`、`contracts/` 和 `tests/desktop/`。先固定命令与拒绝语义，让两套入口可运行同一组样例。选择其一作为唯一写入者，保留另一套作为实验对照。查询已有证据不启动模型或客户端。未来的客户端接入另经主进程授权和意图登记，不从编辑器直接派发。

## 实际问题与回归

- [同一页面测试](src/probe.ts) 在两边走真实 IPC。脚本合成组字事件、输入、⌘S 和点击，360 像素窄窗无横向溢出。锁库时提示失败，保留编辑文字，原记录不变。额外标题、批准字段、非字符串、超长、负数和迟到修订均拒绝，之后读回原稿。
- Rust 的 Serde 最初把位置数组当作结构体解析，单测传入 `["array", 0]` 意外写入修订 1。新增对象边界检查，单测及两端页面上的数组反例均通过。修复前的试跑不纳入上表。Tauri 还需要处理 SQLite 有符号整数、JS 安全整数范围和 UTF-16 码元计数。
- [恢复脚本](test/recovery.py) 让两边分别拒绝未知版本和损坏的库，逐字节核对未重建。每次都从另一版已关闭的库复制到独立档案再重开，双向读取成功。同档案的第二个实例均退出，原进程保持写入权。此实验只验证这一行的兼容性，无旧版迁移承诺。
- Electron A1 在本地包中曾因 isPackaged 判断错误把档案放进包，已按资源路径修正并验证。Rust 在本机没有预装工具链，A 内按官方清单校验并安装 arm64 Rust，Cargo 用隔离缓存。早期构建 rust-objcopy 找不到 libLLVM，脚本对本地工具链设置动态库查找路径。macOS 两个包各有本地脚本，均未改根工程。
- 未人工测试系统中文候选窗、可见首帧、真实切窗焦点、长时间常驻、断电、Windows 或 Linux。Electron 另测了非授权窗口请求，Tauri 仅核对入口代码和同窗口畸形写入，未实测伪造来源。未接入真实账户、聊天或外部模型。

## 可重跑

在专属工作树根目录执行。已有本地包可直接从 `npm run compare` 开始。重建需要 Xcode 命令行工具、Node（本机 25.5.0）、npm 11.8.0 和 Rust 1.100.1。首次安装需要网络，严格离线重装此前因 npm 缓存缺失失败。官方源中断时本机曾用 npmmirror、上海交大 Cargo 镜像，并用 [Electron 官方校验表](https://github.com/electron/electron/releases/download/v45.8.2/SHASUMS256.txt) 验证 arm64 运行时。Rust 发行组件按 [官方版本清单](https://static.rust-lang.org/dist/2026-11-27/channel-rust-stable.toml) 校验。依赖版本见两份锁文件。

```sh
cd engineering/p0/A
mkdir -p .local/tmp
export TMPDIR="$PWD/.local/tmp" electron_config_cache="$PWD/.local/electron"
export npm_config_cache="$PWD/.local/npm" npm_config_userconfig=/dev/null npm_config_audit=false npm_config_fund=false
export CARGO_HOME="$PWD/.local/cargo" CARGO_TARGET_DIR="$PWD/.local/target"
export PATH="$PWD/.local/rust/bin:$PATH"
export WORK_QUIET=1
npm ci
node node_modules/electron/install.js
npm run typecheck
npm run package
npm run package:tauri
npm test
PACKAGED="$PWD/out/Work A.app/Contents/MacOS/Electron" npm test
cargo test --locked --release --manifest-path src-tauri/Cargo.toml
npm run compare
python3 -B test/recovery.py
```

`WORK_QUIET=1` 仅用于测试，手动试用另开终端。两版自动化都在随机 check 档案内后台运行，不使用系统键盘和剪贴板，完成后清理档案。比较结果写入 `.local/measurements.json`，不覆盖提交证据。原 Electron 开发和打包各 2 组、Rust 单测、两包对照、互读及单实例、类型检查和仓库保护测试 24 项均通过。仓库根工程尚未创建，应用检查使用 A 的局部脚本。

收尾时主线已前进到 `5c40839`，共享 Hooks 与该主线一致，未改写本分支历史。另用主线工具执行 31 项保护测试、2 项静默运行时测试、质量与隐藏窗口探针，均通过。主线静默执行器首次跑 Electron 开发版时，解锁后等待保存回执 3 秒超时一次，原样连续复跑 4 次均通过，原因未确定。计时变量因静态检查更名，复跑两版各一对通过，不计入上表。

## 交接与反馈

- [#6](https://github.com/wht981/work/issues/6) 修订 A2，2026-12-21。工作树 `/Users/hotan/.codex/worktrees/p0-a-desktop/work`，分支 `p0/6-a-desktop`，主线基线 `e0341d11ca1b000a43853b5f1812c8a70ca1d73e`。
- A1 为 `0c891f194c079ab550098bfe0d8ed0729c017867`。本人追加要求用 Tauri 2 + Rust 复现并实测对比。A2 以对照数据更新了 A1 的 Electron 优先建议。未获本人验收，尚无独立审查，未推送。
- 待本人决定是否让 00 在 Mac 上先试用 Tauri。建议先在 01 的真实编辑场景复核中文组字、切窗返回、长文和焦点，再决定是否固定宿主。如暂缓，两条实验入口均可保留，B 和 D 可沿相同命令语义继续。下一位审查者先在目标提交复跑对照和恢复脚本。
