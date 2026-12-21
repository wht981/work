# 质量检查与技术债务

先按任务的验收条件复现问题或写失败样例，记录实际命令和基线。每次修改验证目标路径、一个相邻失败路径和受影响模块。测试不得依赖真实聊天、个人档案、收费模型或可变的外部服务。涉及界面先按 [无干扰开发](QUIET.md) 静默验证键盘、输入法、窄窗口和焦点恢复。系统输入法和前台体验留给本人明确要求的预览，未测项单列。

## 仓库统一检查

```sh
git diff --cached --check
python3 -m unittest discover -s tools/git_guard -v
node --test tools/quiet/runtime.test.cjs
python3 tools/git_guard/quality.py
```

交付提交后再跑 `python3 tools/git_guard/guard.py range "$(git branch --show-current)" origin/main HEAD`。CI 使用主线版本和候选版本核对改动，在合并候选运行测试和 `quality.py --app`。若本地未更新远端引用，先核对基线。质量脚本检查已纳入 Git 的项目文档相对链接、代码块、任务记录、ADR 编号、债务与发布记录。独立原型中的 Markdown 由对应会话验收。

根目录存在 package.json 时，默认要求 package-lock.json 和 lint、typecheck、test、build 四个有效脚本。可信环境运行 `python3 tools/git_guard/quality.py --app` 将执行 npm ci 和这四项。没有根工程时明确显示未运行。其他技术栈在引入工程的同一 PR 中提供等价检查和切换依据。新增测试框架不得静默跳过已有检查。P0 的局部工程按各自 HANDOFF.md 核对。

## 变更与失败证据

| 变更 | 最少验证 |
| --- | --- |
| 缺陷修复 | 旧版可复现与新版通过的同一例子 |
| UI、数据、适配器 | 可试入口与返回点，重开和版本乱序，外部调用次数和权限拒绝，按影响选取 |
| 公共契约 | 新旧调用方、失败兼容、弃用窗口和回退，见 [决策记录](decisions/README.md) |
| 数据库 | 全新安装、旧库升级、失败恢复、恢复后读取和重复运行，见 [发布规范](RELEASE.md) |
| 规则与自动化 | 拒绝与通过两类样例，确认原检查仍生效，核对实际主线规则 |

未覆盖的环境明确标未知。越权、重复外部动作、数据损坏、旧证据冒充新版、无法恢复或必需检查失败时停止对应合入。修复问题后重跑，不能降低阈值或移除断言来换取通过。

## 技术债务

未解决但本人接受的长期缺口写入 `engineering/debt/<主题>.json`。owner 为跟进者，impact 为影响，trigger 为重查条件，exit 为退出标准，status 为 open。修复后改为 resolved 并补 evidence。每次发布和触及相关模块时检查未清项，达到触发条件就安排工作或由本人重定计划。短期未测项留在任务记录里。
