# 从三个入口核对同一件事

P1-J · [#48](https://github.com/wht981/work/issues/48) · [Epic #40](https://github.com/wht981/work/issues/40) · 模块 14 候选设计

你在论文里写了半句，想知道输入框复检有没有结果。在设计 Chat 查进度、打开关联 Task，或请 Director 找回同一项工作。相同权限和截至点下，三处对同一事实的版本、出处和判断应一致。**C 版已经本人试用通过，迟到的自动测试只证明 B 版，另一项复检还没核清。** 三者可以同时成立。回到论文时仍是原稿和原方向的选区。

## 先试三个场景

在本工作树根目录用 Python 3.9+ 运行 [合成演练](check.py)。第一条只用本目录，第二条还只读固定 Git 对象，缺失会失败。无需依赖安装、应用、账号或网络。

```sh
python3 -I -B design/api/domains/events/check.py
python3 -I -B design/api/domains/events/check.py --sources
git work api
git work api --peers
```

| 操作 | 人看见什么 | 可核对的调用与禁止事项 |
| --- | --- | --- |
| 分别从三个入口展开上面的三项事实 | 每处按更新时间排序，点开可按原对象和版本找依据。没有 C 的自动测试结论 | `test_three_entries_same_facts` 每页 2 行，共 6 次本地取页、3 次订阅。未改变负责标记、验收或执行 |
| 打开未核清记录，核心准备投递“已受理”，此时读权被撤回。再获授权后重开 | 旧行、旧批次和补读入口失效，仅提示当前无法读取。新快照才显示已受理，不显示完成 | `test_revoke_before_delivery_and_regrant` 撤回前取页、订阅、拉取各 1 次。失权期间拒绝 1 次取页。重授后拒绝旧游标，另取 1 页、新订阅 1 次 |
| 先读第一页，迟到的 B 报告在翻页时提交 | 第二页仍属原快照，订阅后第一批补上 B，三项各一条 | `test_paging_ties_and_gap_before_subscribe` 取页 2 次、误用页游标拒绝 1 次、有效订阅和补读各 1 次 |

每条路径新增的外部查回执、启动、派发、披露、审批答复和分析 Run 均为 0。读者只操作视图，不触发模型或外部轮询。脚本用固定内容、反向选区和调用记录核对，没有接入真实现场。论文版本若已变化，由 05/06 保留草稿并请求重新定位。

## 事实怎样进入视图

核心在同一档案内读取已提交的记录和授权。产生方解释原生观察、判断版本和有效状态。14 只组合它们允许展示的内容。关联查询先核双方、关系自身和用途，再沿明确边取交集。Chat 负责 Task 不表示其中每次 Run 属于该 Task，参与者也不自动负责。没有 Chat 的 Task、没有 Task 的 Chat 仍可查。

[清单](contract.json) 的 imports 是消费子集。下表用事件定位要重读的记录，不从事件名推导业务结果。缺提供方时只展示其余可独立核实的部分，缺权限依据则拒绝相应读取。各视图可独立返回，因此没有所有查询都必须依赖的业务域，`requires` 为空。

| 来源 | 用于查找和更新 | 本域不能做的事 |
| --- | --- | --- |
| C #41 | ChatChanged、MessageSaved 定位 Chat、Message 和修订。草稿、选区和恢复归 05 | 不改原话、路由或接续点，不把临时片段当已存消息 |
| D #42 | SessionAvailabilityChanged 指向 Session，核对 Chat 归属和 Harness 身份 | 不接续、探测或按同名合并线程。原生订阅另经 08 核验 external_read |
| E #43 | RunChanged、ReceiptRecorded、ToolReturnChanged 分别定位尝试、回执和工具交还。ExecutionGrantChanged 使相关授权重新核验 | 不核销许可，不释放写权。不能从断线推断未发，不能把受理当完成 |
| F #44 | TaskChanged 触发进度重读。TaskLinkChanged 用任务与另一端的类型、标识查 TaskLink，按修订显示 related、assigned 或移除及出处 | 不增加 Assignment，不把负责当接手，不把项目归档当任务完成 |
| G #45 | DirectorChanged 按用户和范围核对在任 Bot、角色修订与时限。InvitationChanged 只影响提示视图 | 不继承旧任权限。暂缓邀请不消除待决定事项。CoordinationChanged 只使建议视图重读 |
| H #46 | SourceChanged、MaterialVersionObserved 按来源、材料及版本使缓存失效 | 不扫描目录、访问 Git 或拿旧选区读取新版 |
| I #47 | DeliveryChanged、EvidenceChanged、DecisionPointChanged、DecisionRecorded 使对应交付、证据和判断范围重读 | 不用 B 的报告证明 C，不为手选报告补造 Run，不代验收 |

I 的 DeliveryChanged 和 EvidenceChanged 使用交付修订，DecisionPointChanged 和 DecisionRecorded 使用判断点修订。交付版本与判断目标版本分别核对，不能跨对象比较修订号。

例如 07 的关系以两端为键，14 可给这行分配临时展示引用，回查仍用两端，不创建业务关系编号。角色绑定同理。不能唯一匹配来源时返回缺口，禁止按标题、文本或到达时间补配。源域没有可验证的变化通道时只能提供标明截至点的快照，不能宣称持续同步。

## 读取约定

以 [contract.json](contract.json) 为完整字段类型表。对象由同一响应中按标识寻址的记录组成，引用不隐含第二次网络调用。所有 id 非空、大小写敏感、在类型和授权范围内唯一，不可从显示名推算。修订为正安全整数，时间以带时区的绝对时间表示，核心判定到期，等于期限即失效。可选字段缺省表示无依据或不适用，不能补成许可。

| 对象 | 字段和约束 |
| --- | --- |
| ViewQuery | 首次随请求提交查询内容和唯一 id，后续按 queryId 绑定不可变条件。entry 为 Chat、Task、Director，anchorId 分别指 Chat、Task、在任 Bot。scopeId 指请求范围。limit 为 1–100 的整数。换入口、过滤、页长或用途须新查询 |
| ViewRow | id 是视图内稳定行键。sourceKind、sourceId、sourceRevision 指向获准来源及修订，version 是可选产物版本。revision 是该行投影修订，依赖变更也可递增。updatedAt 取可见变更时间。summary 仅含可读摘要，provenance 至少一项可追溯出处。gaps 只解释可见记录的缺口，allowed 仅列可核实的展示动作，如打开依据。两者可为空 |
| ViewPage | queryId、asOf 和有序且去重的 rowIds。非末页只给 pageCursorId，末页含空结果只给 changeCursorId。按 updatedAt 降序、稳定行键升序分页。所有页共享同一读取截点和 asOf |
| Cursor | id 为核心签发的不透明句柄。kind 仅 page、change，expiresAt 不晚于相关读权。内部绑定主体、档案、账户范围、用途、角色与授权修订、查询全条件、协议代次、快照和保留窗口。页位置与变更位置不可互换。客户端只比相等，不加减、不解析 |
| ViewSubscription | id、queryId、state、expiresAt。成功后 live，断线 paused，按最后已应用游标补齐后 live。取消、过期、换代或撤权转 closed，旧句柄不能重开。多窗口各自持有进度 |
| ViewChanged | 本域传递事件。id 在订阅内稳定，rowId、revision 标识行变化，sourceKind、sourceId、sourceRevision 保留来源。upsert 的 valueId 必须指向随批返回且键和修订相符的完整 ViewRow。remove 只用于仍可合法指明的已知行，不带 valueId 或正文 |
| ViewBatch | subscriptionId、fromCursorId、nextCursorId、asOf、有序 changeIds 和 more。引用的变化和行随批交还。more 只说明该截点还有可见变化。空批不推进游标，more 为假。asOf 是核心读取截至时间，不能当作外部最新状态或排序序号 |

mode 取 `links` 读关联与负责来源，`search` 在获准摘要内匹配非空 term，`today` 按 day 和 zone 查到期或待本人判断的事项，`unresolved` 查未核清尝试，`progress` 按项目组织可见任务与依据，`members` 查有依据的参与和负责关系。仅 search 接受 term，仅 today 需要公历日期 YYYY-MM-DD 与 IANA 时区，区间为当地日初至次日日初，右端排除。日期、时区或目标有歧义时先澄清，保留原句，只列有权辨认的候选。不显示全库总数或推测成员在线。

ViewPage 的排序只适用于 14 的组合视图。#41 的 ReadChat 可复用 page 句柄，仍按该域的对话列表倒序和消息 sequence 正序取页。游标绑定原操作与排序，不得转给 QueryView 或直接开订阅。

## 五个本地操作

每次调用由可信核心核验宿主来源、主体、档案、账户、用途、范围、目标版本、授权修订及期限。输入中的 id 只用于定位。五项均为 read / read，订阅和取消仅维护短期传递状态。没有修改业务事实的入口。手动查外部回执属 10，另需 external_read。写入、执行、披露和批准分别回原域校验。

| 操作及必需输入 | 成功结果 | 特有失败与恢复 |
| --- | --- | --- |
| QueryView(queryId, pageCursorId?) | 首次带 ViewQuery，返回 ViewPage、行和一个游标。次页带原查询的页游标 | invalid 拒绝非法条件。多义目标先澄清。跨查询或丢失快照走 reset |
| SubscribeView(queryId, changeCursorId, requestId) | 返回 ViewSubscription。从快照截点之后补齐，再跟随提交。相同主体和请求号、相同冻结输入只返回原有效订阅 | 同号异参 conflict，已关闭 closed。不能用页游标开流，不在失败后悄悄开第二条 |
| ReadViewChanges(subscriptionId, changeCursorId) | 返回 ViewBatch、变化和必要行。推送沿用相同批次格式。more 为真时按 next 继续取 | 非本订阅进度、保留期不足或无法证明连续时 reset。断线保留最后成功游标，不按客户端时间猜起点 |
| CancelView(subscriptionId) | 释放本人的订阅和待发队列，返回空。重复、未知或他人的句柄对调用者同样无内容，不影响他人 | 身份无法验证时拒绝。已失去内容权时仍允许清理自己的句柄。丢响应可重复取消，旧批次丢弃 |
| RebuildView(queryId) | 重新核权并从当前已提交记录生成第一页，后续仍走 QueryView。新视图使用新代次和新订阅请求号 | 先停本窗口旧流，重建失败只保留输入和缺口提示，不混合新旧页面。其他窗口不受影响 |

**权限先于命中和计数。** 核心对入口、关系、对象、引用、字段和派生摘要逐项裁剪，再做搜索、排序、计数和分页。求交集后才能向 Director 本地展示，交给外部模型另需披露授权。越界对象和不存在的对象返回同样的空结果，不能通过错误、关联数、占位符、游标跳号、more 或隐藏变更通知猜出它们。范围整体无效返回统一 denied。可见对象缺依据才显示“未知”。没有读权的整个对象不显示。

**权限变化优先于补读。** 发页、出队、重放、客户端应用和重新展示前均核查有效代次。授权变化与提交排序，先使旧代次失效，再允许后续传递。撤权、角色换任、范围缩小、读权到期或无法核实，立即停止相关流并清除旧页、缓存、索引、指纹和在途内容。仅发无对象信息的失效信号，不用 remove 暴露隐藏对象。离线无法核实则遮蔽内容，重新获权须重新查询。不能承诺收回此前已合法披露的内容。只撤外部核对权时，仍可显示获准的本地未知记录，不再提供核对入口。

## 从快照接到增量

1. **取一个截点。** 事实和可供恢复的变更依据在同一核心事务提交。读者在一致性快照内固定数据、授权代次和已提交位置 H。H 只在核心内部使用。分页期间有写入，仍按原截点取完各页。末页的 change 游标指向 H。缺页、越期或保留窗口已越过 H，整组重建。
2. **补齐再跟随。** 注册时先保留 H 之后的连续范围，在同一提交序列中划定追赶终点。先补到该处，再按序排入后续提交，避免先查后订的空窗。每批包含完整的可见事务，不拆开同一事务的多行。过大、队列溢出或核心重启失去保留能力时停流重建。隐藏提交不改变客户端可见位置，也不单独触发推送。
3. **辨认变化。** 源事件按档案、来源域、账户或连接命名空间和事件身份去重。同号异内容或同一源修订相互矛盾，隔离并回源域核实。事件只是失效提示。按原对象、版本和权限从核心重读，旧修订不覆盖新行，缺中间事实时不能用片段拼出终态。临时流式片段不进游标、历史或证据。投影变化使用自己的递增修订，删除后保留最小修订上界，防止迟到记录复活。
4. **应用一批。** 同一订阅从同一游标重复读取已形成的非空批，交还相同批次。读者检查当前代次、起始位置、引用、行修订及完整性。旧订阅批直接丢弃。已应用的同批同内容忽略，异内容拒绝。后批先到标 gap，从原游标补读，不能跨过缺口。全批行、移除上界、批次指纹和下一游标一起生效。应用前崩溃仍从旧位置重读，恢复时若不能证明一致则重建。只在保留窗口内缓存去重依据，不保存旧摘要作指纹。
5. **判断移除。** 普通筛选退出且仍能指明原行时才发 remove。按 #44 的 `TaskLinkChanged` 用 taskId、targetKind、targetId 重读该对端点的授权快照。事件缺 mark 或 linked 不推断解绑，连端点也不能确认就重建。只有源域确认关系已解除才移除。转移的两条通知共用 changeId，可据此关联，仍按各自 eventId 去重。收到任一通知即重读任务的获准关联快照，不等第二条，也不猜隐藏端点。若同一事务涉及两个可见端点，按完整可见结果一起替换。演练先让一端缺失，再在整批生效前模拟崩溃，两次均保留原关系，重试后两端一起更新。见 `test_link_removal_requires_pair_snapshot` 和 relay `44-48-link-removal`。

临时不可用标记“同步中断”，只在读权仍可核实时展示有截至时间的旧视图。断线后先核权，原流可恢复时用最后成功游标补读，否则走 RebuildView。游标过期与权限过期分别返回 reset 和 denied，不顺延授权。未知版本、必要字段缺失或无法辨认操作返回 unsupported，停止增量和一切依赖该判断的动作。以上名称仅用于候选业务结果。

## 如何复验结果

| 检查入口 | 核对点 |
| --- | --- |
| `test_lost_reply_replay_out_of_order_and_crash` | 同一尝试先未知后已受理。后批先到、原批重取、应用前崩溃、再次补读、旧批重来，共 5 次本地取批。最终只有已受理，游标不倒退 |
| `test_filtered_before_search_and_delta`、`test_origin_duplicate_conflict_stale_and_tombstone` | 隐藏记录不命中、不推进可见游标。另见 `test_redact_before_matching_and_hide_private_only_edits`，只改私有摘要时，公开行的排序、显示时间与修订保持原值。相同来源同号不同内容被拒。旧版本不复活已移除行，去重记录不留旧摘要 |
| `test_binding_and_cancel`、`test_exact_limit_and_two_subscriptions`、`test_delayed_after_rebuild_and_paged_revocation` | 换主体、档案、入口、用途、过滤或页长不能续读。两个订阅进度不可串用。取消后在途批、重建后旧批、撤权后次页均不能生效 |
| `test_expiry_retention_and_unknown_version`、`test_wrong_payload_and_reused_batch_fail_closed` | 到期边界、日志裁剪、未知版本、错行与同批异内容均不能继续应用。游标过期而读权有效时重建，两项原事实仍在 |
| `test_wait_disconnect_rule_replay` | B1 原工具在等，B2 已产出 C 报告。交还中断后，重复报告、回传观察和协调规则通知到达。取页和订阅各 1 次，取批 5 次。只显示一份报告和交还未知，原有两次 Run 不补送、不新增 B3 |
| `test_contract`、`--sources` | 限制五项只读操作，核对七域引用和关键字段。另按固定 #38 的 SCENARIOS.md 比对 #9 十个稳定 ID、模拟发查数、结果及无正式接口和联调标记。COORDINATION.md 的原工具等待、交还未知、另获授权规则重复触发分别共 2、2、3 次 Run，三行互相独立 |

十情景的发查数来自上游模拟。比如 chat.unknown 的发送 1 次、主动核对 2 次来自执行域，chat.revoked 和 chat.expired 各发送 1 次、核对 0 次。14 展示既有记录不增加这些次数。独立规则已获授权且另有 B3 的情景只观察已有第三次尝试，不能从交还未知自动转入。脚本核对上游表格，不执行其他工作树的代码。

## 版本、证据与退出条件

| 候选需求 | 已确认边界 | 可定位实现 | 真实验证 |
| --- | --- | --- | --- |
| #38 `9560bc3a2153ad7e4fac63c71bcbd9bc844d69b0` 的 README、CATALOG 模块 14、OBJECTS、MESSAGING、COORDINATION、LIFECYCLE、COMPATIBILITY。本文五项操作、时序、上限和错误均待评审 | 主线 `d34c291c9f7fc1a3e22cd9d0001403e84526adb8` 的 [ADR 0007](../../../../engineering/decisions/0007-backend-boundaries.md) 与[架构](../../../../engineering/ARCHITECTURE.md)确认单一核心写入、按版本判断、未核清不重发、Director 只能建议 | 只读核对 #13 `aee9452f84f7c0d8e9968096660c258853b4c0bc` 的 contracts/API.md，桌面 v1 仅 read、select_report、save、finish。本域无生产接口 | 无。内存演练抽取协议关键字段，用合成行、逻辑时间、单账户来源和顺序注入故障。未测多进程、真实数据库原子性、持久化重启、撤权传播延迟、跨事务背压、真实工具或 UI |

**兼容顺序。** 旧页面继续用原四命令，兼容核心先行。新页面接旧核心时保留原有本地能力和输入，禁用本域入口。有快照能力而无订阅能力时可手动重读获准快照，不后台轮询。新旧双方协商后才发可选字段，旧端严格解码时不发送陌生字段。遇未知状态不放宽权限。字段改义、删除、必填变化或接入产品须另获授权并补 ADR、契约生成与新旧组合验证。所有支持端完成迁移、回退窗口结束并另获批准后才移除旧入口。

**回退和待决。** 停止新流，丢弃派生缓存与游标，保留源事实、原尝试、未决许可状态和输入，回到兼容的本地读取。不能恢复执行资格。本稿不迁移数据。保留哪些内容、日志与游标期限、未知执行接管条件仍待本人决定。演练中的 10 和 20 个时间单位只用于测试到期先后。独立审查和本人验收另记。#25 维持延期，不改变 P2 条件。
