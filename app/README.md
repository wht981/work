# Work · 本地交接试用

在当前专属工作树根目录，手动运行下方命令打开 Mac 窗口。只试用合成文字。所有手选条目均内置，不扫描目录或个人账户。

```sh
git work quiet preview --manual --dir .
```

1. 滚动论文并选一句。点击右上角双眼提示或按 ⌘ + 句号，核对 Work 前端 WK-42、C 版、依据和时间。按 Esc 回到原选区。
2. 写半句，反向选中几字。打开交付并填写本地意见，选「暂缓」或「退回」。回到草稿直接续写。需要对照时在「手选交付」换成输入法报告，回到阅读后再点提示。两项决定分别保留。
3. 看到「已存本机」后用 ⌘Q 完全退出。再次运行同一命令，核对位置、两处选区、草稿和决定。关窗只隐藏窗口，可从 Dock 再打开。没有独立后台。意见框只有按下决定按钮才记入决定。

首次在其他检出运行前准备 Xcode 命令行工具、Rust 和 rustfmt、Node.js、npm 以及用于无头测试的 Chrome，先执行 `npm ci`。本机验证用 macOS arm64、Rust 1.100.1、Tauri 2.13.1、rusqlite 0.38.0。当前工作树另有已隔离的本地 Rust 工具链与依赖缓存，脚本优先使用它们。其他工作树默认用自己的 Cargo。锁文件已纳入版本管理。npm 构建先编译 TypeScript，Tauri 再内嵌资源。无需常驻 Web 服务器。

## 复核

```sh
git work quiet test --dir .
git work quiet visual --dir .
git work quiet e2e --dir .
git work test
git work quality --app
```

- test 运行 Rust 工作区和两档无头 Chrome。visual 另存截图，路径由命令输出。浏览器只使用模拟页面响应。
- e2e 在同一临时档案里运行两次真正的隐藏、不可聚焦的 Tauri 进程。第一次换选、暂缓、拒绝伪授权并退回，第二次检查恢复。两次都须输出 PASS。探针走页面 IPC 和 SQLite，未模拟系统菜单或输入法。临时档案运行后自动移除，手动试用保存在本工作树的 `.local/preview/work.sqlite`。
- [各模块独立命令与预期](../contracts/README.md) · [接口与兼容决定](../engineering/decisions/0003-handoff-v1.md) · [开发计划](../engineering/DELIVERY.md)

## 恢复演练

```sh
sh app/cargo.sh test --locked -p records migration_full_rollback_backup_restore_and_retry
sh app/cargo.sh test --locked -p records interrupted_upgrade_is_retryable
```

两条命令只对临时样本操作。第一条限制 SQLite 页数触发 SQLITE_FULL，确认事务退回 001。读取同目录的 `work.v1.bak` 备份，复制到新路径，核对旧现场，再升级到 002、重开并比较修订、草稿和报告。第二条在未提交时退出子进程，再读旧库并重试升级。001 为本次提供的旧格式样本，没有迁移 P0 或个人档案。若实际试用出现保存错误，先保留当前文字和原库。可以重试保存草稿，重试仍按原修订检查，不覆盖其他窗口的更新。未存的决定需重新确认。真实恢复依[发布与恢复规范](../engineering/RELEASE.md)另验。

未验证真实账号、Codex、跨客户端写权、系统组字、前台 Dock 与菜单、隔夜、安装包和发布。模拟派发不在页面命令中。当前桌面只支持两份样例中一次查看一份，跨版本自动定位和综合判断留给后续模块。
