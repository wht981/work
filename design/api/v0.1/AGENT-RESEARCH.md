# Work 需要哪一种 Agent

2026-12-23 · #38 · P1 调研，供[公共 API 总体设计](README.md)评审。以下建议未改变[共同用语](../../CONTEXT.md)、[对象关系](OBJECTS.md)或正式接口。依据公开源码、产品文档和论文，未读取用户会话、连接账户、启动客户端或调用模型做实验。

**建议让用户打开 Chat 就能工作。** 运行时可以选择接入环境、模型，以及该环境实际提供的角色。需要重复使用一套工作方法时再保存配置。只有要把后续任务、消息和记忆持续交给同一个对象时，才需要跨 Chat 的参与者身份。

## 用 #38 区分三种“还是原来那个”

| 用户说的话 | Work 要找什么 | 找到后能保证什么 |
| --- | --- | --- |
| “接着上次讨论的 API 往下做” | 原对话，能恢复的原生 Session，或明确选中的交接材料 | 说明续接了哪段历史、哪些信息可供本轮使用。只找到标题时仍要消歧 |
| “再按 API 设计师的方式做一遍” | 角色配置及版本，如先画对象关系、再查反例、输出待决问题 | 复用方法。可以换项目、另开 Chat，无需带入旧对话 |
| “以后涉及 API 的工单都交给它，换 Chat 也能找到它” | 稳定的参与者标识、委托记录、授权范围及可用的记忆来源 | 能查到同一受托方。读取记忆、继承上下文和继续未完成的运行各有条件 |

举例说，新 Chat 只拿到 #38 和设计文件，就能从产物继续。只在旧 Chat 说过、没写入交接材料的决定不能声称已知。若旧请求回执未到，仍按原请求和尝试查证，重选同名角色不会让它变成一次新的安全提交。参见[普通会话候选](CHAT.md)。

## Orca 如何分层

### 普通 Chat 直接接入执行环境

- Orca 把 Codex、OpenCode 等叫作 Agent。在 Work 的词汇里，这一层更接近 Harness。Orca 为 Codex 注册专用适配器，为 OpenCode 接入 ACP。用户无须先建个人角色。[1.4.291 注册表](https://github.com/stablyai/orca/blob/v1.4.291/src/main/runtime/agent-session/installation/structured-agent-runtime-registrations.ts) · [1.4.320 注册表](https://github.com/stablyai/orca/blob/v1.4.320/src/main/runtime/agent-session/installation/structured-agent-runtime-registrations.ts) · [启动与界面选择](https://github.com/stablyai/orca/blob/v1.4.320/docs/site/content/docs/agents/native-chat.mdx#L8-L18)
- 对普通结构化聊天，Chat 是用户看到并操作对话的入口。Orca 的 `AgentSessionRecord` 保存自己的 `sessionId`、标题、当前执行环境、选项、权限模式和原生会话引用链。引用包含执行端、协议、原生对话 ID 和可选恢复位置。一个执行环境可服务许多 Chat，一条记录在一个时点有一个当前执行环境，历史上可能用过多个。不能把标签页、Orca 的记录和厂商的原生 ID 规定成永久一一对应。[记录](https://github.com/stablyai/orca/blob/v1.4.320/src/shared/agent-session/lifecycle/agent-session-record.ts#L125-L178) · [原生引用](https://github.com/stablyai/orca/blob/v1.4.320/src/shared/agent-session/lifecycle/provider-handles/agent-session-provider-handle.ts#L20-L51)
- 还要区分终端转录视图和结构化 Chat。从回复处分叉会开新 Chat。对支持的 CLI 会话选择 Resume in New Chat 会复制对话，原件保留。[Chat UI](https://github.com/stablyai/orca/blob/v1.4.320/docs/site/content/docs/agents/native-chat.mdx#L48-L74)

**同一个 Chat 换执行环境。** 本机版本号为 1.4.291，该标签普通 Chat 的切换开关[关闭](https://github.com/stablyai/orca/blob/v1.4.291/src/shared/agent-session/lifecycle/provider-switch/agent-session-provider-switch-release.ts)。对照的公开版 1.4.320 [开启](https://github.com/stablyai/orca/blob/v1.4.320/src/shared/agent-session/lifecycle/provider-switch/agent-session-provider-switch-release.ts)。以下是后者在支持切换且允许切换时的代码路径，未在本机实测。

1. Codex 切到 OpenCode，Orca 记录继续存在。新环境首个普通回合可以收到有长度上限的历史摘录，不会拿着 Codex 的原生线程 ID 继续执行。[交接摘录](https://github.com/stablyai/orca/blob/v1.4.320/src/main/native-chat/agent-session-wire/operations/structured-agent-session-provider-handoff.ts#L255-L325)
2. 若还没向 OpenCode 发送就切回，之前的引用可用、新链为空、账户符合且上下文边界未变，可恢复原链。若已经在 OpenCode 形成新链，切回重建上下文。不能仅凭屏幕历史推断恢复了原生线程。[切回条件和提交逻辑](https://github.com/stablyai/orca/blob/v1.4.320/src/main/runtime/agent-session/records/agent-session-record-provider-switch.ts#L50-L150)

### Bot 把长期身份放在执行环境之上

1.4.291 的[项目说明](https://github.com/stablyai/orca/blob/v1.4.291/README.md#L217-L221)已经提到 Bot 的定时触发、`SOUL.md` 和 `MEMORY.md`。下述具体交互按 1.4.320 的 [Bots 指南](https://github.com/stablyai/orca/blob/v1.4.320/docs/site/content/docs/bots/index.mdx#L11-L62)和[安全说明](https://github.com/stablyai/orca/blob/v1.4.320/docs/site/content/docs/bots/security.mdx#L13-L54)核对。

- 两版的 Bot 记录都把自身的 `id`、显示名、工作区、`agent` 和主 Chat 的 `chatSessionId` 分开。最后一项在首次打开前可以为空，所以 Bot 创建时就能有身份，主 Chat 对它是零或一条。1.4.320 还单列 `chatAgent` 记录主 Chat 的归属，代码明确区分普通聊天内的 Harness 切换与 Bot 配置变更。[1.4.291 BotSchema](https://github.com/stablyai/orca/blob/v1.4.291/src/shared/bots/bot-record-schemas.ts#L149-L206) · [1.4.320 BotSchema](https://github.com/stablyai/orca/blob/v1.4.320/src/shared/bots/bot-record-schemas.ts#L153-L247)
- 创建 Bot 时，可以取名字、设用途、选运行机器，再选 Agent、模型和推理选项。身份说明和记忆在 Bot 文件夹，对话历史另存。共用记忆不意味着把所有 Chat 的全文放入每次请求。
- 除主 Chat 外，一个 Bot 可以有多条其他 Chat。在 Home Chat 确认更换 Agent 后，原 Bot 的记忆和工作项保留，新选择成为自动化和新 Chat 的默认值。其他既有 Chat 仍用各自原来的 Agent。这是区分“谁负责”和“这次用什么执行”的直接例子。
- [群聊和外部消息](https://github.com/stablyai/orca/blob/v1.4.320/docs/site/content/docs/bots/index.mdx#L80-L115)还允许多个 Bot 参与同一群，外部对话可在 Bot 名下各自开 Chat。所属关系和参与关系要分开计算。普通 Chat 里也能提及 Bot。

## 其他产品让用户切换什么

| 产品 | 用户可以做什么 | 对上下文和能力的影响 |
| --- | --- | --- |
| [Codex 子 Agent](https://learn.chatgpt.com/docs/agent-configuration/subagents) · [App Server](https://learn.chatgpt.com/docs/app-server) | 日常可以在对话中选模型。也可以委托专门的子 Agent，本地可为其配置模型、指令等 | 新建、按 ID 恢复、从历史分叉是分开的操作。看到模型选择器无法判定是否使用了子 Agent，更不能推断存在跨 Chat 的个人身份 |
| [OpenCode](https://opencode.ai/docs/agents/) | 同一 Session 能切换主 Agent，例如 Plan 和 Build。按 ID 选主 Agent 不改变独立保存的模型 | Plan 不编辑普通项目文件，仍可能写计划文件，命令受权限控制。子 Agent 则从新的子 Session 开始，使用自己的权限，向上回报 |
| [VS Code](https://code.visualstudio.com/docs/agent-customization/custom-agents#_handoffs) | 先选 Harness，再在下拉菜单选自定义 Agent。可以配置指令、工具和可选模型 | 交接可在同一 Chat 保留历史，从规划切到实施。Agent Host 的这项交接仍为实验功能，默认关闭，需启用并确认 |
| [Claude Code](https://code.claude.com/docs/en/sub-agents#enable-persistent-memory) | 子 Agent 可限制工具、预装 Skills，另选持久记忆范围 | 独立上下文，可按用户、项目或本机项目保存记忆。关闭自动记忆时，子 Agent 的记忆配置不生效 |
| [OpenClaw](https://docs.openclaw.ai/concepts/multi-agent) | 配置长期 `agentId`，按来信来源将消息交给不同 Agent | 默认有各自的工作区、配置和会话存储，适合长期分流。一个身份可对应多条 Session |

同一词在不同层出现。Orca 选择 OpenCode，和进入 OpenCode 后选择 Plan，在公共 API 中应能分别表达。OpenCode 自身能选角色，也不保证 Orca 的适配器把这个控制项提供给用户。实际能否选择应逐版本探测。

## 角色配置是否值得做

有两项实证可以限定预期。它们的任务和指标不同，不能直接比较效果。

- [EMNLP 2024 Findings](https://aclanthology.org/2024.findings-emnlp.888/) 在四个模型家族、162 个角色和 2,410 道事实题上，未观察到仅加角色描述带来稳定的整体准确率提升。它没测代码审查、权限控制或长期协作。
- [SkillsBench v4](https://arxiv.org/abs/2602.12670v4) 在 87 项任务、18 种模型与执行环境组合中，加入人工整理的 Skills 后平均通过率从 33.9% 升至 50.5%。这是可复用的专业步骤和资料的证据，无法单独证明角色选择器、长期身份或自动记忆的收益。

对 #38，“你是资深 API 设计师”只给了一个角色描述。“逐项检查十个情景，检查未知回执时有没有重复提交，输出失败证据”给出了可以复用的工作方法。“只允许读指定版本，禁止写入”还需要执行环境实际限制。Skills 可提供方法，MCP 可接入工具和资料，两者都不能单独证明身份或授权。[Claude Code 的工具和 Skills 配置](https://code.claude.com/docs/en/sub-agents) · [Orca 的执行约束与文字指令](https://github.com/stablyai/orca/blob/v1.4.320/docs/site/content/docs/bots/security.mdx#L46-L68)

### 给 Work 的建议，待本人评审

| 能力 | 建议位置 | 何时需要 |
| --- | --- | --- |
| 选择执行环境和模型，核对可用原生角色，记录实际生效的选择与权限、原生会话引用、运行和回执 | 04 对话、08 环境、09 授权、10 运行的基础语义。角色选项允许缺省、不支持或未知 | 普通 Chat 即可用。若用户要求只读而执行端无法保证，先阻止该次执行并说明原因。配置名不可代替授权 |
| 保存“API 设计”“只读复核”等常用配置，组合指令、Skills、工具需求和交付格式 | 可选预设或插件，引用版本，执行前仍由核心核验。更换预设只影响后续选择 | 相同工作方法频繁重用时。插件不能自行扩权、接管旧回执或穿透记忆范围 |
| 长期受托者、团队成员、消息路由及可审计的跨 Chat 记忆 | 03 参与者与 07 委托保留身份概念。若引入长期 Bot，归属、访问、撤销、删除和未完成工作交接要由核心保证 | 需要点名长期负责、按身份分派或维护独立知识时。普通 Chat 无须预建它 |

**建议先验证工作方法的价值。** 用同一批脱敏 API 案例，固定模型、版本、上下文、权限及预算。分别比较普通提问、只加角色名称、提供具体检查步骤、用预设加载完全相同的步骤。对照预埋的漏项和重复提交风险，记录命中、误报、人工补充次数及成本。第三、四组重点比较使用预设能省多少操作。另做权限反例，验证受限配置确实无法写入。只有反复出现跨 Chat 寻找同一受托者、恢复约定或隔离记忆的需求，再单测长期身份的价值。本次未运行这些试验。
