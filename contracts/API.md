# 桌面交接 IPC v1

Mac 窗口内的工作台通过 Tauri 调用本机 Rust 核心。这里没有 HTTP 服务、通用文件访问、账号、授权或派发接口。只有内置主页面可调用。证据来自核心，页面不能用正文、路径或授权标记替换证据。

## 调用顺序

[页面适配](../ui/main.ts)统一经带类型的 `call` 调用。表内参数是传给 `invoke` 的整个对象。成功值由 Promise 返回，失败则拒绝。以 [Rust 定义](src/lib.rs)、[命令表](src/ipc.rs)和[生成的声明](desktop.d.ts)为准。

| 命令 | 参数 | 成功值与效果 |
| --- | --- | --- |
| `read` | 无 | `Reading` 包含 `protocol: 1`、论文原文 `paper` 和快照各字段。新窗口先读，协议不支持时禁止写入 |
| `select_report` | `{ expected, event }` | `Snapshot` 含 `revision, scene, report, decision`。在内置目录换选，返回这份报告的有效决定 |
| `save` | `{ change: { expected, scene, decision } }` | 新修订号。现场与可选决定同一事务写入，`decision: null` 或旧客户端省略该字段只保存现场 |
| `finish` | `{ quit }` | 无业务返回值。false 隐藏，true 退出。先完成输入并等保存队列清空，保存失败时保留窗口 |

例子使用[隔离样本](sample.json)。实际页面先保存当前编辑，再换选。只有在用户确认暂缓时才执行最后一次写入。

```ts
const start = await call("read", undefined)
if (start.protocol !== 1) throw Error("incompatible")
const selected = await call("select_report", {
  expected: start.revision, event: "ime-c"
})
const { target, version, event } = selected.report
const revision = await call("save", { change: {
  expected: selected.revision, scene: selected.scene,
  decision: { target, version, event, action: "defer", reason: "" }
} })
```

- 同一档案共用一个修订号。每次换选或保存必须带最近一次成功的修订号，成功加一。依序等待，冲突时整笔拒绝。不要用最新修订号自动覆盖，更不能把失败的决定套用到另一份报告。
- 只可手选 `design-c`（WK-42）和 `ime-c`（WK-43），均为 C 版。界面合为一个入口，决定按目标、版本、事件分别记录。WK-42 的 B 版是只读历史示例。`test-b` 不可换选，也不能证明 C 版通过。
- 决定允许 `defer`、`return`、`resume`。意见上限 500 个 UTF-16 码元。恢复处理只允许在暂缓后使用，意见须为空，留下本地记录，之后快照的有效决定为 null。所有动作都不启动客户端。
- `scene` 固定为 `paper:scale` 第 1 版。草稿换行用 LF，最多 8192 个 UTF-16 码元。焦点为 `paper` 或 `draft`。正文和笔记各用一个 Anchor，起止是非递减的 UTF-16 偏移，不能切开代理对。方向为 `forward`、`backward` 或 `none`。滚动是 0 到 1000000 的整数像素。
- `sender` 拒绝来源，`unavailable` 或 `locked` 表示不可读或锁异常，`stale selection` 拒绝换选，`invalid` 或 `conflict or invalid change` 拒绝写入，`hide` 表示隐藏失败。参数解码也可由 Tauri 直接拒绝。显示未保存，保留文字，按原修订重试草稿。意见另行确认。命令返回中断时先重读核实。
- 测试探针只在隐藏的临时档案下生效，不属于产品接口。

## 怎样防止两端漂移

1. 先改 Rust 数据定义和命令映射，同步这里的语义、兼容样例和 [ADR](../engineering/decisions/0004-desktop-ipc.md)。运行 `npm run contract:generate`，连同声明差异一起提交。生成器从 Rust 字段生成结构，命令名及参数封装由命令表显式维护。
2. `npm run test:contract` 比对声明，编译前端，校验旧请求、拒绝条件、撤回暂缓和存储恢复。禁止只手改声明。工作区测试也会对声明做逐字比对。
3. `npm run test:ui` 在同一份样本上验证交互、拒写和协议不兼容。模拟器仅用于页面测试。再跑 `git work quiet e2e --dir .`，用两个真实隐藏窗口进程验证命令注册、参数封装、SQLite 和完全重开。类型检查不能替代这一步。
4. 先提供兼容读取和拒绝用例，再切换页面。破坏性修改提升协议版本，独立于数据库版本。消费方全通过并获授权后再移除旧入口。
