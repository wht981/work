# Git 计划

## 模块边界

- 稳定约束 预览冻结风险顺序，提交不得忽略已有风险。执行和回执仍由派发入口管理。
- 当前实现 [预览](preview.rs)负责生成提示。[提交](submit.rs)复查计划。修改提示顺序只需对照双占用用例。
- 演化条件 如果改文案要改写授权流程，复核风险描述与阻断条件的依赖。两端条件确实相同才合并判断。
- 入口 `domain/git_plan/submit.rs#submit_git`
- 反例 `tests/git_submit.rs#submit_git_approval_expiry_block_replay_and_unknown`

从仓库根运行 `sh core/src/materials/run_tests.sh --lib submit_git_approval_expiry_block_replay_and_unknown`。核对到期拒绝、重复请求及失联后不重发。[返回材料模块](../../README.md)
