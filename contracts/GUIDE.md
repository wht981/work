# 本地调用示例与恢复

[IPC 接口参考](API.md)从 Rust 生成。本页记录开发者维护的流程和恢复示例。Mac 工作台的 [call](../ui/main.ts) 只连接内嵌核心。这里没有 HTTP 服务、通用文件访问、账号、授权或派发接口。证据由核心提供。

例子使用[隔离样本](sample.json)。实际页面先保存当前编辑，再换选。只有在用户确认暂缓时才执行最后一次写入。

```ts
const start = await call("read", undefined)
if (start.protocol !== 1) throw Error("incompatible")
const selected = await call("select_report", {
  expected: start.revision, event: "ime-c"
})
const { target, version, event } = selected.report
if (!selected.review?.second.can_defer) throw Error("defer unavailable")
const revision = await call("save", { change: {
  expected: selected.revision, scene: selected.scene,
  decision: { target, version, event, action: "defer", reason: "" }
} })
```

- read 和 select_report 返回 review。first、second 各自给出身份、版本、决定、待验收状态及允许动作。queue_pending 决定是否进验收队列，all_returned 表示两份均退回。history 为 null 时不显示 B 版结论。旧核心缺少 review 时关闭处理动作，仍可保存笔记。
- save 保持返回修订号。写决定后 read 核对事件、修订并渲染核心状态。已保存但读回失败时重开核对，不能重发决定。
- 同一档案共用一个修订号。每次换选或保存必须带最近一次成功的修订号，成功加一。依序等待，冲突时整笔拒绝。不要用最新修订号自动覆盖，更不能把失败的决定套用到另一份报告。
- `current_version` 是任务现行版本。与所选报告不一致时，仅展示历史依据，不允许决定，仍可保存和恢复笔记。换选过期事件失败时保留原选择和修订。
- 冻结的 v1 清单只列各命令独有的错误。兼容检查读取时补入旧版文档已承诺的共用错误 `sender` 与 `invalid`，无 Git 历史的源码归档也会检查这两项。
- 各命令可返回的业务错误见 [DesktopErrors](desktop.d.ts)。`sender` 拒绝来源，`unavailable` 或 `locked` 表示不可读或锁异常，`stale selection` 拒绝换选，`invalid` 或 `conflict or invalid change` 拒绝写入，`hide` 表示隐藏失败。参数解码也可由 Tauri 直接拒绝。明确拒绝保存时保留文字，只能由用户按原修订重试草稿。意见另行确认。明确拒绝换选后，读回确认原选择、决定、现场与修订仍一致才继续操作。
- save 或 select_report 丢失回执时，只调用一次 read 核对。协议、修订加一、材料及版本、选区、焦点、滚动、草稿、报告身份和现行版本都要匹配。保存决定时还要核对动作及意见，恢复处理后应无有效决定。换选时核对所请求的报告及其已有决定。桌面 v1 两份目标的来源和账号固定为 `manual/sample`。直接回执或丢回复后的读回与该范围不符时，结果未知并停止写入，不追加读取或重放。决定还须与 review 对应条目一致。
- 回执丢失后即使读到原修订，也无法据此确认请求已被拒绝。核对失败或不一致时标为未知，停止后续写入、换选和重试，保留当前窗口中的草稿与意见。退出前请自行留存未确认文字，重开后核对本机记录。不要自动重放。
- 测试探针只在隐藏的临时档案下生效，不属于产品接口。
