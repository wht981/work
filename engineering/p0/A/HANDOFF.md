# P0-A · 退出以后，半句草稿还在吗

在这台 Mac 上直接运行本地包，无需安装依赖。只输入合成文字。

```sh
"/Users/hotan/.codex/worktrees/p0-a-desktop/work/engineering/p0/A/out/Work A.app/Contents/MacOS/Electron"
```

1. 看到版本 C 的「输入框的回车行为」。在架构草稿里写「如果两个会话都在等……」，按 ⌘S 或点「保存草稿」。等到「已保存到本机」。
2. 按 ⌘Q 完全退出，或关闭唯一窗口。再次执行上面的命令。应看到「已从本机恢复」、原文和位于末尾的光标。仅恢复明确保存的内容，未保存就退出会丢失编辑。
3. 点击「模拟非法写入」。页面通过同一保存接口额外提交只读标题。主进程拒绝后，页面再读 SQLite，核对标题、草稿和修订号，显示「主进程已拒绝修改标题，回读确认原记录未变」。再重开也能核对。

## 版本与反馈

- [工单 #6](https://github.com/wht981/work/issues/6)，修订 A1，2026-12-21。工作树 `/Users/hotan/.codex/worktrees/p0-a-desktop/work`，分支 `p0/6-a-desktop`，基线 `e0341d11ca1b000a43853b5f1812c8a70ca1d73e`。
- 本人反馈待验收。独立审查尚未进行。未推送、未提 PR。包和档案只留在该工作树，源码和锁文件入库。
- 本机仅供实验。保留包在原位置。开发与包共享 A 下的 `.local/manual/draft.sqlite`，应用退出后可在 A 目录用 `sqlite3 -readonly .local/manual/draft.sqlite 'SELECT version, revision, draft FROM delivery;'` 核对。不要指向真实档案。

## 给 00 的建议

建议 00 先采用 Electron、React、TypeScript 和内置 SQLite，主进程独占本地写入。渲染进程负责编辑和展示。此选择待本人确认，当前实验无阻塞。推迟选型时，B 可独立推进模型，D 可继续用合成数据，00 暂不固定宿主、打包与桥接实现。

```mermaid
flowchart LR
  R["React 渲染进程<br/>草稿和焦点"] -->|"read() / save(draft, revision)"| P["同一渲染进程的隔离 preload"]
  P -->|"固定 IPC 通道"| M["可信主进程<br/>核对窗口、顶层帧、地址和参数"]
  M -->|"只读查询 / 带版本条件的更新"| S[("本地 SQLite")]
  S -->|"记录或新修订号"| M
  M -->|"回执或拒绝"| P
  P --> R
  M -.->|"00 以后，独立授权并登记意图"| A["接入层 → 外部客户端"]
```

- 建议最小目录为 `desktop/main/`（生命周期、IPC 和授权入口）、`desktop/preload/`（固定桥）、`ui/`（React）、`core/`（记录与 SQLite）、`contracts/`（请求和回执）、`tests/desktop/`（跨进程复跑）。本轮仅在 A 内试验，完整事件、版本和迁移契约交 B 与集成会话。图中虚线未接入，读取与保存没有外部派发、模型或客户端调用。
- [主进程](src/main.ts) 用单实例锁限制同档案写入者，校验 WebContents、主帧及本地页地址，阻止导航、新窗口、权限和 HTTP(S) 页面请求。启用沙箱和上下文隔离，禁用页面 Node。[桥](src/preload.ts) 只给 [页面](src/ui.tsx) 两个方法，无通用 IPC、文件路径或 SQL。类型仅辅助编译。
- [存储](src/store.ts) 在主进程检查字段白名单、字符串长度（4096 个 UTF-16 码元）、编码及修订号。只用一行，交付版本 C 与草稿修订号分离。绑定参数的单条 UPDATE 只有匹配修订才递增并返回新修订。读回执和错误均不泄露路径。受控窗口仍有权限写合法草稿，无法靠此区分真人和被篡改的页面。本机其他进程直接改库、宿主受侵、远程内容加载均超出本试验。
- **备选 Tauri 2** 可保留 React，把写入和校验改成 Rust 命令，使用系统 WebView，省去随包携带 Chromium 的需要。代价是维护 Rust 与 TS 两侧的边界，按系统 WebView 复测输入法和焦点。若本机包体或常驻开销成为约束，先用同一组重启、拒写和输入法样例实测比较。未编译 Tauri，未推断具体体积或性能差值。依据为 [Tauri 进程文档](https://v2.tauri.app/concept/process-model/) 与 [2.8.5 IPC 源码](https://github.com/tauri-apps/tauri/blob/tauri-v2.8.5/crates/tauri/src/ipc/mod.rs)。Electron 边界参照 [45.8.2 安全指南](https://github.com/electron/electron/blob/v45.8.2/docs/tutorial/security.md)。

## 复跑和实测

macOS 26.6.2 arm64，Node 25.5.0，npm 11.8.0，Electron 45.8.2，React 19.3.1，TypeScript 5.9.3，Playwright Core 1.66.1。以下从专属工作树根目录执行。已有依赖可跳过安装两行。应用不开服务端口，Playwright 仅在测试时临时调试，自动测试使用各自的随机档案并在退出后清理。

```sh
cd engineering/p0/A
mkdir -p .local/tmp
export TMPDIR="$PWD/.local/tmp" electron_config_cache="$PWD/.local/electron"
export npm_config_cache="$PWD/.local/npm" npm_config_userconfig=/dev/null npm_config_audit=false npm_config_fund=false
npm ci
node node_modules/electron/install.js
npm run typecheck
npm test
npm run package
PACKAGED="$PWD/out/Work A.app/Contents/MacOS/Electron" npm test
npm start
```

- **启动**。npm 官方源和 GitHub 下载出现 TLS 中断，改用 `npm ci --registry=https://registry.npmmirror.com --cache="$PWD/.local/npm-mirror" --prefer-offline`。本机用镜像获取 macOS arm64 压缩包，核对 [官方 SHA-256](https://github.com/electron/electron/releases/download/v45.8.2/SHASUMS256.txt) 和 npm 包内校验表均为 `4b70082b29acbb746d1a0d4f20290ca7f988f2c07a29a2082b2b3b88bac79b1e` 后放入 A 的 Electron 缓存，安装脚本解压成功。严格 `npm ci --offline` 因 undici-types 的缓存未命中失败。已有本地包运行无需重新下载。
- **打包**。[本机脚本](package.mjs) 用 ditto 复制 Electron 运行时，只装入编译后的五个文件和入口清单。实测 `du -sh` 约 254 MiB。初版依赖 isPackaged，在原名 Electron 可执行文件下把档案写进包，独立只读检查报 SQLITE_CANTOPEN。改由资源位置识别此目录布局，两个入口都断言实际 userData，已查包内无库文件。原名、图标和本机目录假设保留，无签名、公证、安装器或发布验证。
- **重启与拒写**。[桌面测试](test/desktop.test.mjs) 一轮开发版主进程 PID 74901 → 74928，包内 74995 → 75063。两次均等待旧进程退出码 0，期间独立只读开库核对完整多行文字、修订 1 和 integrity_check，再核对新进程的输入框和焦点。同档案第二实例退出。非法标题、额外批准字段、空请求、非文本、超长、旧修订及另一窗口的写入均拒绝，原记录不变。
- **数据库**。内置 node:sqlite 免去单独原生插件重编译，宿主 Node 测试仍输出 ExperimentalWarning。同步调用仅试单行。另一连接持有写锁时，保存失败且文本仍可编辑，解锁后重试成功。[恢复测试](test/store.test.mjs) 验证无版本旧表、未知版本、损坏文件不会被重建覆盖，关闭后复制的备份能在合成目录恢复两次并继续写入。首次建库，无受支持的历史格式或升级迁移。未测断电、磁盘满、大库阻塞和生产恢复。
- **界面**。曾在可见窗口观察到测试混入额外按键，自动复测改用隐藏真窗口。CDP 合成组字、回车换行、⌘S、点击、360 像素宽度、重启焦点均过，检查过本地截图 `.local/saved.png` 和 `.local/narrow.png`。未人工操作系统中文候选窗，未测其他平台、精确选区恢复、后台常驻。两种入口各 2 组测试通过，类型检查通过。仓库保护测试 24 项通过，质量检查通过，根工程尚未创建。提交检查拦截了局部 npm 配置文件，已移除并改用上述会话环境变量。

下一步由独立审查会话按实际提交复跑上述命令，再由本人试用。唯一待选项是 00 是否先沿用 Electron 单写入者方案。集成时优先将本实验的简化行替换为 B 核定的模型，保持只读查询与授权派发分开。
