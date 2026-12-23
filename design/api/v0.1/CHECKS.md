# 离线验证记录

[入口](README.md) · [被检查的评审表](SCENARIOS.md) · 2026-12-23，P1-B #38

## 复跑

在本任务工作树根目录运行，Python 3.9+，不安装依赖，不写缓存，不启动服务。

```sh
python3 -I -B design/api/v0.1/checks/check.py
python3 -I -B design/api/v0.1/checks/check.py --sources
```

第一条只用本目录的合成条件和文档。检查器按固定情景输入演练，独立读取表格的结果与次数作比较。第二条另用 git show 只读指定对象，禁用传输和缺失对象自动下载。没有两份对象时第二条必须报错，保留“来源未核对”，不能把第一条当作替代。两条都以非零退出表示失败。

| 来源 | 固定提交及读取内容 |
| --- | --- |
| 主线与规范 | 4d0d5a32861091c644af93f1106a1320f84704c8，开工首次同步离线，后联网核实同版。共同用语、架构、后端计划、ADR 0007 |
| #9 | 9ab0a44ac8db72c582817d863c88cae1ae0a1e90，engineering/p0/D/ 下的 collab/chat.js、collab/registry.json、COMPOSER-API.md |
| #13 | aee9452f84f7c0d8e9968096660c258853b4c0bc，contracts/API.md、core/src/execution.rs、core/src/boundary.rs |

协作记录 `9-13-ui-contract-pilot` 第 2 版仅确认协作方法和模拟语义。`9-13-composer-capabilities` 第 3 版同意延期评估。另人工阅读 #9 的 collab/chat.check.cjs、workspace/composer-demo.js 和 workspace/check-scenarios.cjs。已登记 `38-9-same-chat-route` 作为非阻塞建议，跨对话返回不能覆盖同一对话反复切换环境的验证。

## 如何解释结果

- Python 3.9.6。十个 ID 各出现一次，逐行得到[表中](SCENARIOS.md)的发 / 查与结果。13 个表格变异均被拒绝，包括漏项、重复、替换、空禁止项、未发误计、撤权仍查、过期仍查、少查、重发、误标完成、依据错配、虚构接口、虚构实接。
- 同一 W 的 A → B → A 独立探针通过。拒绝旧序号、另一环境、无权和到期目录。错环境、错尝试、错版本或空回执不生效。匹配的迟到回执重复到达只更新 M1，M2、草稿与反向选区不变。这是 #38 的合成补充，不改变 #9 的十个 ID。
- 固定来源检查比对 #9 的 ID、替身、次数、结果、测试指针和登记范围，核对 #13 四命令及模拟函数、测试名。它不执行其他分支的代码，不能把测试名存在解读为测试通过。表中自然语言的准确性仍需人工评审。
- 合成演练没有真实外部调用。未测 UI、跨进程持久化、真实目录、写权隔离、审批、厂商回执或实际计费。无真实二进制、账户、端到端联调或验收结论。未修改正式契约。
