# 多 Harness 接入 · 一段对话可以经历多种执行环境

## 先分清三个选择

| 用户在选什么 | 影响什么 | 例子 |
| --- | --- | --- |
| 执行环境（Harness） | 谁管理代理循环、工具、会话与权限 | Codex、Claude Code、OpenCode、Pi |
| 模型 | 选定环境实际能调用的推理能力 | 由当前客户端、宿主和账户提供 |
| 本次选项 | 当前模型和环境支持的行为 | 推理强度、模式、附件、权限 |

还要分清两种路由。本人明确选择用 Codex 时，连接哪个适配器是确定的工程问题。本人说“再找一个独立意见”时，Director 可以依据能力、预算、隐私和可用性提出人选。选择执行者和允许它接触材料是两次判断。

## 从 Orca 学到什么

以下是公开实现的结构证据。对应用行为的判断限定在链接所示版本，不能据此承诺其他版本或本机账号的实际能力。

1. **Codex CLI 与 App Server 是可以同时成立的。** 在终端路径中运行交互式命令。在结构化聊天路径中，应用可以通过 Codex 可执行程序启动 app-server，使用协议处理线程、运行与审批。Orca 还描述了以终端会话为底层的聊天视图。可参考 [Native Chat 说明](https://github.com/stablyai/orca/blob/v1.4.291/docs/site/content/docs/agents/native-chat.mdx)、[Codex 启动解析](https://github.com/stablyai/orca/blob/v1.4.291/src/main/codex/structured/launch/codex-structured-launch-resolution.ts)和 [OpenAI 协议文档](https://learn.chatgpt.com/docs/app-server)。
2. **入口统一，协议保留差异。** Orca 的[注册表](https://github.com/stablyai/orca/blob/v1.4.291/src/main/runtime/agent-session/installation/structured-agent-runtime-registrations.ts#L260-L288)按标识找到执行环境。Codex 和 Claude 有专用接入，Pi 使用 RPC，支持 ACP 的环境通过相应启动配置接入。OpenCode 还有自己的 [ACP 连接](https://github.com/stablyai/orca/blob/v1.4.291/src/main/opencode/acp/opencode-acp-connection.ts)。[模型目录](https://github.com/stablyai/orca/blob/v1.4.291/src/shared/agent-session/options/model-catalog/agent-model-catalog-ownership.ts)与可用操作随环境变化。
3. **跨环境接续要有明确的交接。** [上下文交接](https://github.com/stablyai/orca/blob/v1.4.291/src/main/native-chat/agent-session-wire/operations/structured-agent-session-provider-handoff.ts)与[切换提交](https://github.com/stablyai/orca/blob/v1.4.291/src/main/native-chat/agent-session-wire/operations/structured-agent-session-provider-switch-commit.ts)分开处理。该路径在 [v1.4.291 的发布开关](https://github.com/stablyai/orca/blob/v1.4.291/src/shared/agent-session/lifecycle/provider-switch/agent-session-provider-switch-release.ts)中关闭。研究时读到的[开发分支开关](https://github.com/stablyai/orca/blob/main/src/shared/agent-session/lifecycle/provider-switch/agent-session-provider-switch-release.ts)已开启。公开开发分支会变化。设计上的可行性与已发布可用性分开验证。

## Work 自己维护什么

| 场景 | 建议动作 | 保留的边界 |
| --- | --- | --- |
| 选择执行环境 | 查找登记的接入方式，核对所在宿主、账号、安装与真实能力 | 不可用时保留草稿，允许回原客户端 |
| 同一环境换模型 | 看当前上下文是否允许切换，重新核对支持的参数 | 变更费用、数据去向或授权时先明确后果 |
| 只是询问另一件事 | 按请求引用已知报告 | 不做 Harness 切换，不唤醒其他代理 |
| 指定另一位代理复核 | 新建独立的复核委托，给它待检产物、标准和必要依据 | 原执行者仍在原处。需要独立判断时不提前灌输第一位的结论 |
| 明确要求换人接手 | 先核实在途工作和写入者，再提供最小交接 | 区分提议、发送、接手确认。未确认时不声称完成交接 |
| 外部会话失效 | 用获准保存的依据重新建立上下文 | 承认缺失信息，不假装恢复了原生会话 |

### 示范交接

> 目标是验证中文输入法确认候选词时不会发送消息。请在版本 C 的脱敏样例上复现，只报告结果，不改文件。已知版本 B 通过自动测试，C 仍需复核。请返回实际测试版本、操作步骤、结果和未覆盖项。

原论文、无关对话、密钥、其他项目路径和原账户的授权都不需要随之传递。Work 维护人可见的连续记录，外部线程 ID 只在所属执行环境内解释。

## 接入顺序

先用一种真实客户端证明读、写、停、断线、复核的边界。第二种环境接入时，看哪些行为确实能共用，哪些必须作为专属能力保留。候选顺序和验证条件见[客户端选型](CLIENTS.md)。是否采用任何现成代码另行核对许可证、依赖和行为测试。

[返回 Work 总纲](../README.md)
