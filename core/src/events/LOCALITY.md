# Events 规则定位与复验 · #98

从 [mod.rs](mod.rs) 的 `EventsDomain` 进入。原产品版本为 `5f1db5ce6f592893fe123ab5365fbcaa49618b23`。
`896f3a7d3ac12c6e6bb2ca01f3cb0db886166b90` 只增加测试与领取记录，可用作同输入的改前版本。
改后代码为 `24d11744295f04c49a9cba1d28dde1360e845900`。下文行号以这两个可运行版本为准，路径相对本目录。

## 决策归属

| 场景 | 先读的入口与决定 | 应保持不变的邻居和反例 |
| --- | --- | --- |
| 重放或冲突 | [ingest_events](domain.rs) 先归一化整批。[Batch::stage](domain/ingest.rs) 拒旧代，再获准重读。[Ledger::check](domain/ingest/ledger.rs) 独占身份与指纹判断 | 不把最新快照混入指纹。即使重复也不省略快照校验。同号异载荷隔离，重放不清理链接 |
| 迟到、私有更新或链接变更 | [snapshot::read](domain/ingest/snapshot.rs) 区分确认解绑和缺端。[Projection::apply](domain/ingest/projection.rs) 按行处理修订、锚点收缩、可见变化和日志顺序 | 旧修订不覆盖新行。私有更新不移动公开行。关联冲突不提交另一端 |
| 分页、检索、隐藏行 | [query_view](domain/query.rs) 冻结条件与位置。[visibility](domain/visibility.rs) 先判范围和当前行权限，再匹配模式 | 续页与 [缓存重放](domain/subscription/changes.rs) 重新核权。旧摘要不能复现，删除通知沿用旧行专用检查 |
| 订阅、取消和断线 | [subscription](domain/subscription.rs) 处理请求幂等和归属。读、暂停、恢复共用 checked_subscription。[access](domain/access.rs) 统一读者和查询授权 | 身份不可验证零副作用，查询拒绝先于状态判断。取消只清本人句柄。暂停不丢已交付进度 |
| 游标过期或串用 | [cursor](domain/cursor.rs) 由 Target 决定签发内容，按 Usage 核实用途、绑定、代次、窗口、到期与进度 | 页游标不可订阅。两个订阅可从同一初始游标开始，不能交换进度游标。订阅到期与游标到期分别处理 |
| 重建或裁剪 | [rebuild_view](domain/query/rebuild.rs) 鉴权后完整校验影子快照，再替换本查询快照、换代、关旧流并签发首屏。[maintenance](domain/maintenance.rs) 管档案换代和保留下界 | 失败保旧句柄，重建不清空共享投影，不降低当前事实修订，裁剪后新查询仍能补读 |

同一档案由核心串行写入。摄入与补读沿用两个公开动作各自的提交点。
`Batch::commit` 在同一笔事务写日志、档案投影、重建快照、当前事实、去重与隔离记录。
关联批次冲突只保存隔离证据，返回 Conflict。摄入不会代读者推进游标。
`read_view_changes` 在同一笔事务签发下一游标、写批次缓存和持久进度。空批保持位置。
授权失败所需的关流在动作前置检查中完成，不能因后续返回 Denied 被回滚。

## 两项对照

两轮都用同一合成输入，各次只替换一项返回值，运行整个事件测试后立即撤回。
两个测试文件在前后版本完全相同。旧版 58 个测试函数体逐一比对无差异。

### A · 同批第二份相同通知改报 Unchanged，已落库重放仍报 Replayed

- [tests/replay.rs](tests/replay.rs) 将同一通知放入批次两次，来源前进后整批再送。四次重读、一个指纹、一笔日志、原行仍为 A。
- 改前必读 `domain.rs` 的 1845–1875、1970–2012、2175–2195 与 2343–2354。要区分 seen_cache 的未命中和 seen_plan 的暂存，确认跳过分支早于锚点清理，确认哪些结果会占用事件号。实改该文件 1991 行，命中 seen_plan 时试返 Unchanged。
- 改后从 `domain.rs` 109–130 进入，只需核对 `domain/ingest.rs` 24–53 的 Skip/Project 分支和 `domain/ingest/ledger.rs` 27–73 的 persisted/pending 判定。实改后者的相等分支，判断 `self.pending.contains_key(&candidate.key)`。调用方只消费 Skip 或不透明的 Candidate，无需取得两个映射、拼键、持有指纹或组织隔离去重。投影模块无法读取 Ledger 的字段。
- 前后均只有第 17 行断言失败，实际 Unchanged，预期 Replayed。异载荷隔离、低修订、私有更新及链接双端仍通过。

### B · 过期的订阅进度游标改报 Closed，初始游标仍报 Reset

- [tests/expiry.rs](tests/expiry.rs) 先签发有效期 60 秒的起点，再签发 5 秒的进度。第 4 秒可重放，第 5 秒分别用旧起点命中缓存和用进度直接读取。订阅保持 live，授权撤回后优先 Denied。
- 改前必读 `domain.rs` 的 1547–1675、2620–2633、2822–2882 和 3044–3058。需要跟踪 create_cursor 的可选 owner、change 字符串、开订阅时的单独拒绝和补读中两处解析。实改 1672 行，在 change 且 owner_subscription 有值时试返 Closed。
- 改后必读 `domain/cursor.rs` 的 Target/Usage、issue 的用途映射与 resolve → check_lifetime，调用点为 `domain/subscription/changes.rs` 235–253、277–283。实改仅 check_lifetime 过期分支，条件为 `self.kind == "change" && self.owner_subscription.is_some()`。调用方选用 Open、Read 或 CachedNext，不再自行验证 owner 或查进度表，也无需构造分页偏移和空快照参数。批次缓存格式和日志解码不参与到期判断。
- 前后均只有第 22 行断言失败，实际 Closed，预期 Reset("游标已过期")。初始游标、订阅本身到期、暂停和权限拒绝用例仍通过。

两轮各次均为 60 通过、1 失败，撤回后 61 通过。随后加入真实关库重开用例，重构提交共 62 项。
原先两处返回值同在 domain.rs 的不同片段，无直接重叠行。现在两处实改文件无交集，不需改入口、契约、SQL 或对方测试。涉及原子性仍须复核对应提交点。
按 Rust 物理行分别统计，含 mod.rs 和 store.rs 的实现从 3632 行变为 3609 行，测试从原始 3507 行变为重构提交的 3800 行。
最长实现 391 行，最长测试文件 398 行。重建、订阅、补读的长函数保留完整事务顺序。未测量模型用量。

## 独立复核

在相应版本的隔离任务树根运行。两轮演练可分别按上文条件临时改错，观察同名断言失败后恢复。禁止将实验返回值提交。

```sh
git work backend context events
sh core/src/events/run_tests.sh --lib events::tests::replay::
sh core/src/events/run_tests.sh --lib events::tests::expiry::
sh core/src/events/run_tests.sh --lib events::tests::atomicity::
sh core/src/events/run_tests.sh --lib events::
CARGO_NET_OFFLINE=true npm_config_offline=true git work quality --app
```

[故障测试](tests/atomicity.rs) 在第二次写 events_seen 前通过 SQLite 临时触发器中止。检查七张表无残留、游标及序号未动，原订阅读空，再投两条同事务交付。
第二次在已写缓存、尚未写进度时中止，检查游标、序号、缓存和进度回到动作前，再读得到相同两条且只推进一次。
[断线测试](tests/subscriptions.rs) 另用独占临时 SQLite 文件，关闭连接再打开，拒绝跨读者补读，隐藏已缓存的行，从原进度取得后续修订。

## 同步 #105 后的复核

同步基线 `9b99ac820e1631bc08d54ee9e9b5fd37e96cc256`。从 [模块边界](README.md) 查摄入、订阅和重建反例。
`git work backend evolution` 对整个域提示新增 11 个公开声明。逐项核对为 Batch 的 2 个方法、Ledger 的 6 个方法及 Delta 和 Projection 的 3 个方法。
这些类型只在私有模块内可见。子目录报告中的 rebuild_view 和 read_view_changes 是原方法移入新路径，与全域计数不能相加。域根导出和跨域依赖保持不变。

新增第 63 项 `failed_next_progress_preserves_prior_batch_and_committed_dedup`，在首次补读已经成功、第二次摄入也已提交的条件下，让第二笔进度 INSERT 的 AFTER 触发器中止。
核对旧批次仍能从起点重放，新事件仍可查询，两次摄入均判为已重放。移除触发器后，从旧批次的下一游标只补到新修订，重复补读结果相同。
测试提交 `05916a4` 后，按同一口径统计，Events 实现仍为 3609 行，测试为 3853 行。
相邻装配验证用 `sh app/cargo.sh test --locked --offline -p records --lib compose::` 覆盖来源前进后重放、读权撤销、关联墓碑和行级权限。

本次未修改权威域、接线、五个动作契约、表结构、迁移或检查规则。只验证合成数据，不覆盖多写入者、掉电、外部来源、真实账户、模型或派发。
无数据迁移。获准恢复行为锁定版本时，先在隔离副本按 `896f3a7` 复验。
若需回退 `24d1174`，同步处理后续导航和 `05916a4` 对测试文件的修改，保留回归断言。旧版超长文件需按现行规模门禁复核。
独立审查、本人验收和合入另行进行。
