# P1 公共 API 详细设计与跨领域检查

[开发计划](DELIVERY.md) · [阶段索引](STAGES.md) · [Epic #40](https://github.com/wht981/work/issues/40) · [总体稿 #38](https://github.com/wht981/work/issues/38) · [后端职责](BACKEND-PLAN.md)

## 设计交付状态

主线 `6f4c1ce` 已收录 #38、#41–#48 的候选设计和离线检查，现待本人验收。下列分工保留供复核，不重新领取。后续开发按[实现计划](API-IMPLEMENTATION.md)和 [#62](https://github.com/wht981/work/issues/62) 进行。

## 从一份候选设计并行起草

2026-12-23 本人授权同时开展八项详细设计。P1-B 保留总体稿和普通会话十情景。八项设计是独立工单，互相引用，不互设开工阻塞。与 P1-A 的本地交接分别验收，不改变 P2 的启动条件。只做设计和合成验证，不改正式契约、产品、真实账户、外部执行或其他领域文件。

| 分工 | 负责问题 | #38 模块 | 目录名 | 主要对照方 |
| --- | --- | --- | --- | --- |
| P1-C [#41](https://github.com/wht981/work/issues/41) | 对话与消息 | 04、05 | `chat` | D、E、J |
| P1-D [#42](https://github.com/wht981/work/issues/42) | Harness 与 Session | 08 | `harness` | C、E、H |
| P1-E [#43](https://github.com/wht981/work/issues/43) | 执行、授权与回执 | 09、10 | `execution` | C、D、G、I |
| P1-F [#44](https://github.com/wht981/work/issues/44) | 项目、任务与关联 | 01、02、07 | `project` | C、G、H、I |
| P1-G [#45](https://github.com/wht981/work/issues/45) | Bot、Director 与跨环境协作 | 03、13 | `coordination` | D、E、F、I |
| P1-H [#46](https://github.com/wht981/work/issues/46) | 材料、工作位置与 Git | 06、15 | `files` | D、E、F |
| P1-I [#47](https://github.com/wht981/work/issues/47) | 交付、证据与验收 | 11、12 | `delivery` | E、F、J |
| P1-J [#48](https://github.com/wht981/work/issues/48) | 查询、事件与状态同步 | 14 | `events` | C 至 I |

从已合入本计划的同一 main 创建 `research/编号-api-目录名`。例如 `research/41-api-chat` 只写 `design/api/domains/chat/` 和专属 JSON。按[归属规则](OWNERSHIP.md)用 `git work lifecycle start` 领取，省略 scope 使用固定目录。主线之外的来源只读，不合并别人的分支。先核对本机版本。

```sh
git show 9560bc3a2153ad7e4fac63c71bcbd9bc844d69b0:design/api/v0.1/README.md
git show 9560bc3a2153ad7e4fac63c71bcbd9bc844d69b0:design/api/v0.1/CATALOG.md
git work api --peers
```

缺少 Git 对象就标明来源未核，继续独立部分。#38 在本机变化时重新对照，不能只换版本号。正式采纳新基线由汇总方核对变更和受影响领域，协调同一次兼容更新。未获准前保留原提案。保留内容和未知执行接管条件仍待本人决定。

## 每个领域交付什么

1. 以 `README.md` 给出可追踪到人操作的入口。逐项定义对象、字段类型和约束、调用输入输出、错误、事件、权限、状态变化、并发与幂等、兼容和恢复。候选、已确认语义、已实现及真实验证分开，附版本和缺口。
2. 写可离线复跑的成功与失败样例，标明预期副作用、调用次数、回到原处的状态。普通会话对照 #9 的十个情景，跨环境增加原工具等待、回传断线、规则重放的连续演练，验证不补送、不新增分析 Run。
3. 把供其他领域依赖的对象、事件与操作，以及消费方实际需要的字段写在 `contract.json`。清单是供自动比较的设计摘要，不能作为运行时类型、命令名或授权依据。禁止借其他领域的名义定义类型。
4. 提交前运行下方检查和本域用例。跨域差异用 [relay](COLLABORATION.md) 记录双方版本、复现和预期，由主责方修正，提出方复验。共同语义争议提交汇总，未获决定时禁止将提案写成已确认。未到齐时可交付独立草案。

## 清单格式

以对话为例。下例仅演示字段和跨域预期，不确定正式业务名称或字段。

```json
{
  "domain": "chat",
  "issue": 41,
  "modules": [4, 5],
  "baseline": "9560bc3a2153ad7e4fac63c71bcbd9bc844d69b0",
  "exports": {
    "Chat": {"kind": "object", "fields": {"id": "id"}},
    "Message": {"kind": "object", "fields": {"id": "id", "chatId": "id"}},
    "MessageSaved": {"kind": "event", "fields": {"messageId": "id"}},
    "SaveMessage": {"kind": "action", "fields": {"chatId": "id", "text": "string"}, "effect": "write", "permission": "write"}
  },
  "imports": {
    "execution": {"Run": {"kind": "object", "fields": {"id": "id"}}}
  },
  "requires": []
}
```

- 目录、工单和模块按表逐一绑定，模块填升序整数。核心对象名依 C 至 J 顺序为 `Chat, Message`、`Harness, Session`、`Run, Receipt`、`Project, Task`、`Bot`、`Material`、`Delivery, Decision`、`Cursor`。每域还需至少一个公开操作、一个事件、一项外域引用。事件归产生业务事实的领域，J 管传递和查询。对象、事件和操作名全域唯一，标识符为英文字母开头的字母、数字和下划线，最长 80 字符。
- `fields` 是非空字段表，基础类型为 id、string、integer、number、boolean、timestamp、bytes，数组后缀 []，可选后缀 ?，例如 `id[]?`。嵌套关系以标识引用，目标对象另列。可附非空 `states` 字典，键为状态名、值为约定的含义字符串。消费方只列使用的子集，名称、类型、状态含义逐字核对。
- 操作的 effect / permission 只允许 read / read、write / write、query / external_read、dispatch / execute、disclose / disclose、approve / approve。它们分别表示本地读、本地写、外部只读、外部执行、披露、审批。复合动作分步声明，每步独立授权，正文明确主体、版本、有效期、撤回和拒绝条件。
- `imports` 按提供方目录名和原始符号名列出需求，格式同 exports。双向引用合法。仅当一方必须依赖另一方才能执行时才将其列入 `requires`，它必须是 imports 的无重复子集，硬依赖不得成环。这与 GitHub 的开工阻塞分开。

## 何时可以定稿

```sh
git work api
git work api --peers
git work api --peers --complete
```

普通检查读取当前工作树。提交读取暂存快照，finish 自动对照本机各域已提交的声明，推送和 CI 检查交付版本，quality 检查合并候选。缺席的提供方显示待对照。只有双方到齐，才可确认引用是否存在、字段等声明是否一致。CI 无法读取本机其他未推送分支。遇到冲突可先提交本域修订，再由双方对照新版本执行 finish。

加 `--peers` 仅从本克隆其他领域的指定分支补入当前目录缺少的声明，显示来源 SHA，不执行对方代码。汇总方在干净的 main 运行第三条命令，八域缺一、版本过时或声明冲突均不能通过。确认所列版本与送审提交一致，再评审实际案例、真实权限和未写入清单的语义。静态检查不证明行为正确。

八域同时工作。验收先走 C/D/E 的发送及失联，再看 F/G 的组织和协调、H/I 的来源与交付，最后用 J 对照跨入口一致性。P1-B 单独验收，#13 的本地路径和 #25 的延期保持原条件。正式接入另获批准后由集成方按 ADR、兼容策略及新旧版本用例落地。
