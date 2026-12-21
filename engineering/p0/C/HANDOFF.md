# P0-C · C2 原生会话互通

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
