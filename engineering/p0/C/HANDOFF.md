# P0-C · 原生审批和定向中断

```sh
cd "$HOME/.codex/worktrees/p0-c-codex/work/engineering/p0/C" && .venv/bin/python -EsB approvals.py
```

**新增实测**　[五组证据和验收边界](APPROVALS.md) · [脚本](approvals.py)。同服单连接双线程、分连接、B 流式中断、A 流式接续、恢复后审批重放，连续三轮全部通过。前四例错配返回 -32600，中断 B 后 A 原审批仍在或原响应流继续，B interrupted、A completed。恢复后两端可见同一审批。共享服务凭据不能充当聊天之间的权限边界，仍由可信核心核对归属和写权。

- **版本与反馈**　#8 接续 `ecd69ba222a50129afdfaaef01364876441dc738`，分支 `p0/8-c-codex`。按要求把上一轮模拟推进到真实 App Server 0.178.0、本地模拟模型。Python 3.14.4，websockets 15.0.1。空白档案足以验证，未用已登录账号，零批准、零付费、临时根已清理。上轮“真实审批和中断未测”在本次限定范围内已补齐。
- **检查**　额外参数启动前拒绝。原 live.py 四例、blank.py、interop.py、目录 22 项模拟通过。git work test 通过 38 项 Python 与 2 项 Node。使用主线规范 ea649bc，未改公共接口。最终 SHA 见本聊天。
- **接续**　00 只读报告零启动。03 仅在授权后接入，优先验证实际核心的审批归属、迟到决定与定向中断。未测真实窗口、批准后运行、文件审批、真实工具清理、跨账户或产品动态池。独立审查和本人验收待进行，无阻塞决定。

---

## 统一进程池的线程归属与验收

```sh
cd "$HOME/.codex/worktrees/p0-c-codex/work/engineering/p0/C" && python3 -EsB test_pool.py && python3 -EsB -m unittest discover
```

**C3 衔接**　按 A4 `4b014610d93869504d9c38e2bc559d5f00f1ee19` 更新。统一池方向已确认，尚未实现。00 手选报告零启动，接入后由可信核心按兼容条件管理多个实例。原生能力、核心责任与逐项验收见 [POOL.md](POOL.md)。保留下方同服双写反例。

- **复跑结果**　Python 3.9.6，新增 7 项纯模拟，全目录共 22 项通过。A、B 交错切换，A 审批仍归 A，B 中断只发一次且不影响 A。跨实例和换代复用请求号、错误事件、旧审批、重复派发和缺回执均有拒绝样例。修正模拟中的终态判断后复测通过。主线 `git work test` 通过 38 项 Python 和 2 项 Node 检查。
- **接续**　分支 `p0/8-c-codex`，接续 C3 `f1b51e143f793949cb971832b0799ee2dde0ae45`。联网重试后同步主线规范 `ea649bc5d8ef6cb7afd4c943bb3b995161a6e550`，GitHub main 同版，保护检查通过。最终提交见本聊天。独立审查及本人验收待进行，无阻塞决定。
- **未测**　这次只用合成事件，未重跑 A4 矩阵，未调用模型。真实接入时再从核心传输边界核对审批、定向中断、换代、持久化和不重发。实例选择与空闲回收另验。下方保留历史交接，各次测试数按对应提交理解。

---

## C3 · 同服双连接

```sh
cd "$HOME/.codex/worktrees/p0-c-codex/work/engineering/p0/C" && .venv/bin/python -EsB live.py
```

本机可直接复跑，预期四行 local POSTs 依次为 **1、1、2、1**，最后 PASS。全部使用临时档案、随机回环端口和本地合成响应。无真实账户或付费推理。[实验记录、复现条件与固定源码](C3.md) · [双连接脚本](live.py)

**给 A、00 和 #12**　共享服务会广播线程创建与状态。B 读过快照也收不到 A 的逐段文本，显式恢复后两端都能收到后续文本。B 未恢复就能提交第二次输入，原轮次 ID 不变，模型侧多出一次请求。底层连接凭据应只归可信核心。核心按来源、身份、档案和线程限制写入者，在发送前持久登记尝试，核对授权代次，失联不自动重发。03 不靠恢复来观察。

- **版本与反馈**　2026-12-21，#8 追加验证，分支 `p0/8-c-codex` 接续 C2 `2fe8d13f3a49d3b41f7342f157db71cc539ee9d1`，业务基线保留 C1，按规范 `ea649bc5d8ef6cb7afd4c943bb3b995161a6e550` 检查。macOS arm64，Codex 0.178.0，Python 3.14.4，websockets 15.0.1。本地提交 SHA 由工作树根 `git log -1 --format=%H -- engineering/p0/C/HANDOFF.md` 核对。
- **实测**　四个场景连续三轮通过。A 关闭而 B 仍订阅、双端强断约 400 ms 两种情况下，新连接均只读匹配原线程与原轮次，从 active 和 inProgress 到 idle 和 completed，各只收到一次模拟请求。单写对照拒绝 B 和 A 的重复提交。每轮子进程退出，临时根移除。额外命令行参数在启动前被拒绝。
- **回归**　下方 15 项模拟、`interop.py` 和 `blank.py` 通过。`git work test` 通过 38 项 Python 和 2 项 Node 测试，其中 focus 提示来自拒绝样例。无界面运行。未改公共契约。
- **未测与下一步**　内存单写只约束参与检查的调用方。00 还需验证持久化去重和崩溃边界。未测真实档案、外部客户端、真实模型、长断线、审批及取消。进程重启留给 A4。无需本人决定，独立审查和本人验收待进行。下方交接按当时证据保留。

---

## C2 · 原生会话互通

```sh
cd "$HOME/.codex/worktrees/p0-c-codex/work/engineering/p0/C" && python3 -E -s -B -m unittest discover -v && python3 -E -s -B interop.py
```

**给 00 的建议**　把历史快照、实时事件订阅、恢复控制和派发许可拆开。先开放手选报告。真实读取的首选仍是获准的单条 thread/read。按来源、线程、轮次及本地尝试核对版本，写入前核实唯一写入者及其授权代次。失联保持未知，不猜测、不自动续跑。共享服务只复用资源，不能据此共享写入权。此建议适用于 Tauri 和 Electron，不预设 A3 结果。

[能力对照、固定源码与脱敏实测](INTEROP.md) · [无模型实验](interop.py) · [六项并发和重连模拟](test_interop.py)

- **版本**　2026-12-21，分支 `p0/8-c-codex`，工作树 `$HOME/.codex/worktrees/p0-c-codex/work`，原任务基线见下方。C2 接续 C1 提交 `a106248275843255cd7daaf58ce5d1cb52394cfc`。按主线 `5c40839744b55d40cca675067600cd172a1e9707` 的 AGENTS 和 QUIET 复核，未合并主线，保留已安装的主线 Hooks。
- **实测**　预期 15 项 OK，A、B、B2 各看见四条合成历史，X 为空，最后 PASS。本机固定 CLI 0.178.0 连续三轮符合。四条记录原字节不变，已加载 0 → 0，零模型调用。只启动后台管道进程，无窗口、端口或浏览器。四个进程均退出，两处临时根清除。C1 空档案也复测通过。
- **反例**　默认列表只显示 cli 和 vscode，额外两条按 ID 可读。两条不同线程只含合成用户输入，却都返回同一个轮次 ID 和 completed。不能单凭列表或轮次状态确认派发、效果或本人验收。
- **检查**　在本工作树用主工作树的 tools/git_guard 运行 `python3 -B -m unittest discover -s $HOME/Repositories/work/tools/git_guard -v`，31 项通过。主线 `node --test tools/quiet/runtime.test.cjs` 两项通过，focus 字样来自模拟拒绝用例。根应用未创建。C2 不改变公共契约。
- **未测与接续**　托管偏好仍有告警。Orca、OpenCode ACP、Pi RPC 只查公开源码和协议。真实账户、真实桌面互通、活动生产者、原生并发写锁、恢复和受理后断线均未实测。下一步由 00 在持久化边界重放六项模拟，03 仍需另获许可验证真实档案和运行。C2 无外部阻塞，当前无需本人决定。
- **反馈**　C1 后收到追加互通研究要求，适用于 C2。C1 的非空读取未知已补到合成旧式历史，未扩大到真实档案。独立审查和本人验收均待进行。最终 SHA 见本聊天，或用 `git log -1 --format=%H -- engineering/p0/C/HANDOFF.md` 从工作树根核对。

---

## C1 · 原始交接

在本机运行一条命令。先做纯模拟，再启动固定版本的隔离空白探针。

```sh
cd $HOME/.codex/worktrees/p0-c-codex/work/engineering/p0/C && python3 -E -s -B test_read.py && python3 -E -s -B blank.py
```

预期看到 9 项 OK、合成文件一放一拒、空列表、已加载 0 → 0 和手选报告提示。两个 -32600 与一个 -32601 是锁定的负例，最后 PASS 表示边界检查通过。已在本机复现。其他机器可只跑第一项，缺固定二进制或沙箱时第二项会停止。

### 给 03 的建议

现在开放手选报告，空档案探针供开发自检。未来第一项真实操作限定为本人选定单条的 `thread/read`，须先验证来源和授权、预览范围、有效隔离及非空测试档案读取。当前明细接口报不支持。断线保留未知，不恢复、不重新执行。详见[能力表、固定源码和降级步骤](README.md)及[脱敏记录](EVIDENCE.md)。

### 交付和实测

- 工作树 `$HOME/.codex/worktrees/p0-c-codex/work`，分支 `p0/8-c-codex`，基线 `e0341d11ca1b000a43853b5f1812c8a70ca1d73e`，修订 C1，[工单 #8](https://github.com/wht981/work/issues/8)。
- macOS arm64、CLI 0.178.0 空档案连续三次满足断言。托管偏好同步告警，产生临时 SQLite。额外参数被拒绝。合成成功和失败路径未发恢复或执行。
- 在工作树根运行 `python3 -m unittest discover -s tools/git_guard -v` 通过 24 项，`python3 tools/git_guard/quality.py` 通过。根应用未创建，应用检查未运行。
- 未测真实账户、已有历史成功读取、桌面互通、多端并发、运行、审批、中断、真实断线对账和费用。没有访问真实档案或调用模型。未交付完整适配器。

### 接续点

[03 工作单](../../DELIVERY.md) 由 #16 在 00 完成后接续，复用可信派发入口和许可样例。独立审查先在本提交复跑上方命令，检查 [probe.py](probe.py) 的出站限制和 [blank.py](blank.py) 的隔离、失败退出及清理。权限或版本不符时停止真实接入，其他线可继续手选报告。真实访问和执行需另获授权，不阻塞 C1。

当前无需本人决定。独立审查待进行，本人反馈待验收。
