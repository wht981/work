# P2-BF · 运行时离线接口样例 v1

[会话连续性八线](CONTINUITY-PLAN.md)接续本样例。W2–W4 组合复验只读与订阅，W5–W7 对照 T9 的竞争、换代及人工重试。W8 用独立测试复验，不改变既有执行权限或公共接口。

后续[普通对话七线](CONVERSATION-PLAN.md)复用本样例的授权和回执边界。#165 保留为基线，#214 负责单次出站，#217 负责失联核对，#218 独立复验组合。样例通过不代表这些功能已经交付。

[#165](https://github.com/wht981/work/issues/165) 属于 [#150](https://github.com/wht981/work/issues/150)。原分工基线为 `600d0daead676b0f400b67efc5abeeef046d233b`，本次同步主线 `b0647613861c3e993a22d74c9921477e21560320`。本版只在 `records` 的单元测试里注册 [runtime](../core/src/compose/runtime/mod.rs)。不对外导出类型，不装配真实驱动，不增加桌面命令、依赖、数据库或迁移。宿主只装配，身份来自受信会话。领域判断仍由核心原入口作出。

```sh
sh app/cargo.sh test --locked --offline -p records --lib compose::runtime::
```

在[命名用例](../core/src/compose/runtime/tests.rs)中，先看 `v1_manual_selection_and_unauthorized_dispatch_never_start_a_service`，再看 `wrong_origin_never_consumes_the_directed_reply`。前者检查四命令、启动和发送计数，后者用相同编号替换单个来源坐标。仅运行过滤测试时须核对执行数大于零。

## 兼容矩阵

| 调用方与契约 | 保留或增量 | 缺项、拒绝与副作用 |
| --- | --- | --- |
| 桌面 IPC v1 | 仍为 `read`、`select_report`、`save`、`finish`，旧保存请求可省略决定 | 手选、无许可时申请、启动、发送、外查各 0。相同探针明确模拟批准后重放，前三项各 1，外查 0。只解码退出参数，不操作窗口 |
| 公共 API v0.1 | 沿用 [handoff](../contracts/src/lib.rs) 及原协商，不给现有 trait 增加必实现方法 | 未知必需能力拒绝，可选项缺失降级。样例版本和能力名不写入正式目录 |
| IF-01 内部样例 | `negotiate(1, &["lookup.read"], &["stop.one"])` 仅匹配只读核对。每条路径单独创建 `ReadOnly`，默认关闭 | 版本不符或必需项含停止、发送等未知能力返回 `Unsupported`。无匹配只读能力时不绑定。缺少 `read` 或 `external_read` 同样拒绝 |
| IF-02 环境快照 | #154 按选择给出来源、账户引用、档案、环境修订和模型引用。本版只用合成来源 | 环境未知或过期不自动选择。读取旧记录不复用旧授权 |
| IF-03 物理通道 | 原 `Pool` 仍只交付 `Lease`。样例 `Channel` 独占内存读端，用合成值模拟池在每次读取时提供的活租约 | 旧代次或已释放拒绝且不取字节。短读、`WouldBlock`、非空缓冲区读到 EOF 分开处理。退出只认池的退出通知。无写端 |
| IF-04 定向回执 | 用冻结的 `ReconcileRequest`、带外 `Origin` 和已核实的原生对象及轮次绑定。接收模拟驱动归一后的 `ReceiptObservation` | 错归属为 `WrongOrigin`。错查询取不到也不消耗正确回执。有效回执只交付一次，缺证保持未知，不自动改派或重发。工具交还核对仍关闭 |
| IF-06 发送与核销 | `ChatHarnessPort` 在 Chat 事务内预留，`ChatExecutionPort` 提交，派发域经 `ExecutionPort` 外调。单次许可、Run、请求与 `compose_attempt_link` 在派发事务内登记 | 同键同参重放，异参冲突。换请求号复用已耗许可报 `authorization_spent`，不增加 Run。关联写入失败整笔回滚 |
| 存储与恢复 | 保持 [004](../core/migrations/004.sql) 和同一 SQLite 连接，沿用 [ADR 0010](decisions/0010-api-core-integration-v01.md) | 旧库升级失败回滚并保留恢复副本。拒绝未知高版本，不重建或自动降库。新增编号须另行评审 |

## 样例边界与接线顺序

1. 按 [ADR 0007](decisions/0007-backend-boundaries.md) 从受信宿主构造的 `SessionPrincipal` 取得来源、账户和档案，不从客户端反序列化身份。样例同时对照冻结请求和带外来源。读许可、有效期、撤回、主体权限、单次查询登记及最终回执裁决仍归 `execution_reconcile_run`。读端没有启动、核销、恢复、停止或派发方法。回执的业务状态由派发域判断。
2. #26 持有实例和租约，复用时同一协议所有者读。进程重启应丢弃所有旧句柄，不能从持久化数字恢复租约。实例代次、连接代次、冻结路由代次和逻辑写权分开。样例取实例 2、进程代次 4、租约 11、连接 9、路由代次 8、会话 s、数字请求 7。请求字符串 `"7"` 和仅会话级的更新都不能匹配。字节读取和事件核对分别验证，中间协议解析归适配器。
3. #16 还须核对原线程、轮次、条目和审批号。缺少可信原生轮次时不能以最近轮次补证。#151 按 [ADR 0011](decisions/0011-acp-boundary.md) 在 `mock-acp` 内独测，其他五包连测试依赖也不得引入它。ACP 的会话加载不能当作只读查询。未装配任何客户端方言。
4. 正式接线须先按范围获准，单独提交兼容 ADR、依赖守卫过渡及拒绝反例，进入主线后再注册。随后按路径替换只读替身，保留旧入口。失败时先停用对应消费者，后撤扩展，保留原尝试和历史。此版停用只需不注册测试模块，生产行为和库格式不受影响。

## 未开放路径的复验条件

下表记录尚未开放的接线条件，具体分工见 [阶段表](STAGES.md)。各线独立提交后再按实际候选复跑。

| 相关工单 | 装配时必须复核 | 失败时保留 |
| --- | --- | --- |
| #154、#155、#156 | 新动作须核对当前 Chat、选择、目录 ID、时效、来源、档案和模型。仅比较环境代次不足以拒绝 A 切 B 后的旧 A。历史入站按主体核对 `compose_attempt_link` 中的原 Chat 请求、派发请求与 Run，再核实 Session | 不按当前窗口或同号归属。旧授权不可沿用，历史保持冻结 |
| #156 | 按 `route_ref` 登记代次，逻辑线程标识须能区分来源。同主体同线程互斥。跨线程同类动作须区分原操作和目标，两者都独立时可并发 | 原操作或目标相同、旧范围缺失时不改派。代次过期或缺失时不核销、不申请租约 |
| #157 | 消息增量按 Chat 和消息定位，当前 `read_projection` 缺相同消息快照。待复验同一授权下先摄入再重建 | 缺快照不声明完整，撤权后外查 0 |
| #158、#161 | 模型归属不能证明该模型、范围和动作仍可用。提案还须核对角色、输入修订、目标和来源。现有 `verify_origin` 未核对 Bot | 不开放可选工具，不从提案取得执行权。普通对话独立 |
| #159、#160 | Git 创建前核对实时 HEAD 和目录边界。跨环境交接在预览和提交时复核材料版本、可读性和披露许可 | 缺受信快照保持只读。待 #160 源文件进入候选后才在 compose 注册 context 并复跑 `compose::context::`。独立验证见 #160 的 `5f00469` 中的 `context/check.sh` |
| #162、#163 | 图写入要求可信确认和范围，读就绪重查有效交付证据。父 Run 按来源、账户、档案唯一解析，另核 Chat、Session、原工具和版本 | `origin_run_id` 的无范围 `LIMIT 1` 无法排除同号。歧义时零关联、零交还。#163 的 `1ceaf3b` 已在 link.rs 私有挂载 `link::swarm`。进入候选后复核受信重导出，禁止并列注册第二份 swarm |
| #163、#164 | `delivery_version` 返回清单冻结版本。首次交还另查 `step_delivery` 的已核实交付和 `target_fact` 的当前目标版本 | 目标 C 变 D 后，旧清单 C 只读。缺当前证明时禁止交还和另起分析 |
| #164 | 按可信作者、独立复核者、目标、版本、标准和完整任务集合核实结论。组内缩小复验清单还须有同档案、全组的任务修订快照 | 未传任务修订时复验全组，部分修订待核。账户不能代签，建议不触发核销、交还或通知 |
| #166 | IF-16 由 D2 按实际基线、HEAD、候选、模式、用例、命令和计数独立复验。其 `d2-offline/1` 是证据格式 | 本文的模块测试不替代 T0–T10 组合、真实账户、独立审查或本人验收 |

## 跨账本写权复验

**历史反例。** 原基线 `600d0da` 和同步前的 #165 `757fc64` 上，Run 进入终态后仍有审批未决，派发域持有写权，共享查询却只匹配 `unknown` 和 `accepted`。失败重开时，旧入口的持有、Busy、发送为 `1/0/1`。Chat 按线程匹配时多写一次尝试和一次预留，按 `route_id` 别名匹配时还多发送一次。

**已验证的代码版本。** #165 同步提交 `b6fda8d84afa7e85501d83d91a1c043e2fcb6b2f` 包含 #156 `d3c6fb43b164bc87330df0249c5caa878036112b` 和 #167 `b0647613861c3e993a22d74c9921477e21560320`。[派发域](../core/src/dispatch/store/runs.rs) 在受理的 Run 进入终态且全部审批已解决时才释放写权。答复被拒或结果未知都不能当作已解决。[共享查询](../core/src/ledger.rs) 按来源、账户、档案和线程或路由别名核对 `writer_held`，不再额外过滤 Run 状态。装配层没有第二份写权表。

### 重放内存 SQL

在仓库根目录提取旧基线和当前提交的实际查询。三项依次为受理持有、失败持有、失败释放。旧版第二项漏判，当前版本应为 `1/1/0`。该探针只核对查询，完整事务和重开行为见[写权测试](../core/src/compose/tests/writer.rs)。

```sh
python3 -B - <<'PY'
import re, sqlite3, subprocess

def source(ref, path):
    return subprocess.check_output(["git", "show", f"{ref}:{path}"], text=True)

for ref, expected in [("600d0daead676b0f400b67efc5abeeef046d233b", [1, 0, 0]), ("HEAD", [1, 1, 0])]:
    db = sqlite3.connect(":memory:")
    db.executescript(source(ref, "core/migrations/004.sql"))
    query, = re.findall(r'"(SELECT 1 FROM dispatch_run WHERE writer_held=1[^"]+)"',
                        source(ref, "core/src/ledger.rs"))
    db.execute("""INSERT INTO dispatch_run(id,request_id,revision,state,actor_id,scope_id,grant_id,
        target_version,origin_id,source_id,account_id,profile_id,route_ref,generation,action,created_at,writer_held)
        VALUES ('u','r',1,'accepted','a','s','g','v','o','src','acct','p','route',1,'send','t',1)""")
    busy = []
    for state, held in [("accepted", 1), ("failed", 1), ("failed", 0)]:
        db.execute("UPDATE dispatch_run SET state=?, writer_held=?", (state, held))
        busy.append(int(db.execute(query, ("src", "acct", "p", "route")).fetchone() is not None))
    db.close()
    print(ref, busy)
    assert busy == expected
PY
sh app/cargo.sh test --locked --offline -p records --lib compose::tests::writer::
```

### 公开入口与原方复验

从 #165 实际提交导出独立副本，只从 #166 `04f2194bd8f943fec8e2de7bb9fe2970a9bf542c` 取 `core/tests/runtime_matrix.rs`、`core/tests/runtime_matrix/` 和 `tools/runtime-acceptance/evidence.py`。用 `sh app/cargo.sh test --locked --offline -p records --test runtime_matrix` 加单个测试名及 `-- --exact --nocapture`，每次只收一条 `D2` 观测。用 `versions(驱动 SHA, 候选 SHA)` 绑定版本，`record` 保留反例，`evaluate` 仅选 T0、T1、T9。两轮采集一致，三条均通过，整体为 `partial`。

| 路径与测试 | 观察值 |
| --- | --- |
| T0 `manual_reopen` | 手选启动和发送均 0，拒绝 2，重开保留决定 `defer` 和草稿 1，批准后发送 1 |
| T1 `message_replay` | 核销、Run、关联、发送、重开消息各 1，状态 `succeeded`，重放发送 0 |
| T9 `crash_recovery` | 5 个 Run，孤立核销、错回执改写、补发均 0。`before` 确认未发，重开为 `not_sent`。`registered`、`partial`、`eof`、`exit` 均为 `unknown`。按上述五个场景的顺序，原发送为 `0/0/1/1/1` |
| T9 `pending_writer_observation` | 失败重开后仍持有 1、Busy 1、发送 0。库测试另覆盖三种终态，解除前无申请和尝试，可靠解除后发送 1 |
| T9 `pending_chat_writer_observation` | `succeeded`、`failed`、`interrupted` 分别按线程和路由别名重开。六组均返回 `write_lock_held`，尝试、预留、Run、申请、启动、发送新增均为 0。每组解除后新请求和异账号对照分别只发 1 次 |

三条路径核对 27 项，另核对写权 3 + 54 项。逐项改值和缺项共 168 个反例均被拒绝。库测试另确认单独改变来源、账号、档案或换无关线程不误锁。

由 #155 对 `155-165-chat-held-alias` 复核注册前拒绝及两组正对照，由 #166 对 `166-165-t9-held-after-terminal` 复核旧入口、Chat 和恢复计数。两方须各自按最终完整 SHA 独立复验，签回前保留阻塞。其余八条路径、真实客户端与账号、掉电、桌面窗口、整单独立审查和本人验收不在本次验证内。

## 相邻回归

```sh
sh app/cargo.sh test --locked --offline -p handoff
sh app/cargo.sh test --locked --offline -p records --lib
git work backend
git work test
npm run lint
```

复核时查看 `chat_grant_single_spend_no_dangling_permit_and_tx_helper`、`n2_chat_link_trigger_failure_rolls_back_spend_run_and_link`、`migration_v3_to_v4_failure_rollback_backup_and_retry`。逆向依赖、越权启动、ACP 越界依赖分别由 [架构反例](../tools/git_guard/test_backend.py) 的 `test_cargo_production_edges`、`test_entry_points`、`test_acp_transition_is_an_exact_allowlist` 检查。这三组架构反例只检查合成清单和源码，不启动厂商客户端。
