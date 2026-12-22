# Work · 本地交接试用

在当前专属工作树根目录，手动运行下方命令打开 Mac 窗口。只试用合成文字。所有手选条目均内置，不扫描目录或个人账户。

```sh
git work quiet preview --manual --dir .
```

启动后使用 [P0-D 的 D13 工作台](../ui/README.md)，直接进入「论文阅读 / 点积为什么要缩放？」会话。这里的笔记只存本机。其他会话、简报和任务保留原型体验，重开重置。

1. 在正文滚动并选一句。新档案会出现机器人脸和「1 项新交付」，展开后点「确定输入框的回车行为」。随时可用 ⌘ + 句号重新查看。核对 WK-42、C 版、依据和时间。新档案没有 B 版证据。只有历史记录已导入时才显示 B 版对照。按 Esc 回到原选区。
2. 在原工作台的输入框写半句，反向选中几字。重新打开交付，点「回车换行」切到 WK-43，点「暂缓」。回到草稿直接续写。再次打开可恢复处理，也可以切回「回车发送」的 WK-42，点「退回修改」，写意见并确认。两份决定分别记录，没有外发。未确认的意见不存入决定。
3. 等待「已存本机」后用 ⌘Q 完全退出。再运行同一命令，核对正文位置、草稿、当前选区和焦点。用 ⌘ + 句号核对报告和处理记录。关窗只隐藏窗口，可从 Dock 再打开。没有独立后台。

首次在其他检出运行前准备 Xcode 命令行工具、Rust 和 rustfmt、Node.js、npm 以及用于无头测试的 Chrome，先执行 `npm ci`。本机验证用 macOS arm64、Rust 1.100.1、Tauri 2.13.1、rusqlite 0.38.0。当前工作树另有已隔离的本地 Rust 工具链与依赖缓存，脚本优先使用它们。其他工作树默认用自己的 Cargo。锁文件已纳入版本管理。npm 本地构建先从 Rust 契约生成类型、API 参考和结构清单，再编译 TypeScript，由 Tauri 内嵌资源。详见[契约开发说明](../contracts/README.md)。无需常驻 Web 服务器。

## 复核

```sh
npm run test:contract
npm run test:anchor
git work quiet test --dir .
git work quiet visual --dir .
git work quiet e2e --dir .
git work test
git work quality --app
```

- test:contract 检查 [IPC v1](../contracts/API.md) 声明、调用和存储。test:anchor 在四档窗口验证 D13 机器人脸、拖动、键盘和展开锚点。
- test 运行 Rust 工作区和三档无头 Chrome。visual 另存截图，路径由命令输出。浏览器只使用模拟页面响应。
- e2e 在两个独立临时档案里共运行七个隐藏、不可聚焦的 Tauri 进程。write 和 verify 验证错误码、换选、决定与重开。应用退出后用 macOS 的 /usr/bin/sqlite3 只更新临时样本中 WK-42 的目标版本。stale 验证 C 版只读、拒绝旧决定和草稿续写，held 再次重开验证 WK-43 的暂缓状态与最新草稿。第二个档案的 returns、switched、both 验证无 B 报告、退回后换选重开、两份退回不再待验收、拒绝重复退回和迟到 B 的实际依据。七次均须输出 PASS。探针走页面 IPC 和 SQLite，未模拟系统菜单或输入法。临时档案运行后自动移除，手动试用保存在本工作树的 `.local/preview/work.sqlite`。
- [各模块独立命令与预期](../contracts/README.md) · [接口与兼容决定](../engineering/decisions/0003-handoff-v1.md) · [开发计划](../engineering/DELIVERY.md)

## 恢复演练

```sh
sh app/cargo.sh test --locked -p records migration_full_rollback_backup_restore_and_retry
sh app/cargo.sh test --locked -p records interrupted_upgrade_is_retryable
```

两条命令只对临时样本操作。第一条限制 SQLite 页数触发 SQLITE_FULL，确认事务退回 001。读取同目录的 `work.v1.bak` 备份，复制到新路径，核对旧现场，再升级到 002、重开并比较修订、草稿和报告。第二条在未提交时退出子进程，再读旧库并重试升级。001 为本次提供的旧格式样本，没有迁移 P0 或个人档案。若实际试用出现保存错误，先保留当前文字和原库。可以重试保存草稿，重试仍按原修订检查，不覆盖其他窗口的更新。未存的决定需重新确认。真实恢复依[发布与恢复规范](../engineering/RELEASE.md)另验。

未验证真实账号、Codex、跨客户端写权、系统组字、前台 Dock 与菜单、隔夜、安装包和发布。模拟派发不在页面命令中。当前持久化交接只支持两份样例中一次查看一份，跨版本自动定位和综合判断留给后续模块。
