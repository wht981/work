# 普通会话与多环境离线模拟器

P1-L · [#64](https://github.com/wht981/work/issues/64) · 父项 #62 · 设计依据 #41、#42、#43

在对话 W 里写到一半，从环境 A 切到 B 又回到 A：旧目录、跨聊天回执和迟到的受理各自到达。本目录用纯标准库脚本复跑这条时间线和普通会话十情景，输出确定性 JSON，供 #63 契约与后续实现联调对照。不启动产品、客户端、真实账户或模型，全部外部效果为零。

## 复跑

在任务树根目录，Python 3.9+ 标准库，无需网络：

```sh
python3 -I -B tools/api-fixtures/chat/scenarios.py            # 完整 JSON 报告
python3 -I -B tools/api-fixtures/chat/scenarios.py --check    # 断言失败时退出码 1
python3 -I -B tools/api-fixtures/chat/scenarios.py --scenario chat.unknown
python3 -I -B -m unittest discover -s tools/api-fixtures/chat -v
```

相同输入重复运行输出字节级一致（`test_determinism` 与 `cmp` 均可核对）。报告含设计来源版本、情景名、观察到的状态、逐项断言和副作用计数（`acquire` 实例申请、`start` 启动、`send` 发送、`query` 查回执；本模拟中派发即 `send`）。读取本地记录、目录、预览均不计入。

## 情景

十个稳定情景名与 #9 `9ab0a44ac8db72c582817d863c88cae1ae0a1e90` 的 `engineering/p0/D/collab/chat.js` 及 #38 `9560bc3a2153ad7e4fac63c71bcbd9bc844d69b0` 的 `design/api/v0.1/SCENARIOS.md` 逐行一致：`chat.ready`、`chat.loading`、`chat.empty`、`chat.offline`、`chat.denied`、`chat.not-sent`、`chat.unknown`、`chat.revoked`、`chat.expired`、`chat.accepted`。发/查期望值见 [fixtures.json](fixtures.json)，与 `design/api/domains/chat/check.py --sources` 对照的同一表格相同。

另有三行扩展覆盖：

| 情景 | 覆盖点 |
| --- | --- |
| `chat.aba-switch` | A→B→A 每次切换（含切回）选择序号递增：旧 A、B 目录按序号丢弃，仅本次 A 目录可用；错 Chat、错环境、错尝试、错线程、空证据的回执逐一拒绝；A 的许可在 B 上 denied 不继承；反向选区（anchor 7、focus 2）与焦点不动，S1 归属不变，发 1 查 2。单元测试另枚举四类迟到数据的全部 24 种顺序，并覆盖同环境换模型 m9、连接换代后旧批准失效 |
| `chat.checkpoint` | 草稿修订与接续点：首次打开幂等分配稳定 draftId，仅明确保存产生可跨重开修订；无 draftId 或错 draftId 的保存 invalid；同号重放读旧结果、异参冲突、旧窗口 stale、旧修订只预览、材料换版先重定位再另存，全程零副作用 |
| `chat.manual-pick` | 手选材料并预览路由后取消：零申请、零启动、零发送、零查询，草稿与 Session 不变 |

关键不变量：迟到回执只作用于原尝试（绑定逐字段相等、修订更高、状态仍未知），不覆盖新草稿、新选区或其他聊天；未知结果绝不自动重发，主动核对先登记且每个标识至多查一次，核对标识 Q 与提交标识 K 互不干扰，撤权或到期零查询；确证未发才释放写权且已耗许可不可复用；已受理不再查受理、不标完成；许可与能力快照绑定环境、模型与连接代次，不跨环境继承。

**目录接纳规则（F1）。** 拒绝任何目录响应都完全无副作用：错选择序号、已过期、不完整或修订更旧的响应一律直接丢弃，不清空、不覆盖当前有效目录。判新用 `revision`（对应 #42 `HarnessCapabilities.revision`，按同一适用范围递增）：同一选择序号内仅更高修订替换当前目录，不高于当前的一律丢弃；`expiry` 只是单次响应的有效期 TTL，只用于判断 `now >= expiry` 的过期拒绝，绝不参与新旧排序——后发起刷新的短 TTL 响应照常接纳，旧请求的长 TTL 迟到响应不回退新修订。换代或换选择后旧目录自然失效，需按新 choice 重新读取。覆盖：正常更新、乱序旧修订拒绝不动现状、短 TTL 新修订接纳、长 TTL 旧修订迟到不覆盖、不完整/过期拒绝不动现状。

**requestId 账本级唯一（F2a）。** World 维护按 requestId 索引的请求账本：同一 requestId 最多登记一次尝试。同号且冻结输入（目标、正文、引用、线程）一致时，直接返回原尝试当前状态，零核销、零申请、零发送、不重复入账；同号异参返回 `conflict`，零副作用。与普通 `busy`/`denied` 拒绝一样，未进入账本的拒绝不消耗许可。光标与滚动属于视图状态，不纳入 requestId 冻结意图元组（依据 execution README 单写冻结输入不含选区偏移）。

**Run 生命周期与写权释放。** `unknown → accepted → succeeded/failed/interrupted`。受理回执只在 `unknown` 时生效且保留写权；归属、尝试、修订匹配的终态回执从 `unknown` 或 `accepted` 均可登记并释放写权，错配、过旧修订或 `accepted` 后的 `not_sent` 矛盾回执一律忽略不误释放。主动核对： `unknown` 下按 Q 标识登记后至多查一次；`accepted` 下不再查受理（ack 核对零查询），仅终态核对可登记一次查询并推进终态；撤权或到期两种状态下均零查询。

**线程单写占用（F2b）。** 写权键为 `(source, account, profile, thread)`（与 #42 原生键一致）。同一逻辑线程存在未解决的 `unknown` 或仍占用写权的 `accepted` 尝试时，新 requestId 返回 `busy`：不申请、不发送、不入账、不核销许可。确证未发（`not-sent`）或可核实终态（`succeeded`/`failed`/`interrupted` 回执）释放写权后，同线程新请求可正常发送；不同线程与不同 Chat 的线程键互不误伤。

**时间一致性（F3）。** `World.submit` 把 `self.now` 一致传入 ready 校验与 `Trace.submit`，许可只在尝试真正进入账本且通过全部校验时核销；`now=0`、目录 `expiry=1` 的边界正常入账发送。`Scene.scroll` 与 anchor/focus 一样排除布尔（`type(x) in (int, float)`），True/False 均判 invalid。

**fixture 本地规则（非生产契约）。** 候选清单只有 SaveCheckpoint（要求既有 draftId），没有创建 Draft 的动作；chat README 只写「首次打开分配稳定 draftId」。本模拟器把分配建模为 `World.open_draft` 的幂等本地行为：首次打开分配 D1…，重复打开返回原值，分配本身不产生修订。此规则仅为测试输入，不新增生产契约动作。

**反向选区与 UTF-16。** anchor、focus 按 UTF-16 码元计，anchor > focus 表示反向选区，保存、恢复、重定位全程不排序、不丢方向；偏移不得切开代理对（`Scene("a🪴b", 2, 0)` 按码点看似合法，按 UTF-16 无效）。与 v1 Anchor 语义一致，未简化成码点截断。

**十情景计数来源核对。** 发/查计数已在六处原文一致：#38 `9560bc3a2153ad7e4fac63c71bcbd9bc844d69b0` 的 v0.1/SCENARIOS.md、主线 chat 域 README 与 check.py、harness 域 README、execution 域 README 与 test_execution.py、events 域 check.py、delivery 域 check.py 与 README：ready 1/0、unknown 1/2、revoked 1/0、expired 1/0、accepted 1/0，其余 0/0。

**来源命名差异（仅记录，不统一）。** 情景结果写 `not-sent`，#43 Run 状态写 `not_sent`；去重与修订错误名各域不一：project 域同号异参报 `reused`、旧修订报 `conflict`，chat 域同号异参报 `conflict`、预期修订不符报 `stale`。本工具输出固定使用 fixtures.json 的稳定写法，跨域联调时按上表对照。

## 故障注入负例

`fixtures.json` 的 `faults` 列出五个稳定故障名，报告逐一在对应情景注入并断言被检出（`detected: true` 且列出失败断言）：`foreign-receipt`（串线回执被接受）、`receipt-clears-draft`（回执覆盖新草稿）、`auto-resend`（重连自动重发）、`stale-catalog`（旧序号目录重新点亮）、`revoked-query`（撤权后仍查询）。负例证明断言能抓出串线、覆盖草稿与自动重发，而不是空转。

## 合成数据与边界

`simulator.py` 的类型（Scene、Choice、Binding、Proof、Trace、Archive、World）是可替换的合成输入，不是生产公共类型。字段名对应主线 `2dc0a7a1abc7082fca297cbef78d294ba8e339fb` 候选契约：Checkpoint 的 anchor/focus/scrollTop/focusArea 见 #41 `design/api/domains/chat/contract.json`，Choice 对应 #42 SessionRoute/HarnessCapabilities 的选择序号与代次，Binding/Proof 对应 #43 Run 的冻结输入与 Receipt 证据。时钟、权限、连接均为布尔或整数替身。

未验证：真实网络次数、授权隔离、窗口焦点、重开持久性、并发事务与厂商服务。脚本只检查给定事件次序与内存观测。发现候选契约差异时按协作流程 `git work relay report 63` 反馈，本目录不改 `contracts/`。
