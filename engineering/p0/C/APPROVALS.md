# C3 实测补充 · 同一服务上的审批和定向中断

**Codex 能把待审批请求标到具体线程、轮次和条目，也能只中断 B。Work 要决定谁可以答复或中断。** 在 B 被中断后，A 保留了原审批，或沿原来的响应流继续输出。只有一个核心连接时也能办到。无需为每个聊天单开服务，也不能把持有同一服务凭据的连接当成互相隔离的权限域。

## 复跑与安全范围

```sh
cd "$HOME/.codex/worktrees/p0-c-codex/work/engineering/p0/C" && .venv/bin/python -EsB approvals.py
```

本机 macOS arm64、Codex CLI 0.178.0、Python 3.14.4、websockets 15.0.1。依赖安装见 [C3 复现条件](C3.md)。[脚本](approvals.py)复用 [C3 的隔离启动器](live.py)、[固定二进制摘要和基础沙箱](blank.py)。每例一个新的 App Server、两条使用相同临时凭据的回环 WebSocket、独立临时根和一个回环 HTTP 服务，两个监听端口均由系统分配。结束时关闭自有进程并检查临时根已删除。没有接触日常档案、已登录账号或付费模型。

- **真实二进制**处理原生线程、工具请求、审批策略、等待状态、请求解决、轮次中断、恢复、终态和历史读取。使用 `approvalPolicy=untrusted`、只读工具沙箱，外层 macOS 沙箱禁止派生执行进程。模拟模型只提出不存在的合成命令。唯一主动答复是 `decline`，零批准，工作目录保持为空。
- **本地替身**只提供 Responses SSE。第一个响应送出 `exec_command` 工具调用，审批通知由真实 Codex 产生。A 拒绝后，模型替身核对收到的是 A 对应的 function_call_output，再输出三段固定文本。A 的两次 POST 属于一次 `turn/start`，包含工具拒绝后的续答。没有第二次派发。B 的一次请求在审批等待或首段输出后中断。
- **宿主模拟**在发出 A 后把当前选择标为 B，先让 B 进入等待或发出首段，再放行 A 的工具调用。脚本用真实请求做归属检查，拒绝当前选中的 B 代答 A 和重复答复。这部分是测试客户端的判断。没有切换真实窗口，也没有实现产品进程池。

## 连续三轮结果

| 场景 | 操作 | 真实 App Server 观测 |
| --- | --- | --- |
| shared | 单连接创建两个线程。B 先等审批，随后 A 也等审批 | 同连接收到两个请求，ID 不同。A 的 threadId、turnId、itemId 和合成动作均匹配 A。中断 B 清理其请求，A 仍为 waitingOnApproval，原请求可拒绝，随后 A 正常完成 |
| split | A、B 各用一条连接，仍在同一个进程内 | 各自收到本线程的审批。B 能看到 A 的等待状态，未收到 A 的审批正文。B 中断后 A 的原审批仍可处理 |
| stream | B 已收到第一段文本，模拟服务保持流打开，A 正等审批 | 仅 B 变成 interrupted，A 等待标记和审批仍在，拒绝后完成 |
| continue | A 已拒绝工具并收到续答第一段，暂扣后两段，B 正等审批 | 中断 B 后放行 A，原轮次收齐三段并完成。模型侧没有第三个 A 请求 |
| rejoin | 第二条连接先只读 A，再显式恢复 A | 只读时看到等待状态。恢复后收到同一请求号、线程、轮次、条目和动作。第二条连接拒绝后，两端都收到请求解决和该轮完成。没有新开轮次 |

前四例都先把 B 线程与 A 的非空轮次 ID 错配，服务返回 `-32600`。改用 B 自己的线程和轮次后收到空对象回执，再分别核对 `turn/completed` 和 `thread/turns/list` 的原轮次终态。等待审批的 B 被中断时，命令条目为 declined、审批被清理、轮次为 interrupted。A 主动拒绝后命令条目同样为 declined，但轮次为 completed。不能拿条目结果、`serverRequest/resolved` 或中断回执替代轮次结论，外部副作用还需另查。

另有两个单次探索，未计入上述三轮。两个客户端均使用同一临时服务凭据和合成样本。在测试驱动已知原标识时，未订阅该线程的第二条连接也曾成功中断该轮，另一次成功拒绝其待审批请求。没有测试允许执行、陌生凭据或不同身份。**没有收到审批正文不能作为禁止操作的保证。** 这两项只记录受控观察，日常回归限定为原连接或显式恢复后的拒绝。

```text
shared | wrong pair -32600 | B interrupted | A waiting → completed | POST A2 B1
split | wrong pair -32600 | B interrupted | A waiting → completed | POST A2 B1
stream | wrong pair -32600 | B interrupted | A waiting → completed | POST A2 B1
continue | wrong pair -32600 | B interrupted | A streaming → completed | POST A2 B1
rejoin | same pending request on both | second declined | both completed | POST A2
PASS | Codex 0.178.0 | loopback fixture only | zero grants | temporary roots removed
```

## 对 00 和 03 的建议

1. 只向可信核心交付连接能力。原生事件按实例、连接代次、线程和轮次归属，审批还绑定请求号、条目、动作、版本和授权。重放时合并同一未决请求，已解决即撤销各视图的旧操作。不能仅按当前窗口、订阅状态或请求号分发。
2. 使用官方审批与 `turn/interrupt`，不要为停止单个聊天杀掉共享服务。发送前检查写权及原轮次标识，不允许空 ID。收到终态前显示正在核对。只读入口不自动恢复。原进程消失后按[统一池验收](POOL.md)处理。
3. 尚未验证真实 UI、用户允许执行后的结果、文件审批、外部工具进程清理、长断线、跨账户和正式核心的持久化互斥。当前证据仅及固定版本、合成命令与短时回环连接。

[官方 App Server 指南](https://learn.chatgpt.com/docs/app-server) · [固定版审批类型](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server-protocol/src/protocol/common.rs#L2016-L2045) · [固定版中断检查](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server/src/request_processors/turn_processor.rs#L1725-L1799) · [恢复挂接监听](https://github.com/openai/codex/blob/1009efd55b938f3e7c7e04d2ca19e4e54b2d389d/codex-rs/app-server/src/request_processors/thread_processor.rs#L4724-L4736)
