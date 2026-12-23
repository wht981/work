# 0009 公共 API v0.1 契约命名空间、错误模型与协商

2026-12-24 · P1-K [#63](https://github.com/wht981/work/issues/63) · 关联 [0005](0005-desktop-contract.md)、[0007](0007-backend-boundaries.md)、[兼容与回退](../../design/api/v0.1/COMPATIBILITY.md)

## 背景

#62 下的八域候选设计（#38、#41–#48）已合入 `design/api/`。实现这些设计前需要一份唯一的公共契约源：覆盖身份、目标与路由、消息、权限与授权、执行尝试、回执、事件及交付所需最小引用，并定义版本与能力协商和错误模型。现有 `contracts/` 只承载桌面 IPC v1（四命令），其命令、错误语义和生成物必须保持不变。

## 已选方案

1. **独立命名空间**。在 `contracts/src/api/` 新增公共 API v0.1，与桌面 IPC v1（`contracts/src/desktop.rs`）并列共存、互不重名。桌面 v1 的命令、记录、错误名、生成物和兼容基线一行未改。
2. **Rust 为唯一源**。八个域的对象、事件与动作按各自已评审的 `design/api/domains/*/contract.json` 逐字段映射为 Rust 记录（`id`/`string`/`timestamp`→`String`，`integer`→`i64`，`number`→`f64`，`boolean`→`bool`，`?`→`Option`，`[]`→`Vec`），线上字段名沿用设计稿的 camelCase，未知字段一律拒绝。一致性由测试双向保证：描述符与入库的 `contracts/api.v0.1.schema.json` 相等，且与八份设计 contract.json 的 exports（字段、状态、效果、权限）完全一致。
3. **版本与能力协商**。客户端先发送 `ApiHello`（支持版本列表、必需与可选能力），核心返回 `ApiWelcome`：无共同版本拒绝；必需能力不在注册表（未知能力）拒绝；必需的读取类能力缺失拒绝；必需的非读取类能力缺失只读降级（`read_only`），降级不推断任何写入或执行权；可选能力缺失只从授予集排除。能力按 `<域>.<权限>` 命名，注册表由动作目录自动派生。
4. **动作目录校验**。`check_action` 在核心授权判定之前做契约级检查：动作名必须在目录中，缺少必需的目标引用返回 `target_missing`，目标类型不符返回 `target_mismatch`，未知字段、缺必需字段或类型错误返回 `invalid`，协商拒绝或能力未授予时禁止调用。通过校验不代表授权，核心仍在执行时重新判定。
5. **错误模型**。统一 `ApiError{ code, reason, scope, allowed }`：稳定代码、人读原因、适用范围和允许动作。代码不复用核心内部判断名（Denied、Conflict、Revoked、Expired、Stale、Busy、NotSent、Unknown、Accepted），由测试保证。
6. **生成物**。`contracts/api.generate.cjs` 从 Rust 例子 `api_bindings` 生成 `api.v0.1.schema.json`、`api.v0.1.d.ts`、`API-v0.1.md`；`api.sample.v0.1.json` 提供全部 63 个脱敏合成实例，Rust 测试逐一往返，Node 测试核对样例与清单一致。新旧样例与旧桌面契约回归各自独立通过。
7. **错误映射、事件信封与缺口清单**。描述符除错误目录外另含三节：`errorMapping`（canonical 码 ↔ v1 线字符串 ↔ 内部判定名 ↔ 各域候选名）、`eventEnvelope`（规范信封与逐域偏差）、`gaps`（契约缺口与建模张力）。三者都是数据而非散文，由测试保证覆盖（见下节）。

## 取舍

- 完整镜像八域 exports 而非裁剪子集：#64/#65 模拟器和 P2 各线都需要同一份类型对照，部分类型会制造第二处真相。代价是首版清单较大，未决字段以 `Option` 和状态文档标记。
- 动作目录只做结构校验，业务授权、去重入账和写权判定留在核心（ADR 0007）。契约层不新增进程、命令通道或第二套存储。
- 状态集合（如 Run 的六种状态）在线上保留为字符串加文档化取值，未知枚举由消费方按兼容稿禁用相关动作，而不是让解码直接失败。

## 影响与兼容策略

- 升级顺序：兼容核心先行。本交付只提供类型、协商与校验，不接产品、不改 UI、不覆盖桌面 IPC。#74 集成时才把 v0.1 接入核心；消费者迁移完成、旧调用验证通过、回退窗口结束且另获批准后，才可讨论移除旧入口。
- 失败与回退：任何 v0.1 路径失败保持旧行为——桌面 v1 四命令与旧消费者不受影响；记录具体版本和复现路径，停止有副作用的操作，回到只读或旧页面配兼容核心。
- `npm run contract:*` 系列脚本不感知新命名空间；把 v0.1 生成检查挂进根 `package.json` 属于根文件变更，留给集成会话在合入时完成。当前独立入口：`node contracts/api.generate.cjs --check`、`node --test contracts/api.test.cjs`、`sh app/cargo.sh test --locked -p handoff`。
- 最小内容留存、原尝试未知时是否允许接管仍是本人未决事项（见 API-IMPLEMENTATION），本契约不扩大留存、不授权接管。

## 兼容映射与未决项

以下来自 2026-12-24 对 main 2dc0a7a 的只读跨域审查（协调者转交），全部核实后吸收为契约数据；无法在本任务内修改源域的冲突保留为显式映射与未决项，不改 `design/`。

**错误映射（F1）**。候选域的错误名存在两套命名与三处语义冲突，v0.1 以 canonical 蛇形码为唯一线上码，`errorMapping` 逐行登记：project 的 `reused`（同号换内容）对应 chat/coordination 的 `conflict`，project 的 `conflict`（旧修订）对应 chat/coordination 的 `stale`——两组语义正好互换，映射以含义为准；`unavailable` 在 chat 指持久化失败、在 files/project 指来源暂时无法核实，两义保留在候选层；delivery 用 PascalCase（`SourceConflict`、`Clarify`、`WrongEvidence`、`CorrectionRequired`、`NoSupport`、`ExplainDisagreement`），仅作映射来源，线上不出现。桌面 v1 的五个冻结错误串（`hide`、`unavailable`、`locked`、`conflict or invalid change`、`stale selection`，含带空格者）原样列入映射或标记为桌面专属；core `Outcome` 九名只作内部判定，`NotSent`、`Accepted` 是结果类别，永不映射为错误码。测试保证：映射覆盖全部 canonical 码与全部冻结 v1 串，无 canonical 码与内部判定名撞名。

**事件信封（F2）**。规范信封：身份字段 `eventId`、时间戳字段 `occurredAt`，缺时间戳的事件按修订排序，消费方不得编造时间。已核实偏差全部列入 `eventEnvelope.deviations` 并标适配未决：events 域 `ViewChanged` 身份字段叫 `id`（其余七域 `eventId`）；时间戳有 `at`（coordination、files、project）、`occurredAt`（execution）、`recordedAt`（delivery 四事件）三种写法；chat 的 `ChatChanged`、`MessageSaved`、`CheckpointSaved` 无时间戳。镜像保留设计稿字段名，不改 design。

**契约缺口（F3、F7–F12 等）**。`gaps` 逐条登记：files 域 `InspectLocation`/`ReadMaterial`/`InspectGit` 是 `external_read` 却无 `requestId`，与核对操作先登记去重标识的规则有张力（open）；harness Session 分叉只保留 `cutoffId` 缺 `cutoffRevision`（open）；delivery `Decision.action`（采纳/退回/验收）、execution `DecideExecutionGrant.decision`（允许/拒绝）、execution `Receipt.kind`（未发证明/受理/进展/成功/失败/中断）的枚举值只存在于 README，contract.json 中是自由 string，v0.1 保持 string 并固化候选闭合集（open，待设计稿补齐）；events 域 `SubscribeView`/`CancelView`/`RebuildView` 分类 read/read 却改变视图状态，按「不写业务事实、无外部副作用」解释（documented）；`phase`/`state`/`active` 跨域撞名按域命名空间保留（documented）；`version` 三义（Delivery.version / ArtifactVersion.version / Run.targetVersion）由所在类型区分（documented）；`not_sent`/`not-sent` 两种拼写线上统一蛇形 `not_sent`（documented）。

**只读降级可观察（验收点）**。能力缺失的只读降级在类型层可观察：`ApiWelcome.verdict`、`refused[]`（含 code 与 reason）和降级后 `check_action` 返回的 `ApiError.allowed` 都是数据字段，测试逐项断言，不停留在文档。

## 重新讨论条件

- 八域设计 contract.json 修订（描述符一致性测试会立即失败，须随设计评审同步更新并记录版本）。
- 需要破坏 v0.1 线上形状（删字段、改类型、加必填输入）时，按新版本协商并另立 ADR。
- #74 接入时发现动作目录或能力粒度不够用，先由集成方交付兼容补丁。
