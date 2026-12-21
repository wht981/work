# P0-E · 参考项目与多会话组织

## E6 · 官方服务直连与同一聊天的实时更新

[对照实验与复跑命令](E6.md) · [完成前的官方界面](E6-live.png) · [后台验证](check_shared.py) · [任务记录](../../tasks/p0/10-e-references.json)

- **版本**　接续 E5 `5b2c5d3bbf6917e67d927093ebe277e51110d10b`。工作树 `/Users/hotan/.codex/worktrees/p0-e-references/work`，分支 `p0/10-e-references`，业务基线 `e0341d11ca1b000a43853b5f1812c8a70ca1d73e`，交付时主线规范 `7dcc048`。用 `git log -1 --format=%H -- engineering/p0/E/E6.md` 查本次交付。
- **本人追问**　能否直接连接官方后台，免去来回释放写权并实时同步。官方 26.1201.41126 本机路径实测另启 stdio。即使预启同版本监听服务、设置内部开关，第二进程仍遇到占用。用实验转接器把 Orca 1.4.291 与官方界面接到同一个 0.174.0-alpha.17 服务，五轮在原 ID 上完成。官方实时出现 Orca 的问答，Orca 漏显示两条官方提问，服务端五轮完整。
- **复核**　在本工作树根运行 E6 的代码块。0.174.0-alpha.17、0.178.0 均通过同进程订阅、只读观察、断开补读、并发发言并入同一轮及 E3 双进程回归。临时依赖安装遇到网络错误后重试成功。主线保护测试通过 41 项 Python 和 2 项 Node，焦点违规字样来自预期拦截测试。质量检查覆盖文档和任务记录，根应用尚未创建。
- **限制**　隐藏 Electron 宿主、合成档案、本地模型，已退出实验实例，清理空白档案和应用副本。脚本复跑后台，界面操作与转接条件见 E6。未测日常客户端、真实账号和工具执行、原装宿主前台或跨机。界面权限提示变化，未验证实际提权。未实现产品接入。
- **给 #12、P1-A（原 00）和 P2-C**　手选报告零启动。后续沿用统一池，单独核对发言、审批与中断归属，补读外部提问及回复。避免把两次提交自动认成两个独立回合。无阻塞决定，待独立审查与本人验收。

---

## E5 · 双向界面接续和历史刷新

[操作、结果和限制](E5.md) · [占用时](E5-locked.png) · [重试后](E5-resumed.png) · [任务记录](../../tasks/p0/10-e-references.json)

- **版本**　修订 E5，接续 E4 `b70b74c`。工作树 `/Users/hotan/.codex/worktrees/p0-e-references/work`，分支 `p0/10-e-references`，业务基线 `e0341d11ca1b000a43853b5f1812c8a70ca1d73e`。用 `git log -1 --format=%H -- engineering/p0/E/E5.md` 查交付提交。主线规范 `ea649bc`。
- **实测**　Orca 1.4.291 与 ChatGPT.app 26.1201.41126 内 Codex 的发行版界面及真实后台，两个空白环境分别从两端建聊，两个原 ID 各四轮。只关 Orca 聊天标签后官方可重试。官方切聊天、关窗口仍占用，退出或空闲回收完成后 Orca 可重试。历史列表与正文都可能过时。详见 E5 的操作表和时间线。
- **入口和隔离**　测试使用临时隐藏 Electron 宿主、合成焦点消息和本地模拟模型，保留应用界面、聊天和历史逻辑。原装宿主及真实前台、账号、跨机、三小时闲置未测。已退出实例并清理探针、空白档案、测试程序副本和下载包。界面复核步骤见 E5，未分发临时宿主。仅复跑后台可用 `python3 -I -B engineering/p0/E/check_handoff.py`。本轮 `git work test` 通过 38 项 Python 和 2 项 Node，焦点违规字样来自拒绝异常焦点的模拟测试。
- **给 00 与 #12**　沿用 E4 的统一池方向。读取、写权和补齐外部历史分开确认。暂时无法接手时保留草稿，重试前检查有无重复。无须本人决定。未代填独立审查或验收。

---

## E4 · 统一进程池的分配和回收

[跨客户端续聊与实测](E3.md) · [进程池条件表](E4.md) · [选池验证脚本](check_pool.mjs)

本人已确认统一池方向，依据 P0-A `4b014610d93869504d9c38e2bc559d5f00f1ee19`。E4 接续本分支 E3 `8b298b0dd88f64b1f27a2afd4d40c61d7072ace8`。E2 关于先独占再决定是否共享的建议已被取代。00 手选报告零启动。可信核心按授权、归属与兼容条件管理零到多个实例。同账号也可多进程。Work 动态池尚未实现。

在 `/Users/hotan/.codex/worktrees/p0-e-references/work` 执行以下命令。本机隔离源码为临时材料。若已清理，按 E4 的固定版本与脚本列出的四个路径在独立临时目录准备源码，替换 ORCA_ROOT。不要将第三方源码放入 Work。

```sh
ORCA_ROOT="/var/folders/vd/fl75jlcn239cvhx64534dzwh0000gn/T/work-p0-e.G3389xYu/src-o"
node --permission --allow-fs-read="$PWD/engineering/p0/E/check_pool.mjs" --allow-fs-read="$ORCA_ROOT" engineering/p0/E/check_pool.mjs "$ORCA_ROOT"
```

- **实测**　Node 25.5.0，Orca v1.4.291，四组 PASS。覆盖同时打开合并启动、配置差异分开、禁用共享、超阈值停止接单、旧服务最后释放和空闲计时取消。缺文件对照拒绝执行。22 处固定行号已核对。Node 类型转换有实验性提示。
- **范围**　运行固定源码的决策逻辑，进程、时钟和进程表等为模拟输入。未测真实多账号、中继、系统内存压力、Windows 和实体进程退出。1.5 GiB 与 60 秒只属于 Orca。未重做 A4 或 C3。
- **规范**　`git work sync` 重试后仍报告离线快照 `ea649bc5d8ef6cb7afd4c943bb3b995161a6e550`，GitHub API 另查 main 与快照、本地 main 和 origin/main 一致。doctor 通过，`git work test` 的 38 项 Python 和 2 项 Node 通过。
- **接续**　00 与 #12 可将表中输入用于动态池验收，先验证无权时零启动、同键只启一次、旧实例拒收新聊天、停一留一及最后释放。没有阻塞决定。容量和期限待测，独立审查及本人验收未完成。分支、工作树、业务基线沿用 E3，最新 SHA 由 `git log -1 --format=%H -- engineering/p0/E/E4.md` 读取。

---

## E3 · 同一段聊天在两个客户端之间接续

[阅读结论和固定源码](E3.md) · [复跑脚本](check_handoff.py) · [任务记录](../../tasks/p0/10-e-references.json)

```sh
python3 -I -B /Users/hotan/.codex/worktrees/p0-e-references/work/engineering/p0/E/check_handoff.py
```

- **反馈范围**　本人指出 E2 的进程共享没有回答跨客户端接续，要求查两个方向和 Codex 自身能力。E3 接续 [#10](https://github.com/wht981/work/issues/10) 的 E2 `d5a3917221ba043ae65fd63dd563e02000277e23`，原业务基线 `e0341d11ca1b000a43853b5f1812c8a70ca1d73e`，分支 `p0/10-e-references`，主线规范 `ea649bc5d8ef6cb7afd4c943bb3b995161a6e550`。工作树为 `/Users/hotan/.codex/worktrees/p0-e-references/work`。
- **如何验收**　应输出两个方向，各出现 `listed + read`、`writer blocked`、`3 turns`、`separate home empty`、`2 concurrent threads`。本机三次均通过，包含优化模式。相同历史可见，原后台持有时不能再写。释放后沿原 ID 接续并把旧问答带入下一轮，最后 CLI 接第三轮。换空档案则按 ID 也找不到。两版单进程均实测两份并发请求与对应回答。
- **证据**　Orca 1.4.291、Codex CLI 0.178.0、桌面端 26.1201.41126 附带的 0.174.0-alpha.17。43 处公开源码和文档行号对应 30 个文件。另用两个合成样本局部执行 Orca 解析与桌面最近列表筛选。E1、E2 反例复跑通过。`git work test` 的 38 项 Python 和 2 项 Node 均通过，focus 提示为模拟拒绝样例。工具和应用源码、临时档案均未提交。
- **边界**　真实后台和 CLI，模拟客户端请求和模型。初始沙箱拒绝托管偏好，按 E3 所述仅开放必要的偏好读取后通过。脚本锁定两份 macOS 程序路径和摘要。未用个人数据、凭证或付费服务。未启动 GUI，未确认实际侧栏刷新、点击、跨设备、云端、跨账户、真实登录和工具审批。安装包入口仅适用于所查版本。
- **给 00 与 #12**　先查同一宿主、档案和原生 ID，查看与接手分开。接手被拒绝时保留草稿。Orca 的 Native Chat 转新终端有分叉路径。下一步若有可静默启动且支持空档案的 GUI 测试入口，再补两端列表与释放动作。没有阻塞决定。E3 待独立审查及本人验收，原交接保留在下方。最终 SHA 见回复或 `git log -1 --format=%H -- engineering/p0/E/E3.md`。

---

## E2 · 进程共享、断线与重试

[打开 E2 报告](E2.md) · [跨进程反例](check_writer.py) · [保留的 E1 报告](README.md) · [任务记录](../../tasks/p0/10-e-references.json)

- [工单 #10](https://github.com/wht981/work/issues/10)，分支 `p0/10-e-references`，工作树 `/Users/hotan/.codex/worktrees/p0-e-references/work`。
- 原基线 `e0341d11ca1b000a43853b5f1812c8a70ca1d73e`。E2 接续 E1 提交 `87e0b8c7e0056617c8e33fae762a3acd6bc49c1c`。按主线 `5c40839744b55d40cca675067600cd172a1e9707` 核查静默规则。旧分支 doctor 提示差异，主线 doctor 确认共享 Hooks 有效，未重装。
- 固定 [Orca v1.4.291](https://github.com/stablyai/orca/tree/98bb6c116ee9f2844960515b787a1bfa1e281056)、[Claude Squad v1.0.20](https://github.com/smtg-ai/claude-squad/tree/ce1ffb4392b01f38e2c4599c7c84d2a93973b138)、[Multica 57d1ed6](https://github.com/multica-ai/multica/tree/57d1ed6afb593beb78db8dd0bb3703e3ad35b767)。报告的两个流程图、五类断点和十二项对照均可从正文定位源码。

### 一条命令复跑

```sh
python3 /Users/hotan/.codex/worktrees/p0-e-references/work/engineering/p0/E/check_writer.py
```

需要 POSIX 本机文件锁和 Python 3。预期与实测相同。各档案单独上锁时序号重复为 1、1。按存储共用稳定锁时第二个写入者先被挡住，释放后为 1、2。持有时删锁再建又是 1、1。三组的独立日志均能写入 1。退出码 0 表示同时复现两类风险并通过对照。全程只用临时合成日志。Multica 已有相应保护。

### 核验与边界

- Python 3.9.6 普通与 `-O` 均通过。E1 的 `check_preview.py` 复跑仍新增一项意向添加。E2 核对 47 个文件、113 处固定提交链接的路径和行号，Orca 与 Multica 按 Git blob ID 核对，Claude Squad 按标签提交读取。E1 的 97 处链接也已复核。未逐个打开远程页面。
- Node 25.5.0 在隔离临时目录运行两个局部试件。Orca 共享键五项断言通过。Multica Web 方法在模拟 fetch 前构造的两份正文均无 submission_id。试件边界和输入见报告。无第三方实现进入 Work。
- 任务分支 Git 保护测试 24 项通过。另用主线版本执行 31 项 Python 测试和 2 项 Node 静默测试，均通过。焦点违规输出来自拒绝模拟事件的测试。质量脚本、相对链接、表格列数、围栏和暂存差异另行核查，根应用尚未建立。
- 未启动三个完整应用，未测真实账户、付费执行、服务端事务、实际共享进程、审批交互、断网重连、强杀回收、Windows、跨主机、性能或前台焦点。没有把静态推断当作 A3 实测。

### 给 00 和 #12 的接续点

先做独占执行、归属及回执，分别保护工作目录和持久会话。再按冷启动成本决定同线程复用，按并行进程开销决定跨聊天共享，跨机器派单另拆。验收可先让两份 C 报告共用一个问题，B 迟到只归 B，第三项断线后重开不自动重发。另让 A3 核对取消甲时乙的审批仍回乙。桌面框架选择没有从这些源码推定。

本次追加要求已落实。没有需要本人决定的阻塞项。E2 待独立审查及本人验收，E1 的验证范围保留如下。最终 SHA 见交付回复或在本工作树运行 `git log -1 --format=%H -- engineering/p0/E/E2.md`。

---

## E1 · 原交接记录

### 交付版本与位置

- 工单 [#10](https://github.com/wht981/work/issues/10)，修订 E1，分支 `p0/10-e-references`。
- 基线 `e0341d11ca1b000a43853b5f1812c8a70ca1d73e`。工作树为 `/Users/hotan/.codex/worktrees/p0-e-references/work`。
- [阅读报告](README.md) · [运行反例](check_preview.py) · [任务记录](../../tasks/p0/10-e-references.json)

### 如何验收

```sh
python3 /Users/hotan/.codex/worktrees/p0-e-references/work/engineering/p0/E/check_preview.py
```

只需 Python 3 和 Git。预期对照组索引为空，反例增加一个意向条目，重复后条目仍在且提交与文件内容不变。实测与预期一致，退出码为零表示复现了风险。脚本在临时空仓工作，不操作当前仓库的索引。

打开报告，先点第一段下方的两个固定链接。对照 Orca 的按任务和按派发两种查法，再看 Claude Squad 未选中实例如何做摘要。验收重点是能解释为什么 B 的旧报告不能通过任务号寻找当时版本，为什么后台预览也要验证索引不变。最后核对共同场景中的同名项目、两份分歧、一项未知和返回草稿。

### 验证依据和限制

- 固定到 Orca v1.4.291 与 Claude Squad v1.0.20。Orca 浅克隆传输停滞，改用公开 GitHub Git Trees 与固定提交原始文件，按 Git blob ID 核对。Claude Squad 从标签浅克隆并核对 HEAD。报告中 97 处源码和文档行号链接对应 40 个文件，已逐项检查提交、路径和行号上下界。此为文件核对，未逐一在浏览器加载。
- Python 3.9.6，Git 2.50.1。上述反例普通模式与 `python3 -O` 均通过。另用 SQLite 3.51.0 内存表直接运行 Orca 的单条查询，四次检查返回无记录、B、C、C。复核时按报告表格建合成数据，查询取自链接中的 `getDispatchContext`。第三方源码和提取工具仅在隔离临时目录。
- `python3 -B -m unittest discover -s tools/git_guard -v` 通过 24 项。`python3 tools/git_guard/quality.py` 和 `git diff --cached --check` 通过，根应用尚未创建。质量脚本跳过 P0 Markdown，本目录相对链接、表格列数和代码围栏另行核对通过。提交后按 Git 规范运行 range。
- 两款完整应用、真实键鼠与焦点、真实账号、远程重连、并发锁和规模压测均未测。没有调用模型。状态与导航的端到端行为为代码推断，局部实验范围见报告。未验证 Work 成品。

### 本人决定与反馈

没有阻塞本轮的决定。三项取舍供 00–03 评估，未修改公共契约。E1 待独立审查，待本人验收，尚无本人反馈。

### 交接

下一位先按本页复跑，再对实际提交核对报告中的两条路径。00 可先用手选报告区分“查看这次”和“定位当前”，02 可用迟到的 B 测试核对版本归属，03 可将预览前后索引一致及断线后零重发列入检查。后续追加项目沿用报告的两张表。没有已知外部阻塞。
