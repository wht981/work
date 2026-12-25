# 交付模块变更演练 · #102

在仓库根运行 `sh core/src/delivery/run_tests.sh --lib delivery::`。应有 45 项通过。
另有一项**未通过**的同目标跨任务隔离探针，见文末。请先单独判断这项存量行为，不能据绿色套件认定已隔离。

| 对照点 | 提交 | 范围 |
| --- | --- | --- |
| 实际主线 | `0c60eb51e8a769b5481ed5a1ab46d211cd392ecd` | #72 的 e36b239 已含 #74 的 df0428b 接线，原 40 项通过 |
| 行为对照 | `3af387503fd7a144fa2b935796956c533e7dd61a` | 实现未动。tests.rs 显式导入并允许测试传入文件连接，原 40 个测试体逐字保留。tests/locality.rs 加 5 项，另存探针和任务记录 |
| 重构 | `c4f706215c501f51db4f6bf42b68a1524cab28a3` | 同一份测试和合成数据。14 个实现文件实改，见下表。公开入口、注册、SQLite 格式和契约不变 |

## 演练一 · 调整关联所用版本

需求是假设要改变 LinkEvidence 匹配的版本范围。正常规则以**本交付的冻结判断点版本**为准。
交付清单、产物当前版本、判断点版本可能不同。现版变成 C 后，未被替代的 B 仍可接收 B 的迟到依据。
关联和纠正先核实交付修订、替代关系、来源和点，再核对纠正链、外读权和内容重复。错版应在调用外部端口前返回 revision_mismatch。

| 对照 | 从公开入口必须理解的片段 | 故意改错实际编辑 |
| --- | --- | --- |
| 前 | mod.rs 1954–2018 的请求重放、报告与四项 SQL 校验，还须找到 2087–2166 的写入，其中 2113–2133 独立拼了一次相同谓词和参数。改版本时必须同步两份并保持事件对应实际增修订的点 | 只改 mod.rs 第 2003 行的准入 SQL，保留第二处作对照 |
| 后 | mod.rs 312–342 给出授权、去重与外查顺序。binding.rs 17–26 的 POINT 和 point_key 同时供 Binding::check 与更新使用，引用在 59、156 行。版本列与参数只解释一次 | 只改 binding.rs 第 17 行的 POINT |

两版都将 `version=?3` 临时改为 `?3 IS NOT NULL`。前后均 43 过、2 败。
`evidence_binds_target_version_criterion_and_never_carries_delivery_id` 与
`frozen_version_rejects_old_link_before_source_and_old_basis_at_acceptance` 的 unwrap_err 都收到了错误的成功结果。
后者在旧实现得到 B 依据 ev-11 和空 affected_points，在新实现得到同一错误依据并推进 point-8。
差异来自两处匹配已共用一个条件，故意放宽时一起放宽。撤回后各 45 过，错版零外查、零修订，正确 B 仅推进 B，B 依据不能验收 C。
修改匹配时无需再逐项复核事件构造、去重存储和第二份 SQL 参数。纠正、同内容重传、同号异参、过期外读和方法限制保留独立回归。

## 演练二 · 调整报告不可用时的决定条件

一份交付的自有报告缺失或撤回时，即使恢复暂缓不附额外依据，也要拒绝新请求。原成功请求同号同内容仍可核对。
这条规则和引用的额外依据各自的来源检查分开。快照 missing 标记、allowed 的状态机候选和实际写入拒绝各沿用原语义。报告失效不会抹掉历史决定。

| 对照 | 从公开入口必须理解的片段 | 故意改错实际编辑 |
| --- | --- | --- |
| 前 | mod.rs 2514–2655 在一段批处理内混合本人权限、数组、重放、行身份、替代、报告、现版与状态。还要区分 2694–2721 的证据来源检查和 2787–2815 的相反证据查询，避免改错对象 | 只改 mod.rs 第 2615 行的自有报告条件 |
| 后 | decision.rs 67–93、135–146 给出本人权限、重放后逐行校验及批次顺序。eligibility.rs 的 current_point 在核实行身份后调用 require_delivery（64–90），替代先于报告，报告先于现版 | 只改 eligibility.rs 第 79 行 |

两版都将该处 `report.state == "available"` 临时改成 `report.state != "withdrawn"`。
各 44 过、1 败。`unavailable_delivery_report_blocks_resume_without_extra_evidence` 在 missing 分支意外写入 resume 决定 dec-14，预期 temporarily_unavailable。撤回后各 45 过，missing 和 withdrawn 都拒绝，先前暂缓仍可重放，邻居可独立暂缓。
资格校验不再依赖状态迁移表、采纳所需方法、依据池、历史纠正或事件写法。support.rs 只处理请求携带的依据和分歧。reports.rs 只负责失效传播。

### 本人任选一次复跑

在本分支的仓库根用下列脚本。首行可选 `version` 或 `report`。每个提交使用独立临时副本，按基准、改错、恢复各执行整组测试。结束后清理副本。需已有离线 Rust 依赖。

```sh
case_name=version
python3 - "$case_name" <<'PYTHON'
import pathlib, subprocess, sys, tempfile

version = sys.argv[1] == "version"
for rev in ("3af3875", "c4f7062"):
    with tempfile.TemporaryDirectory() as temp:
        data = subprocess.check_output(["git", "archive", rev])
        subprocess.run(["tar", "-xf", "-", "-C", temp], input=data, check=True)
        root = pathlib.Path(temp)
        domain = root / "core/src/delivery"
        name = "binding.rs" if version else "eligibility.rs"
        path = domain / ("mod.rs" if rev == "3af3875" else name)
        old, new = (("version=?3 AND criterion=?4", "?3 IS NOT NULL AND criterion=?4")
                    if version else ('report.state == "available")', 'report.state != "withdrawn")'))
        text = path.read_text()
        assert old in text
        for change in (False, True, False):
            path.write_text(text.replace(old, new, 1) if change else text)
            result = subprocess.run(["sh", "core/src/delivery/run_tests.sh", "--lib", "delivery::"],
                                    cwd=root, text=True, stdout=subprocess.PIPE)
            print(rev, change, result.stdout.split("test result:")[-1].strip())
            if change:
                test = "frozen_version_rejects_old_link" if version else "unavailable_delivery_report_blocks"
                assert result.returncode == 101 and test in result.stdout.split("failures:")[-1]
            else:
                assert result.returncode == 0 and "45 passed" in result.stdout
PYTHON
```

## 哪些职责一起变化

路径均相对 core/src/delivery/。对照版这些职责全部在 mod.rs。合成场景只假设共享库有一个可信写入者。
五个写动作先核对本地权限并冻结请求，输入合法后才开 Immediate 事务。重放命中不再执行业务闭包。
新请求按原顺序写事实、修订和事件，最后写请求结果并提交。任一失败回滚。受信目录和只读快照各自保留原事务。

| 变化与实改文件 | 负责的事实、依赖及不变邻居 |
| --- | --- |
| mod.rs、binding.rs | 根保留类型、端口、LinkEvidence 授权及调用顺序。Binding 独占匹配、纠正、来源核实、依据插入和匹配点修订。先发 EvidenceChanged，后发点事件。无需项目或派发存储 |
| decision.rs、eligibility.rs、support.rs | 唯一决定写入者为 decision::apply，逐行追加决定、更新状态与修订、发 DecisionRecorded。写前先校验所有行，再校验状态迁移或纠正前件，分配依据并检查纠正变化。依据池在同一事务读一次，保持输入次序及重复项，先拒绝不可用或已取代来源，再拒绝孤立依据，最后逐点校验方法、正向和分歧。决定不增交付修订 |
| catalog.rs、registration.rs | 受信目录、现版确认、幂等 DDL 与登记分开。Manifest 解析报告、产物与替代修订，登记冻结版本、方法、组和点。清单摘要算法原样保留 |
| reports.rs、grouping.rs | 报告失效按直接引用或关联证据找到交付，按关联点或当前决定依据找受影响点，排序发点事件再发依据变化。分组只更新开放点及相关交付修订，沿用状态机的开放集合 |
| read.rs、project_evidence.rs | 快照筛选、历史和 dc1 游标独立于项目所用三项只读查询。后者沿用调用方连接，项目写事务内不嵌套开事务。未改 compose、project、events 或根接线 |
| journal.rs、rows.rs、errors.rs | Request::run 独占五处原先重复的请求去重与提交。序号和事件统一入账，三处交付修订共用 advance_delivery，四种点变化共用 point_changed。点的初始化、关联、失效、分组、决定仍由相应动作按各自次序写同一张表。行解码、取代查询和错误映射不持有提交权 |

### 故障和相邻回归

- 关联在证据、交付和点修订以及 EvidenceChanged 已写入后，用 SQLite 临时触发器中止点事件。立即及重开比较公开快照、请求数、事件数和序号，依据行数仍为 0。失败时已发生的一次模拟读取不能回滚，重试再核实一次，再次重开后同号重放外查为 0。
- 两点暂缓在两条决定、两个点和首条事件已写入后中止第二条事件。立即及重开检查同样的数据，决定数仍为 0。原号重试一次成功，两条决定、两条事件。再次重开重放无新增，恢复一个点后另一个仍暂缓。另验旧修订、新号重复终态、不同任务且不同目标同版号拒绝。
- `sh core/src/delivery/run_tests.sh --lib -- delivery:: compose:: project:: events::` 实测 171/171，依次为 45、28、40、58。包含替代交付写拒绝、报告失效、材料换版、交付验收端口、撤权及事件回归。
- 另在两份 git archive 临时副本做双向重开。两版分别用相同 Tick 和模拟来源登记 input 的 B、C，均关联 trial/pass，验收 B、暂缓 C，最后标 B 报告 missing。双方交换数据库，用原请求号和原入参重放登记、关联、决定、失效共 7 次。初次各外查 2 次，互开各 0 次，B 历史验收与缺失标记并存，C 仍暂缓。逐表按 rowid 排序对比四份结果，11 张 dapi 表内容相同，含 7 个请求、2 个决定、12 条事件。临时探针只在副本中使用。
- 统一检查通过 `git work backend`、`npm run lint`、`git work test`（94 项和 2 项静默运行测试）、`git work quality`、离线 `git work quality --app`（含契约、类型、工作区测试、无头 Web 和构建）。另跑 `sh app/cargo.sh test --locked --offline --workspace`，515 项通过。`npm run lint:rust -- --report` 在本域只报告 read.rs 的既有嵌套和取余写法，保留原筛选和游标行为。
- 对照两版公开及 crate 可见函数签名、建表文本和中文错误字串无变化。原 mod.rs 2927 行，现最长实现 read.rs 376 行，域内无超过 500 或 800 行实现。read_snapshot_hash 超过 100 行，保留连续的有序快照计算以免游标漂移。原测试文件仍超过 500 行，新增五项独立放 tests/locality.rs。
- 只测本地合成数据、文件 SQLite 关闭重开与模拟来源。未测掉电、多进程争写、真实来源或模型、原生桌面交互。未变更迁移。获准后可单独反向提交 c4f7062 回到行为对照版。

## 未通过的跨任务隔离探针

在独立副本把以下测试追加到 `core/src/delivery/tests.rs`，运行
`sh core/src/delivery/run_tests.sh --lib cross_task_same_target_probe`。
这是独立的缺陷复现，未纳入绿色用例数。保留期望断言。

```rust
#[test]
fn cross_task_same_target_probe() {
    let mut f = fx();
    let a = seed_delivery(&mut f, "a", "input", "C", "a");
    let ev = link(&mut f, "link", &a.delivery, "input", "C", "trial", "pass").unwrap();
    f.api.ingest_report(&mut f.db, &report("rb", "b")).unwrap();
    let b = f.api.register_delivery(&mut f.db, &access(), &f.clock, &RegisterDelivery {
        request_id: "b".into(), report_ids: vec!["rb".into()],
        artifact_version_ids: vec!["av-input-C".into()],
        recipient_id: "me".into(), criteria: "enter".into(),
        task_ids: vec!["task-2".into()], supersedes_id: None, expected_revision: None,
    }).unwrap();
    assert_eq!(a.delivery.task_ids, ["task-1"]);
    assert_eq!(b.delivery.task_ids, ["task-2"]);
    let result = decide(&mut f, "accept-b", &b.points[0], "accept", vec![ev.evidence.id], "");
    let view = &read_all(&mut f).deliveries[0];
    assert_eq!(view.delivery.id, b.delivery.id);
    assert!(view.evidence.is_empty());
    assert_eq!(view.points[0].point.state, "pending", "{result:?}");
    assert!(result.is_err());
}
```

主线 0c60eb5 与重构 c4f7062 均实测任务 2 的证据列表为空，决定 dec-14 却引用任务 1 的 ev-6，状态为 accepted，期望 pending。
#47 允许同目标同版同标准的多次判断引用同一依据。#72 的依据池按这三项匹配，不比较关联交付或任务集合。
#102 要求保持产品行为，不在重构中决定多任务、无任务和部分重叠任务的复用范围。
已尝试向 #72、#74、0 提交 relay，均返回“找不到目标任务”。待主规划指定归属，跨任务隔离未通过。
