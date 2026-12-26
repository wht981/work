# #101 协作规则变更复验

从仓库根目录运行。只看一次演练时，将最后的过滤词换成下文对应的测试名。用例都经过公开入口。执行请求和回执使用合成数据。

```sh
sh core/src/coordination/run_tests.sh --lib coordination::
sh core/src/coordination/run_core_bridge_check.sh
```

| 版本 | 核对点 |
| --- | --- |
| 主线 `0c60eb51e8a769b5481ed5a1ab46d211cd392ecd` | #71 经 #74 接入，原域测试 64 项通过。 |
| 对照 `64ba451c47704a60930fb8b05468d05aa26e4516` | 只追加测试和任务记录，68 项通过。新增三个入口用例在 [locality_tests.rs](locality_tests.rs)，另一个在 [core_bridge_tests.rs](core_bridge_tests.rs)。 |
| 重构 `2333ae9db97dcd85db1c7cb3ef0605e0ab315cd3` | 沿用对照的测试文件与数据，68 项通过。下文路径相对于本目录。 |

复验改错时用两个版本各自的临时副本。在仓库根目录运行 `git archive 64ba451 | tar -x -C "$copy"`，其中 `copy` 是本次用 `mktemp -d` 新建的目录。在副本根运行第一条命令，临时改一条规则、运行、撤回该改动、再运行。另取新目录对 `2333ae9` 重复。第二条桥接脚本依赖 Git 文件清单，在可信工作树运行。不要把故意改错的代码带回任务树。

## 一　停用后是否仍能登记和查看 Bot 成员

**保持的语义**　停用期间可以登记参与关系。用户仍需有写权限和管理资格，同号重放也先核权限。停用使 Director 角色快照失效，旧提议不能恢复执行。删除会解除参与关系，删除后不能重新加入。项目投影读已保存的有效关系，仍要检查项目读权。

| | 必读片段 | 演练实际修改 |
| --- | --- | --- |
| 对照 | `domain.rs` 的 `set_participation` 和 `check_participation_access`（1055–1204），`read_coordination` 的 participants 分支（2709–2830）。视图在筛选候选和补齐 Bot 两处各自解释状态。 | 仅 `domain.rs`，1173、2772、2824 三处把 `!= BOT_DELETED` 换成 `== BOT_ENABLED`。 |
| 重构 | [participation.rs](domain/participation.rs) 的 `participating_bot` 和 `eligible_subject`。从写入口经 `check_participation_access` 到这里。读入口的[参与者视图](domain/views/participants.rs)第 74、117 行复用同一判断。 | 仅 `domain/participation.rs` 第 22 行，把 `!= BOT_DELETED` 换成 `== crate::coordination::BOT_ENABLED`。 |

两版改错各 **67 过、1 失败**。`disabled_bot_remains_eligible_for_membership_only` 第 34 行期望登记成功，实得 `not_permitted`。各自撤回后 **68 过**。同一测试还核对重放、页面中参与边与停用状态、项目投影和撤回管理权后的拒绝。

判断资格不必再理解分页水位、候选排序和第二次读取 Bot 的实现。视图不再导入 Bot 表访问和删除常量。改关系的修订规则另看 `write_member` 和 `remove_member`。普通登记、[容器清理](domain/cleanup.rs)和 [Bot 删除](domain/bot_state.rs)现在共用一次序号分配、关系写入和事件写入。事务由各动作持有。投影仍按 present 读取，不引入新过滤。

## 二　工具结果交回原会话时是否核对版本

**保持的语义**　先验主体、步骤、提议所有者与可读范围，再判重放。新交还须有 tool 或 director 来源、可信原 Run、已绑定该步骤的复核 Run、允许的交还范围和当前交付版本。步骤或原 Run 与调用的组合已占用时拒绝换号再发。派发端独占披露、路由、环境、等待通道和实际发送。协作端验证返回结果与冻结请求的原 Run、调用、复核 Run、交付、版本一致。

| | 必读片段 | 演练实际修改 |
| --- | --- | --- |
| 对照 | `domain.rs` 的 `tool_return_matches_req`（3187–3193）、`run_bridge`（3223–3239）、提交守卫（3591–3608）及两条重放合并（3260–3286）。重放另写了一遍五个字段，还要用虚构的空步骤包装核对结果。 | 仅 `domain.rs`，同时去掉 3192 的 `&& tr.version == req.version` 和 3267 的 `&& mirror.version == view.tool_return.version`。 |
| 重构 | [target.rs](domain/returns/target.rs) 的两种输入和 `Target::matches`。从[交还入口](domain/returns.rs)第 61、180、19 行可核对桥接、提交和重放三个使用点。 | 仅 `domain/returns/target.rs` 第 44 行，去掉 `&& self.version == result.version`。 |

两版改错各 **67 过、1 失败**。`version_alone_invalidates_bridge_and_commit` 第 93 行期望拒绝，实际收到 `Ok`，其中只有版本从 C 变成了 B。各自撤回后 **68 过**。恢复版同时验证直接提交错版被拒，未占用去重位，正确版本可提交并重放。这个反例先在桥接处失败，不能单凭它断言重放也走到了错版分支。

改匹配条件无需同时维护请求和 SQLite 镜像两套比较，也无需了解查询视图包装。`refresh_result` 只在目标相同且镜像修订不旧时刷新状态和修订。在 #101 版本，[只读核对](domain/reconcile.rs)仍以 returnId、runId、callId 识别查询目标，桥接和提交共用 `matches`，重放标记 queried=false。它和首次交还共用 `advance_mirror`。各动作自行核对授权，公共 `decode_replay` 在反序列化前核对动作、主体和参数。

## 相邻规则与中断恢复

| 变化 | 决策与写入位置 | 保持不变的邻居和回归 |
| --- | --- | --- |
| Bot 启停时旧席位失效 | `bot_state.rs` 调 `director::invalidate_seats` 和 `selection.rs` 的 `stale_bot_proposals`，与 Bot 修订、事件和请求同事务。 | 不改参与资格或在途 Run。t09、t13、t37、t43 验证角色过期、重启用、在途拒删。 |
| 清理已删容器 | `cleanup.rs` 核预览指纹和逐条管理权，借用原事务解除关系。 | 不写 TaskLink。t03–t05、t34、t50 验旧修订、删除和读权。 |
| 提议取代与委派 | `proposal.rs` 验依赖图并在同一事务写旧提议失效、新提议和步骤。`link.rs` 只关联已选步骤，`followup.rs` 对未知结果禁止接管。 | `unauthorized_delegation_creates_no_link_or_event` 验只读主体不能提议或预检关联，端口进入、发送皆 0。t17、t20、t26、t28、t41 验选择不派发、取代、回滚与失联。 |
| 交还结果未知 | `returns.rs` 先预检，在本地事务外调用 #70，提交时再核主体、目标和占位。 | t29–t32、t42、t45–t46、t55–t56 验拒绝、去重、核对和换主体。真实 Core 的 F4 从 unknown 核对到 received，重放后仍只发送 1 次、查询 1 次。 |

新增 `real_core_safe_bridge_expiry_wrong_profile_and_late_rollback` 使用内存 Core 和模拟执行端口。披露许可到期时发送 0 次。有效时间对照只换回执档案，发送 1 次，结果保持 unknown。临时触发器在已写 `coordination_return`、即将插入 `coordination_request` 时中止。返回 `temporarily_unavailable`，本地两条记录皆不存在。撤下触发器后用已得结果仅重试本地提交，重放仍为 unknown，累计发送 1 次、查询 0 次。原桥接中断用例另验从预检重走时 #70 去重。这里的回滚限于协作本地写入，派发已登记的事实保留。

## 范围和回退

- `git diff --stat 64ba451 2333ae9 -- core/src/coordination` 列出全部实现改动。根 `mod.rs` 保留公开类型、私有计划字段和构造入口，`domain.rs` 保留公共守卫与事件，`domain/` 分离上述动作和视图。`store.rs` 保留建表与序号，`store/` 按成员、Bot、记忆、席位与邀请、提议、预览、请求与事件、关联、交还分组。对照建表文本逐字相同，75 个存储函数去除空白后相同，49 个公开函数签名一致。无新增依赖、契约、表或共享接线改动。
- 实现最大 489 行，最长新增实现 425 行。超过 100 行的动作仍需复核，尤其草稿验证、记忆修订和状态变更。保留同事务执行顺序。Clippy 的多参数、条件简化和原 t31 复杂度提示保留。原测试主体未删改。
- 同树过滤回归通过，coordination 68、dispatch 31、compose 28、project 40、chat 39。桥接脚本隔离副本中 7 项真实 Core 桥接和外部签名正例通过，私有字段构造按预期报 3 个 E0451，换请求报 2 个 E0061。脚本退出清理副本。完整检查见 [任务记录](../../../engineering/tasks/refactor/101-coordination-locality.json)。
- 单写模拟未覆盖真实账户、模型、原生通道、多写者竞争、断电及可见桌面。保留 #71 的重放边界，同号本地命中仍复核主体和读权，不再走派发披露审批。独立审查与本人验收待办。
- 如获回退授权，可反向提交 `2333ae9` 保留行为测试，恢复文档对照说明。无需迁移或清空账本，保留原请求号、交还状态与核对记录，未知不重发。

## 同步主线后的边界复核

`805866a09d2458043a10e562e8a012e0f85097d3` 将 `origin/main` 的 `9b99ac820e1631bc08d54ee9e9b5fd37e96cc256` 合入原交付 `7d93268227cfd072c31f398af78c37ff6bd4685a`。本轮只补导航和证据。上面两次演练的 Rust 片段仍可按原行号复核。

从根目录运行 `git work backend evolution`。相对新主线，协作域的 31 个实现文件合计净增 384 行。按物理行比较，导入及模块声明首行多 150 行，空行多 45 行，行注释多 8 行，其余多 181 行，包含多行导入的续行、共享判断与独立视图入口。没有新增域间依赖或公开契约。子目录的 387 行视图来自原 `read_coordination` 的分支拆分，已计入域总量。视图只负责筛选和补齐页面，不负责登记参与。交还目标只核对身份，事务和重试仍归原入口。

| 从仓库根传给 `git work backend context` 的路径 | 决策和相邻复验 |
| --- | --- |
| `core/src/coordination/domain/participation.rs` | [参与资格](README.md)由登记和读取共用。t09 另验停用后旧角色快照和提议不能恢复执行。 |
| `core/src/coordination/domain/views/participants.rs` | [视图](domain/views/README.md)隐藏已删除容器并报告缺口。t05 验证读取不会提前清理关系，旧预览被拒。 |
| `core/src/coordination/domain/returns/target.rs` | [首次交还](domain/returns/README.md)拒绝只差版本的结果。核对镜像的存量反例单独保留如下。 |

## 存量反例

`100-101-return-version` 在 `64ba451` 和 `7d93268` 的临时副本均复现。仅用模拟核对端口。保持 returnId、runId、callId 不变，端口把版本 D 的 received 返回给版本 C 的请求。[核对计划](domain/reconcile.rs)只验三键，[镜像更新](domain/returns.rs)只推进状态与修订。镜像里保留的是版本 C，因此重放时即使比较五个字段也无法识别状态来自 D。

在临时副本的 `tests.rs` 内复制 t56 为 `t56_version_probe`，保留原错 ID 的拒绝断言，单独将副本中从「正常路径」注释到函数结束前的部分换成下列代码。原 t56 保持不变。

```rust
assert_eq!((tr.version.as_str(), tr.state.as_str(), tr.revision), ("C", "unknown", 1));
wrong_bridge.forged = ToolReturn {
    version: "D".into(),
    state: "received".into(),
    revision: tr.revision + 1,
    ..tr.clone()
};
let out = qplan.run_bridge(&a, NOW, &mut wrong_bridge).unwrap();
dom.reconcile_tool_return_commit(&env.db, &a, NOW, &qplan, &out).unwrap();
let replay = d.return_to_origin(&a, NOW, &p.steps[0].id, &return_req("f8c-ret"), &mut exec).unwrap();
assert!(replay.replayed);
assert_eq!(exec.external_sends.get(), 1);
let got = replay.tool_return;
assert_eq!((got.version.as_str(), got.state.as_str(), got.revision), ("C", "unknown", 1));
```

在副本根运行 `sh app/cargo.sh test --locked --offline -p records --lib coordination::tests::t56_`。原测试通过，探针末行实际为 `("C", "received", 2)`，累计发送一次。该失败独立于上面的 68 项常规回归。上述步骤仅用于 #101 的旧版对照。

## #108 工具交还核对

在 `47bc003` 的协作域上只加入[回归测试](tests/return_history.rs)，错版桥接与直接提交可使 SQLite 多出两次变更。预检后目标变化和重开旧库时错版成功证据都能误通过。复跑当前版本无需改测试。

```sh
sh core/src/coordination/run_tests.sh --lib return_history::
sh core/src/coordination/run_tests.sh --lib coordination::
```

- 核对响应须匹配交还标识与 [Target](domain/returns/target.rs) 的五个字段。版本 C 收到 D 的成功回执时，本地仍为 C、unknown、修订 1。桥接和直接提交都拒绝，不写台账。正确版本可继续按原号核对，进入 received 修订 2，重放零新外调。
- 旧库同时保留原交还和核对记录。重开后分别验证未知、已收到、错版和缺证。只在证据一致时采用成功状态，矛盾时连新核对也不访问端口。
- 大表用例放入 8,192 条无关的原交还和核对记录。无关结果不可解码仍能复用正确记录，追加相同交还的错版证明后拒绝采用。两次读取均零改写。此例验证筛选范围，未给出性能指标。
