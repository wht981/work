# 交付模块变更演练 · #102

## 未通过的跨任务隔离探针

在独立副本把以下测试追加到 `core/src/delivery/tests.rs`，运行
`sh core/src/delivery/run_tests.sh --lib cross_task_same_target_probe`。
这是独立的缺陷复现，未纳入绿色用例数。保留期望断言。

```rust
#[test]
fn cross_task_same_target_probe() {
    let mut f = fx();
    let a = seed_delivery(&mut f, "a", "input", "C", "a");
    let ev = link(&mut f, "link", &a.delivery, "input", "C", "trial", "pass").unwrap();
    f.api.ingest_report(&mut f.db, &report("rb", "b")).unwrap();
    let b = f.api.register_delivery(&mut f.db, &access(), &f.clock, &RegisterDelivery {
        request_id: "b".into(), report_ids: vec!["rb".into()],
        artifact_version_ids: vec!["av-input-C".into()],
        recipient_id: "me".into(), criteria: "enter".into(),
        task_ids: vec!["task-2".into()], supersedes_id: None, expected_revision: None,
    }).unwrap();
    assert_eq!(a.delivery.task_ids, ["task-1"]);
    assert_eq!(b.delivery.task_ids, ["task-2"]);
    let result = decide(&mut f, "accept-b", &b.points[0], "accept", vec![ev.evidence.id], "");
    let view = &read_all(&mut f).deliveries[0];
    assert_eq!(view.delivery.id, b.delivery.id);
    assert!(view.evidence.is_empty());
    assert_eq!(view.points[0].point.state, "pending", "{result:?}");
    assert!(result.is_err());
}
```

主线 0c60eb5 实测任务 2 的证据列表为空，决定 dec-14 却引用任务 1 的 ev-6，状态为 accepted，期望 pending。
#47 允许同目标同版同标准的多次判断引用同一依据。#72 的依据池按这三项匹配，不比较关联交付或任务集合。
#102 要求保持产品行为，不在重构中决定多任务、无任务和部分重叠任务的复用范围。
已尝试向 #72、#74、0 提交 relay，均返回“找不到目标任务”。待主规划指定归属，跨任务隔离未通过。
