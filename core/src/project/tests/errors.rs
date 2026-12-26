use super::super::Failure;

#[test]
fn failure_candidate_canonical_mapping() {
    // 项目域 conflict 指旧修订，reused 指同号换参，与 chat 域语义互换。
    assert_eq!(
        Failure::Conflict("x".to_string()).canonical(),
        Some(handoff::api::code::REVISION_MISMATCH)
    );
    assert_eq!(
        Failure::Reused("x".to_string()).canonical(),
        Some(handoff::api::code::REQUEST_MISMATCH)
    );
    assert_eq!(
        Failure::Ambiguous(vec![]).canonical(),
        Some(handoff::api::code::TARGET_MISMATCH)
    );
    assert_eq!(
        Failure::Cycle("x".to_string()).canonical(),
        Some(handoff::api::code::INVALID)
    );
    assert_eq!(
        Failure::Unsupported("x".to_string()).canonical(),
        Some(handoff::api::code::CAPABILITY_MISSING)
    );
    assert_eq!(
        Failure::Unavailable("x".to_string()).canonical(),
        Some(handoff::api::code::TEMPORARILY_UNAVAILABLE)
    );
    assert_eq!(
        Failure::Denied.canonical(),
        Some(handoff::api::code::NOT_PERMITTED)
    );
    // waiting 类不是线上错误码。
    assert_eq!(Failure::Basis("x".to_string()).canonical(), None);
    assert_eq!(Failure::Paused.canonical(), None);
    assert_eq!(Failure::Blocked("x".to_string()).canonical(), None);
    assert!(Failure::Basis("x".to_string())
        .api_error("ChangeTask")
        .is_none());
    let error = Failure::Conflict("旧修订".to_string())
        .api_error("SetTaskLink")
        .unwrap();
    assert_eq!(error.code, handoff::api::code::REVISION_MISMATCH);
    assert!(!error.allowed.is_empty());
}
