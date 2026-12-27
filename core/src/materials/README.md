# 材料、工作位置与可选 Git 引用（#68 / P2-G）

## 模块边界

- 稳定约束 材料模块维护引用和 Git 计划。预览不执行，提交必须重新核对授权与目标。
- 当前实现 从 [Git 计划](domain/git_plan/README.md) 查预览、风险和提交入口。仓库位置规则与提交权限分别处理。
- 演化条件 若增加风险需要在预览和提交复制判断，先比较冻结与实时规则，再决定提取共用判断还是分别保留。
- 入口 `domain/git_plan/preview.rs#preview_git`
- 反例 `tests/git_preview.rs#preview_git_risks_and_frozen_plan`

依据 `design/api/domains/files/contract.json` 与 `design/api/domains/files/README.md`，
作为共享 Core SQLite 连接上的领域门面实现 files 域 13 个公开动作、5 类事件与
不可变版本观测。公共请求/对象/事件类型全部复用 `handoff::api::files`，不另建第二套。

## #159 普通文件与受限新建

在任务树根目录离线复跑。第一条验证无 Git 的目录能读选定版本，路径越界或版本绑定到其他位置时文件端口收到零次读取。第二条验证新建前复核、重放和重开。

```sh
sh app/cargo.sh test --locked --offline -p records --lib plain_material_reads_only_the_bound_location_and_relative_file
sh app/cargo.sh test --locked --offline -p records --lib materials::tests::git_create::
```

文件的相对位置与版本归属在 [read.rs](domain/read.rs) 核对。打开文件时的真实路径与链接仍须由来源端口核实。
新建只用[仓库替身](tests/git_fixture.rs)和隔离 SQLite。沿用 `PreviewGit`、`SubmitGit` 与 `InspectGit`，详见[计划约束](domain/git_plan/README.md)。旧执行端口缺少批准时的目标或当前快照时返回 `Unsupported`。回退时停止装配执行端口，保留材料读取、预览与已有尝试，按原 Run 由有权的只读端核对。不能核实时保留未知，不清理原文件或工作树。

单跑 `sh app/cargo.sh test --locked --offline -p records --lib materials::tests::git_create::create_recheck_`。保留目标编号，把目标移到同一根下另一个父目录。旧许可派发 0 次，重新预览并批准后只创建 1 次。模拟创建中断后重开，换址不能取得已核实回执，也不能用新计划重发。

单跑 `sh app/cargo.sh test --locked --offline -p records --lib materials::tests::git_create::create_non_head_base_`。原检出保持 `sha-d`，批准从已登记的 `sha-m` 创建。替身在批准时用仓库和计划中的提交标识查出对象，随原 Run 保留。缺少批准依据或执行前找不到基准时派发 0 次。中断重开后，即使另批了从 `sha-d` 开始的计划，也只核对原目标，目标 HEAD 缺失或不等于 `sha-m` 时拒绝签回。

## 只改 Git 预览提示

从 [files 契约](../../../contracts/src/api/files.rs) 的 `PreviewGit`、`GitPlan.risks` 和 `SubmitGit` 开始。
`Core::compose_materials_preview_git` 调用 [MaterialsDomain::preview_git](domain/git_plan/preview.rs)。
预览先检查读取权限、仓库归属和可用状态，只用已有事实。它在本地事务中保存计划，计划五分钟后过期，不刷新 Git、不申请批准、不执行。

- 改新建工作树的占用提示顺序时，只看 `create` 分支和同文件的 `creation_risks`，对照 [双占用用例](tests/git_preview.rs) 的 `create_occupied`。现行顺序为分支在前、路径在后。
- 提示也是阻止执行的依据。[submit_blockers](domain/git_plan/submit.rs) 核对仓库修订后原序返回非空风险。预览无风险时才按当前事实重查占用，此处先查路径。只改提示顺序无需改提交复核。增删风险则要同时核对这两条路径。
- 删除分支和移除工作树的共同判定在 [git_plan.rs](domain/git_plan.rs)。授权、尝试登记、派发和回执留在 `submit_git`。核对调用次数看 [Core 门面用例](tests/git_facade.rs)。核对未知尝试时，[Run 替身](tests/git_fixture.rs) 同时记录传入的原 Run 标识和调用次数。

在仓库根目录使用已缓存锁定依赖的 Rust 工具链。第一条跑预览和门面，第二条跑整个材料域。

```sh
sh core/src/materials/run_tests.sh --lib preview_git
sh core/src/materials/run_tests.sh --lib materials::
```

## 按职责定位

[domain.rs](domain.rs) 保留门面构造、连接和通用校验。各动作在下表对应的模块直接实现。公开端口与返回类型由 [mod.rs](mod.rs) 从 [ports.rs](ports.rs) 和 [views.rs](views.rs) 导出。

| 要核对的行为 | 实现与边界 | 先跑的测试 |
| --- | --- | --- |
| 手选材料和不可变版本 | [登记](domain/register.rs) 在一个事务内核实来源、登记材料和请求。[版本](domain/versions.rs) 决定重复、冲突、缺口和历史版本能否前移指针。[浏览](domain/browse.rs) 只比较同一材料的已留存版本。 | [登记](tests/register.rs)、[版本](tests/versions.rs)、[浏览](tests/browse.rs) |
| 引用与撤回 | [选区](domain/selection.rs) 校验 UTF-16 端点和方向。[引用](domain/references.rs) 绑定版本，[来源](domain/source.rs) 处理撤回与清理，[披露](domain/disclose.rs) 单独核对交付许可。 | [引用](tests/references.rs)、[来源](tests/source.rs)、[披露](tests/disclose.rs) |
| 授权与重放 | [访问](domain/access.rs) 按具名目标授权。[请求](domain/requests.rs) 核对主体、账户、动作和冻结输入。[外读](domain/lookup.rs) 在权限和范围复核后才回放，认领在写事务内重读，标记已外调但无结果时返回 Unknown。 | [授权](tests/authorization.rs)、[归属](tests/ownership.rs)、[重放](tests/replay.rs) |
| 位置和读取 | [位置](domain/location.rs) 先拒绝越界候选，再核实主机返回的真实路径。位置、检出、事件与成功结果同事务提交。[读取](domain/read.rs) 另核对在途撤权和版本漂移。 | [位置](tests/location.rs)、[位置在途](tests/location_inflight.rs)、[读取在途](tests/read_inflight.rs) |
| 可选 Git | [只读快照](domain/git_read.rs) 不刷新仓库。[核实](domain/git_inspect.rs) 只在观察检出与核对原 Run 之间二选一。[观测](domain/git_observation.rs) 复核修订后与[检出事实](domain/checkout.rs) 同事务落库。 | [无 Git 与核对](tests/git_inspect.rs)、[在途](tests/git_inflight.rs)、[提交](tests/git_submit.rs) |

共用记录读取见 [catalog.rs](domain/catalog.rs)，事件封装见 [events.rs](domain/events.rs)，幂等建表见 [store.rs](store.rs)。事务与重开后的事实核对见 [持久化测试](tests/persistence.rs)。

## 入口与接线

- `init(db)`：在同一连接/接入事务内运行 `files_*` 前缀幂等 DDL，不开第二个数据库或连接。
  #74 已将表纳入 `core/migrations/004.sql`，保留幂等初始化入口。
- `MaterialsDomain::new(db)` / `with_actor(db, actor)`（缺省权限端口一律拒绝）与
  `with_access(db, actor, access)` 使用同一连接。提交 Git 时，尝试和请求在同一 `Immediate` 事务内登记，提交后才派发，结果另开事务写回。`AccessPort` 对每个动作按其合同权限
  （read/write/external_read/disclose/execute）先授权，返回 `accountId` 与修订；
  去重台账按全局 `requestId`/`request_key` + `actor` + `accountId` 隔离，跨主体
  同号一律 `conflict`，跨主体对象访问（来源/仓库/引用/位置/计划）拒绝且不泄露。
- `events(db)`：按 `seq` 读取最小事件信封（只含标识、修订、时刻，不含路径/原文/凭据）。
- 动作：`browse_materials`、`register_material`、`select_reference`、`remove_reference`、
  `preview_reference`、`revoke_source`、`inspect_location`、`read_material`、
  `disclose_reference`、`read_git`、`inspect_git`、`preview_git`、`submit_git`。
- 可信观测：`observe_source_state`（available/unavailable 经可信核实互转，撤回不可复活）、
  `observe_material_version`（Updated/Duplicate/Conflict/Historical/Resync）。

## 窄端口（可替换、测试零真实 IO）

- `AccessPort`：主体权限端口（#70/#74 接线），默认 `DenyAllAccess` 拒绝。`AccessRequest`
  带 actor、动作名、合同权限与对象标识；`Allowed` 判定返回 `accountId`/修订。
  所有者事实按创建主体写入来源/仓库，跨主体写、读、披露、执行与 Git 动作拒绝。
  所有动作（含读取存在性探测与 `request_key`/`requestId` 查重）都先授权再读对象/台账，
  无权时存在与不存在的对象返回同一 `Denied`（不泄露存在性）。
- `ScopeAccessPort`：每次外部文件/Git 读取前核对范围、actor、主机、选定根与目录，
  以及有效期与撤回。`DenyAllScope` 缺省拒绝。打开/绑定 Project 或选择工作位置
  绝不自动授予目录访问；位置绑定后仍须逐次核对。
- `SourceReadPort`：目录候选核实（`InspectRequest{actor,...}`）与按片段读取
  （`ReadRequest{actor,...}`）。
- `GitReadPort`：核对本地仓库、工作树、分支、提交与分路径差异；`GitObserveRequest`
  带 actor。Git 是可选能力，端口缺席或位置未绑定检出时返回 `Unsupported`，不伪造事实。
- `GitRunPort`：Git 派发（`submit(actor,...)`）与原尝试只读核对（`reconcile(actor,...)`）
  及批准核对（`authorize(actor,...)`，E 域 #70 实现）；`InspectGit` 带 `runId` 时只
  调用 `reconcile`。`authorize` 默认 `NeedsApproval`（零派发）。
- `DisclosePort`：披露许可（`authorize(DiscloseRequest{actor,...})`，默认拒绝）与
  交付（`deliver`，默认 authorize 拒绝时零交付）。
- `SelectionPort::resolve(actor, selectionId)`：手选快照登记处（04 域，#74 接线），
  只解析核心已接收的范围与快照，不接受界面自报路径或可信身份。
- `ProjectFactPort::check_source(actor, projectId, sourceId)`：项目与来源关联事实（#67 接线）。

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

1. 这三个方法要求调用方传入内部去重标识 `request_key`。**每次调用先复核当前主体
   权限、来源状态（撤回/不可核实）、范围、位置/引用修订与引用状态，再做台账查重**；
   撤权、失权、范围拒绝或引用移除后同键重放拒绝且不返回旧正文/位置/Git 路径。
   权限恢复后可回放既有本地结果（零外调），此行为显式记录于测试。
2. 通过全部本地核对、即将外调时在单一事务内向 `files_lookups` 登记
   `(request_key, actor, accountId, action, frozen请求参数指纹, external=1, sourceId)`；
   预检拒绝不写台账、外调为 0。`external=0` 且 `result IS NULL` 表示已登记未外调，
   重放可重新外调；`external=1` 且 `result IS NULL` 表示已外调未回写（崩溃/中断），
   按 `Unknown` 处理不自动重发，需新标识主动核对。
3. 同一标识同参（权限仍有效）重放直接返回已登记结果（`Ok` 或拒绝），零外调；
   同标识异参或跨主体返回 `conflict`。
4. 台账与事实同库持久化，重开同一 SQLite 文件后仍生效；不承诺跨进程并发。
5. `RevokeSource` 同时清除该来源全部 `files_lookups.result`（正文/位置/Git 路径，含
   历史空 `source_id` 行），记录清理条数与 `pending_cleanup`（SQLite 事务失败时整笔
   回滚，不产生部分写入）；`observe_source_state` 转 `unavailable` 也清空该来源台账结果；
   重开库后同键重放仍拒绝且不泄露。
6. 外调返回后写回台账前再次核对
   主体权限/账户、来源状态与范围；在途撤权/失权/账户切换/不可核实丢弃结果且不写回，
   避免复活已清台账；在途请求的结果保持 `result NULL`（`external=1` → 后续 `Unknown`）。

## 版本、选区与换版

- 材料版本不可变：同序号同内容为重复事实零副作用；同序号异内容隔离为 `conflict`
  不覆盖；下一序号前移当前版本指针并递增修订；迟到旧序号归原版登记、不前移指针；
  序号缺口 `Resync` 不应用。
- `Reference` 选区端点用 UTF-16 码元，校验不越界、不切开代理对、非空；`anchor > focus`
  时规范化为 `[end, start)` 并保留 `backward` 方向。二进制不接受文本偏移。
- 版本变化后旧引用保留原版本与原选区；预览/读取返回 `Stale`（`relocate=false`，
  无确认映射不把旧偏移套到新正文），不丢原草稿与原选区。
- `ReadMaterial` 在发起前与接收时都复核位置/引用修订、来源状态（revoked/unavailable）、
  版本、读权与主体账户；在途撤回/失权/账户切换/不可核实均丢弃内容且不写回台账，
  之后零读取、零披露。`InspectLocation`/`InspectGit` 在持久化位置/事件/台账前同样
  重新核对主体权限/账户、来源状态/修订、仓库活跃性与范围。
- `RevokeSource` 清除派生正文缓存与 F3 台账结果（含历史 `source_id=''` 空来源行），
  保留出处/事件/草稿；已交还及结果未知的披露无法收回，列在 `retained` 供人处理；
  清除失败/待处理列 `pending_cleanup`（当前 SQLite 原子事务失败即整笔回滚，成功路径为空）；
  撤回后重放不泄露旧内容。来源转 `unavailable` 时也清空该来源台账结果，入口/重放/
  在途 finish 一律拒绝且不返回旧正文/位置；恢复 `available` 后旧键按已外调未回写
  返回 `Unknown`（零外调），新键可重新核实。
- `SubmitGit` 同一计划或同一批准（含已派发/未知/未发已耗尝试）换新 requestId 一律
  `conflict`，跨主体拒绝；同 requestId 重放幂等，`Unknown` 只允许按原 Run 核对。
- `BrowseMaterials` 版本差异仅允许同来源且属于请求材料的版本；跨来源/错属拒绝。
- `InspectGit` 观察无变化时不递增仓库修订、不发 `GitObserved`，避免已冻结计划无谓失效；
  事件可选字段（`runId`/`worktreeId`）为空时省略而不是写 JSON null。

## #91 的提示顺序演练

对照 #74 合入版 `df0428b`。先补测试得到 `7e8cf4f`，生产逻辑未改。重构版为 `29e8f4e`。
两个版本共读 `contracts/src/api/files.rs` 43–48、101–107。下表列出提示演练所需片段，行号对应列中的本地提交。核对 #74 接线时另读 `core/src/compose/mod.rs` 1213–1244 和权限适配器，提示排序本身无需进入适配器。

| 任务 | 重构前 7e8cf4f | 重构后 29e8f4e |
| --- | --- | --- |
| 预览规则 | `domain.rs` 4807–4821 | `domain/git_plan/preview.rs` 68–78、182–192 |
| 提示顺序和零派发断言 | `tests.rs` 2578–2611 | `tests/git_preview.rs` 81–114 |
| 只读核对冻结风险的去向 | `domain.rs` 5241–5249 | `domain/git_plan/submit.rs` 280–288 |
| 演练实际改动 | `domain.rs` 4819、`tests.rs` 2592 | `domain/git_plan/preview.rs` 189、`tests/git_preview.rs` 95 |

复验时在隔离副本用同一组数据，分支 `design` 和路径 `dir-1` 都已占用。先将断言改为路径优先，运行预览测试，只有顺序断言失败。再把预览中的路径提示从追加改为插入首位，运行材料域测试。两版均通过 35 项，提交返回相同顺序的 `Blocked`，批准、派发和核对各 0 次。演练后恢复两行，交付仍为分支优先。

两次演练各改实现和测试一行，跨域修改为零。复核提交行为时，重构后需多打开一个文件。好处是可以按函数名直接找到提示规则，独立运行预览用例。无需改 `Core` 调用方、`lib.rs`、公共类型、表结构或其他域。没有计量模型用量。

## #91 的位置与版本差异演练

在 `55e6f7e` 上先补测试得到 `2952fb0`，原实现通过 37 项。下表列出两次变更所需的规则、调用位置、断言和实际编辑行。共同入口是 [files 契约](../../../contracts/src/api/files.rs) 84–87 的 InspectLocation 和 68–70 的 BrowseMaterials。行号按各列提交计算。

| 范围 | 拆分前 2952fb0 | 拆分后 1f8a19c |
| --- | --- | --- |
| 候选片段及外读前的拒绝点 | `domain.rs` 1182–1198、3222–3244、3304–3314 | [location.rs](domain/location.rs) 30–46、82–104、157–169 |
| 允许、拒绝、重放次数 | `tests.rs` 4839–4878 | [位置测试](tests/location.rs) 329–368 |
| 实际编辑 | `domain.rs` 1197、`tests.rs` 4850 | `domain/location.rs` 45、`tests/location.rs` 340 |
| 差异算法和结果映射 | `domain.rs` 1708–1741、1957–1981 | [browse.rs](domain/browse.rs) 10–43、215–239 |
| 阈值前、相等和超过 | `tests.rs` 4881–4924 | [浏览测试](tests/browse.rs) 109–152 |
| 实际编辑 | `domain.rs` 1714、`tests.rs` 4886 | `domain/browse.rs` 16、`tests/browse.rs` 114 |

两版分别用合成数据演练。每个场景先只改预期，单测失败，再改一行实现，单测通过，最后还原两行。

- 临时拒绝完整的 `.private` 路径片段，保留 `.private-copy`。同键查两次，拒绝时主机调用为零，允许时首次返回 Unknown，重放不再调用。无需改真实路径归属、主机端口、位置写入或 Git 逻辑。交付版允许这两个片段。
- 临时让字符数乘积等于 4,000,000 时提前切换到前后缀估算。首尾改变的两份 2,000 字正文，新增与删除各从 2 变为 2,000。1,999 和 2,001 字结果不变。无需改版本登记、选区、授权或持久化。交付版只在超过阈值时切换。
- 两项变更拆分前都触及同一对大文件，拆分后各改一对互不重叠的文件。每项仍修改两行。生产 Rust 合计从 5,953 行到 6,089 行，`domain.rs` 从 4,764 行到 105 行。建议后续优先拆分规则和测试能独立验证的职责，保留同一事务内必须一起核对的写入。没有计量 token。

独立复验可以在仓库根目录运行以下命令。

```sh
sh core/src/materials/run_tests.sh --lib candidate_segments_before_external_read
sh core/src/materials/run_tests.sh --lib browse_diff_budget_boundary
sh core/src/materials/run_tests.sh --lib preview_git_through_core
```

临时将传给 `reconcile` 的原 Run 标识换为 `wrong-run` 时，门面用例准确报告与 `run-u` 不符。演练已还原，原 Run 核对仍走只读端口。

脚本使用 #74 已注册的模块，不改共享源码。去掉过滤条件可跑整个 `records` 包。契约和主线回归另跑以下命令。

```sh
node contracts/api.generate.cjs --check
npm run test:contract
git work quality --app
```

## 尚存限制

- `InspectLocation`、`ReadMaterial`、`InspectGit` 仍使用内部 `request_key`，公共契约未增加 `requestId`。
- `PreviewGit` 的 `create` 对新分支尚无本地 `Branch` 行，`branchId` 暂存调用方
  新分支标识（已有分支存 Branch id）；`fetch/pull/push` 的 `remoteId` 无 remote
  事实表核对；`deleteBranch` 未使用 `targetId`；`remove` 风险聚合未覆盖全部
  README 风险（未合并/忽略文件/活动进程/依赖引用等）；`BrowseMaterials` 契约无
  观察时间分页字段。
- `pending_cleanup` 目前成功路径为空，失败整笔回滚。来源清理包含 `files_lookups.source_id=''` 历史行，其他历史派生表未核实。
- `observe_source_state` 与 `observe_material_version` 是可信观测入口，依赖状态与序号去重，没有 `requestId` 台账。跨进程并发未验证。

## #74 集成后状态（2026-12-25 补充）

- `files_*` 表现有 **17** 张（新增多来源关联表 `files_repository_sources(repo_id, source_id)`），全部并入 `core/migrations/004.sql`，模块已根注册。`ensure_repository` 在既有同主仓库上追加来源关联且保留主 `source_id`（首个来源）不变；跨主体共用仓库仍被 `require_repository_owner` 拒绝。
- 权限接线：`compose::MaterialsAccessAdapter` 实现 `AccessPort`（校验 `AccessRequest.actor == 会话 actor_id`、会话当前有效权限；细粒度 `dispatch_grant` 先按 `permission` 过滤，再按 `request.scope_id`（`s.id`/`s.route_ref`/`s.limits_ref`）与目标 `object_id`/`source_id`（`s.target_id`）匹配：有匹配行时 live→`Granted`、已撤→`Revoked` 绝不回退 coarse、其余→`Expired`，不跨 scope/target 互相遮蔽或全局污染；无匹配细粒度行时回退宿主会话 coarse 权限给 `Granted`，这是宿主会话信任边界），`MaterialsScopeAdapter` 实现 `ScopeAccessPort`（按宿主提供的已核实 `ScopeGrantFact` 核对 `scope/host/root/directory`）。默认 `MaterialsDomain::new`/`with_actor` 仍为 `DenyAllAccess`/`DenyAllScope` fail-closed。
- 非阻塞项：`observe_source_state` 同状态重复调用不推进修订、不发新 `SourceChanged` 事件；`observe_material_version` 同序号同内容返回 `Duplicate`（契约无 `requestId` 的限制仍以内部状态/序号幂等缓解）；来源转 `unavailable` 与 `RevokeSource` 都会同时清空该来源和 `source_id=''` 历史行的 `files_lookups` 缓存结果；新增 `events_authorized()` 先经 `AccessPort` 的 `read` 授权再读事件，`events()` 仅为受信内部缝供已鉴权核心管线使用。

- 外部 crate 门面与项目事实端口：`Core` 提供 13 个公开 `compose_materials_*` 门面（Browse/Register/SelectReference/RemoveReference/PreviewReference/RevokeSource/ReadGit/PreviewGit/SubmitGit/DiscloseReference/InspectLocation/ReadMaterial/InspectGit），外部 IO 端口按参数注入；`MaterialsAccessAdapter::for_core`、`MaterialsScopeAdapter::new` 与真实 `ProjectFactAdapter`（核对 `project_links` Source 关联与项目修订）均公开可构造，`InspectLocation` 默认装配 `ProjectFactAdapter`，未关联项目返回 `Range` 而非缺端口 `Unavailable`。
