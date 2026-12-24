# core/src/chat — 对话、消息、草稿与接续（Issue #66）

chat 域核心后端模块，覆盖 `design/api/domains/chat/contract.json` 全部 8 个
动作：ReadChat（list/targets/messages/detail/checkpoints/restore/impact 七
视图）、CreateChat（含分叉）、ChangeChat（archive/restore/delete）、
SelectChatTarget、SaveMessage、CorrectMessageTarget、SaveCheckpoint、
RelocateCheckpoint。公共输入/输出类型一律复用 `handoff::api::chat`，本模块
不私建第二套公共类型。

## 结构

- `mod.rs` — `Chat` 结构、窄端口 trait、共享类型与工具函数。
- `store.rs` — `chat_` 前缀表的幂等 DDL、行映射、requestId 账本、事件、
  分页游标。
- `actions.rs` — 8 个契约动作 + `open_draft` + `observe_catalog`。
- `send.rs` — 发送门控、尝试账本、迟到回执、主动核对、入站登记。
- `tests.rs` / `scenario_tests.rs` — 单元测试与十情景/A→B→A 对照。
- `run_tests.sh` — 独立可复跑测试入口（见下）。

## 窄端口（不实现第二套派发）

- `ChatHarnessPort`：路由快照、许可查询/核销（`spend_grant` 在发送事务内
  调用，与尝试登记同库同事务）、时钟、在线性、实时读取、材料状态。
- `ChatExecutionPort`：`submit`（派发冻结快照）与 `reconcile`（受理查询）。
  执行派发与许可核销策略本身归 #70（`core/src/dispatch/`）；本模块在路由/
  目标/目录/许可/线程写权任一前置失败时**零外调**。

## draftId 是领域内部行为（非新增 IPC 动作）

候选契约没有独立 CreateDraft 动作（设计已知点 F6）。按 chat README「首次
打开分配稳定 draftId」，`open_draft` 在领域内部实现：同一 Chat 重复打开
返回同一 draftId（幂等），初始修订 0，不产生事件。只有明确的保存动作
（SaveCheckpoint / RelocateCheckpoint）才产生可跨重开恢复的持久修订；
未保存的视图缓冲不冒充已保存修订。缺/错 draftId 一律 `invalid` 拒绝。

## 选区与 UTF-16

选区偏移按 UTF-16 码元计（与桌面 v1 Anchor 一致）。反向选区
（anchor > focus）合法且原样保留方向；偏移切开 UTF-16 代理对、负偏移、
越界均 `invalid` 拒绝，失败零副作用（草稿修订不动、无事件）。恢复时同时
返回光标位置、方向与滚动位置。

## 环境切换与迟到回执

- 每次 SelectChatTarget 选择序号单调递增（含切回 A：A1→B2→A3）。
- 目录响应按（选择序号, revision）接纳：错序号、过期、不完整、修订不更高
  一律丢弃，零副作用；expiry 只是单次响应 TTL，不参与新旧排序。
- 迟到回执逐字段核对原尝试冻结归属（chat/route/selection/generation/
  thread/message），错属、重复、矛盾一律忽略或隔离，只更新原 attempt，
  绝不触碰草稿、选区、其他聊天或其他尝试。Unknown 绝不自动重发。
- 许可绑定（环境, 模型, 连接代次）：跨环境切换不继承，同名环境换代后旧
  批准与旧目录不可作为发送依据。
- ChatTarget 按 `routeId` 在同 Chat 内解析（relay 42-41-chat-target-route）。

## F5 位置双写一致性

接续点同时保存草稿选区（anchor/focus/scrollTop/focusArea）与材料位置
（materialId/materialVersionId/positionId）。二者一致性规则：`focus_area
== "material"` 时材料三元组必须齐全；材料位置缺任一项整笔 `invalid`。
恢复时若材料已换版，降级为 relocate 模式：返回草稿与草稿选区、清掉旧
材料定位并提示重新定位，不自动投射旧选区。

## 最小内容留存

遵守 API-IMPLEMENTATION 最小内容留存未决约束（owner 未决项未扩大前）：
本模块只保存契约/本地交接必要的草稿文本、选区、引用 id 列表、尝试冻结
快照与状态，不保存额外原始聊天正文或材料副本；原始内容留在原生
Harness，经 `ChatHarnessPort::read_live`/`material` 窄端口按需读取。

## 持久化说明（供 #74 核对迁移合并）

复用同一 Core SQLite 连接，不新建库文件；`store::init` 在模块初始化事务
内幂等建表（全部 `chat_` 前缀，含 `chat_ids` 计数器、`chat_requests`
requestId 账本、`chat_events` 事件、`chat_tombstones` 删除墓碑）。未触碰
`core/migrations/`；若 #74 合并迁移，把这些 DDL 折算进迁移链即可，语义
等价（全部 `IF NOT EXISTS`）。

## 已知契约缺口（留给 #74）

- CreateChat 的 `referenceIds` 在公共 `Chat` 类型无落点：本模块存于
  `chat_fork_refs` 侧表，不回读进 `Chat`。
- 公共 `Checkpoint` 类型无 text/refs 字段：正文与引用存内部列，restore
  视图单独返回。
- ChangeChat 的 delete 分支返回 `delete_receipt` 而非 Chat（候选契约的
  DeleteReceipt 在公共类型中暂无对应，结果为内部 `ChangeChatResult`）。
- 分页游标过期用 `invalid`（契约未定义专用错误码）。
- reconcile 在 accepted 态不重复查询（终态经 `apply_receipt` 推送抵达），
  与模拟器「终态可再查一次」存在一处有意差异。

## 测试

```sh
sh core/src/chat/run_tests.sh
```

脚本备份 `core/src/lib.rs`（mktemp + trap 恢复），临时挂载
`pub mod chat;`，跑 `sh app/cargo.sh test --locked --offline -p records`，
结束逐字节恢复并核对 `git diff --exit-code core/src/lib.rs` 为空。模块
29 个测试（正常/失败路径、边界、恢复重开、错误分类、零副作用计数），
另与 `tools/api-fixtures/chat/scenarios.py --check` 的十情景计数对照
（ready/unknown/not-sent/revoked/expired/accepted 及 A→B→A 的草稿与
回执归属）。
