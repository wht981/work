# 材料、工作位置与可选 Git 引用（#68 / P2-G）

依据 `design/api/domains/files/contract.json` 与 `design/api/domains/files/README.md`，
作为共享 Core SQLite 连接上的领域门面实现 files 域 13 个公开动作、5 类事件与
不可变版本观测。公共请求/对象/事件类型全部复用 `handoff::api::files`，不另建第二套。

## 入口与接线

- `init(db)`：在同一连接/接入事务内运行 `files_*` 前缀幂等 DDL，不开第二个数据库或连接。
  这些表未并入 `core/migrations/` 与 `user_version`，由 #74 统一核对迁移关系。
- `MaterialsDomain::new(db)` / `with_actor(db, actor)`：写动作各自开启一个
  `Immediate` 事务，不嵌套；拒绝或冲突整笔回滚，仅业务对象与修订不变。
- `events(db)`：按 `seq` 读取最小事件信封（只含标识、修订、时刻，不含路径/原文/凭据）。
- 动作：`browse_materials`、`register_material`、`select_reference`、`remove_reference`、
  `preview_reference`、`revoke_source`、`inspect_location`、`read_material`、
  `disclose_reference`、`read_git`、`inspect_git`、`preview_git`、`submit_git`。
- 可信观测：`observe_source_state`（available/unavailable 经可信核实互转，撤回不可复活）、
  `observe_material_version`（Updated/Duplicate/Conflict/Historical/Resync）。

## 窄端口（可替换、测试零真实 IO）

- `ScopeAccessPort`：每次外部文件/Git 读取前核对范围、主机、选定根与目录，
  以及有效期与撤回。`DenyAllScope` 缺省拒绝。打开/绑定 Project 或选择工作位置
  绝不自动授予目录访问；位置绑定后仍须逐次核对。
- `SourceReadPort`：目录候选核实（`InspectRequest`）与按片段读取（`ReadRequest`）。
- `GitReadPort`：核对本地仓库、工作树、分支、提交与分路径差异；Git 是可选能力，
  端口缺席或位置未绑定检出时返回 `Unsupported`，不伪造 Git 事实。
- `GitRunPort`：Git 派发（`submit`）与原尝试只读核对（`reconcile`）及批准核对
  （`authorize`，E 域 #70 实现）；`InspectGit` 带 `runId` 时只调用 `reconcile`。
- `DisclosePort`：披露许可（`authorize`，默认拒绝）与交付（`deliver`）。
- `SelectionPort`：手选快照登记处（04 域，#74 接线），`selectionId` 只解析核心
  已接收的范围与快照，不接受界面自报路径或可信身份。
- `ProjectFactPort`：项目与来源关联事实（#67 接线）。

## 目录与路径边界

候选定位串只接受相对片段：绝对路径、`..`/`~` 段、NUL 与控制字符在调用外部端口
之前即以 `Denied` 拒绝，外部读取增量严格为 0。主机返回的规范路径同样经词法
规范化与前缀包含校验（`/work/root2` 不属于 `/work/root`），符号链接逃逸
（`link_escaped`）拒绝并丢弃事实。无法在解析前预知的符号链接/前缀越界需要
一次主机解析调用才能识别；该次不登记位置、不读取正文，之后重放命中拒绝结果零外调。

## F3 适配：external_read 缺 requestId

`InspectLocation`、`ReadMaterial`、`InspectGit` 在候选 `files/contract.json` 中是
`external_read` 却没有 `requestId`，与 v0.1 MESSAGING 的“核对/外部读取前持久登记
操作去重标识，重复标识只读本地结果”存在张力（ADR 0009 `gaps` 记为 open）。
本模块在不改 `contracts/` 的前提下适配：

1. 这三个方法要求调用方传入内部去重标识 `request_key`，并在**调用外部端口之前**于
   `files_lookups` 登记 `(actor, request_key, action, frozen请求参数指纹)`；只有
   通过全部本地/权限/修订校验、即将外调时才登记外读计数（`external=1`）。预检拒绝
   不写台账、外调为 0。
2. 同一标识同参重放直接返回已登记结果（`Ok` 或拒绝），零外调；同标识异参返回
   `conflict`；同标识已登记但 `result IS NULL`（模拟崩溃/中断）按 `Unknown` 处理，
   不自动重发，需新标识主动核对。
3. 该台账与事实同库持久化，重开同一 SQLite 文件后仍生效；不承诺跨进程并发。
4. 是否把 `requestId` 补进公共契约由 #74 决定。

## 版本、选区与换版

- 材料版本不可变：同序号同内容为重复事实零副作用；同序号异内容隔离为 `conflict`
  不覆盖；下一序号前移当前版本指针并递增修订；迟到旧序号归原版登记、不前移指针；
  序号缺口 `Resync` 不应用。
- `Reference` 选区端点用 UTF-16 码元，校验不越界、不切开代理对、非空；`anchor > focus`
  时规范化为 `[end, start)` 并保留 `backward` 方向。二进制不接受文本偏移。
- 版本变化后旧引用保留原版本与原选区；预览/读取返回 `Stale`（`relocate=false`，
  无确认映射不把旧偏移套到新正文），不丢原草稿与原选区。
- `ReadMaterial` 在发起前与接收时都复核位置/引用修订、来源状态、版本与读权；
  撤回或换版丢弃在途内容，之后零读取、零披露。
- `RevokeSource` 清除派生正文缓存，保留出处/事件/草稿；已交还副本无法收回，列在
  `retained` 供人处理；撤回后重放不泄露旧内容。

## 测试

```sh
sh core/src/materials/run_tests.sh
```

脚本核对 `core/src/lib.rs` 干净后备份、临时加入 `pub mod materials;`、运行
`sh app/cargo.sh test --locked --offline -p records`，并由 trap 在退出/中断时恢复
原 `lib.rs`。当前模块有 21 项测试（含全部 13 个 contract 动作、F3 重放/冲突/崩溃
与重开持久化、范围越权零外调、换版选区保留、迟到旧版不覆盖、Git 可选降级与
原子回滚），覆盖 100+ 条断言，仅使用内存/临时 SQLite 与纯模拟端口。
