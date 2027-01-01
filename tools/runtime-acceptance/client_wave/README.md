# #323 · 三端验收

从可信任务树根执行。单线入口用当前树，独立回放用指定产品提交和当前树的 A8 测试。正式交接只采信干净提交。依赖已有 Cargo 缓存和 Unix 双向管道。

```sh
export CARGO_BUILD_JOBS=2
python3 -EsB tools/git_guard/client_wave.py --line A8
sh app/cargo.sh test --locked --offline -p records --test wave_a8 -- --nocapture
python3 -EsB -m unittest discover -s tools/runtime-acceptance/client_wave
python3 -EsB tools/runtime-acceptance/client_wave/offline.py --sha "$(git rev-parse HEAD)"
```

## 可观察的边界

每端四个独立临时库。先提交安装选择和读取授权，将核实过的合成安装依据带入目录刷新，再按模型选择和消息版本单次批准。目录与账号均由合成输入提供。缺失候选不能绑定。适配器握手不提供账号或按模型的操作许可。

| 每端场景 | 池启动 / Core 发送 / 释放 | 重开及同号重放后 |
| --- | --- | --- |
| 正常 | 1 / 1 / 1 | 原 Run 为 succeeded，accepted、progress、succeeded 各一条 |
| 撤销执行许可 | 0 / 0 / 0 | 无尝试，未核销 |
| 撤销读取许可 | 0 / 0 / 0 | 无尝试，未核销 |
| 写后 EOF | 1 / 1 / 1 | 原 Run 为 unknown，回执为零 |

- 申请池时用另一只读连接核对已提交的尝试与核销关系。池只创建隔离的合成 shell 对端，清空继承环境，逐个统计管道写出的完整帧。Chat 返回持久登记时的 Unknown，后续结果按原 Run 和回执读取。错代回执及重复进度、终态均不能新增记录。EOF 后由测试宿主显式调用 compose_advance_harness_generation，自动通知尚未验证。
- Codex 由 NativeSession 直接使用池流。模拟授权后 initialize、initialized、turn/start 各一次。验关联受理和终态，断线时原尝试仍未知。在含 #318 任务记录的候选提交上，offline.py 另要求同一池流收到一次原生文本增量，核对线程、轮次、条目和原样空格。Core 的 progress 仍是单独注入的合成观测，自动转交未测。
- 依据 ADR 0011，records 不链接 mock-acp。OpenCode 与 Kimi Code 通过池收集合成数据。前两帧为预期的 initialize、session/new，第三帧 fixture/observe 仅触发对端样本。**实际 session/prompt 写入为零**。Core 回执由测试宿主注入。不能用观察到的文本或请求结束推断执行成功。
- offline.py 在临时导出目录复跑 A8，把上述两端正常和失联的四组观测交给同版 mock-acp 独立集成测试。校对公开适配器出帧、七字节分段输入、原会话增量、错代、请求终态和断线。OpenCode 的请求终态由公共 Stream 核对，Kimi 还核对方言终态。候选含 #319 或 #320 的任务记录时，各增加一项对应 Bridge 测试。#319 使用 opencode 1.19.6 的合成握手，record_write 仅注入写证，核对首帧和候选终态。#320 核对合成 CLI、新会话与文本，Bridge 不接收请求终态。缺组、编译失败或断言失败均不出通过结论。临时库、导出与合成帧随运行清理。

## 真实证据

仅 A8 在本轮授权内手动运行 `python3 -EsB tools/runtime-acceptance/client_wave/handshake.py --manual`。只允许已识别的本机原生 CLI、临时目录、禁网沙箱和 initialize。无有效隔离则停止，未找到 CLI 不启桌面。输出只保留版本和分类。CI 与默认离线入口均不执行探测。

| 本轮观测 | 真实二进制 | 登录与模型目录 | 模型调用 | Work 真实整链 | 本人试用 |
| --- | --- | --- | --- | --- | --- |
| Codex | 0.180.0 初始化响应 | 未测 | 未测，0 次 | 未测 | 未测 |
| OpenCode | 1.19.6，初始化首行等待 10 秒超时 | 未测 | 未测，0 次 | 未测 | 未测 |
| Kimi Code | PATH 无 kimi CLI，未测 | 未测 | 未测，0 次 | 未测 | 未测 |

探测不开放账号读取或模型发送。A1–A7 同版复验须另核实真实装配、工具禁用、无重试、可取消和隔离。任何后续真实发送仅由本轮唯一 A8 树执行，须先核对原树和历史台账，在该树 Git 私有目录按轮次、端排他持久占位。缺账、版本漂移、无法证明未发送时停止。超时和未知均计入一次上限，严禁补发。
