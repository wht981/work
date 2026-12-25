use super::*;
use serde::de::DeserializeOwned;
use serde_json::json;
use std::fmt::Debug;

fn map_design_type(spec: &str) -> String {
    if let Some(inner) = spec.strip_suffix('?') {
        return format!("Option<{}>", map_design_type(inner));
    }
    if let Some(inner) = spec.strip_suffix("[]") {
        return format!("Vec<{}>", map_design_type(inner));
    }
    match spec {
        "id" | "string" | "timestamp" => "String".to_string(),
        "integer" => "i64".to_string(),
        "boolean" => "bool".to_string(),
        "number" => "f64".to_string(),
        other => panic!("unmapped design type {other}"),
    }
}

#[test]
fn descriptor_matches_checked_in_schema() {
    let published: Value =
        serde_json::from_str(include_str!("../../api.v0.1.schema.json")).unwrap();
    assert_eq!(descriptor(), published, "stale api.v0.1.schema.json");
}

#[test]
fn descriptor_mirrors_reviewed_domain_candidates() {
    let actual = descriptor();
    for domain in [
        "project",
        "chat",
        "harness",
        "execution",
        "coordination",
        "files",
        "delivery",
        "events",
    ] {
        let design: Value = serde_json::from_str(match domain {
            "project" => include_str!("../../../design/api/domains/project/contract.json"),
            "chat" => include_str!("../../../design/api/domains/chat/contract.json"),
            "harness" => include_str!("../../../design/api/domains/harness/contract.json"),
            "execution" => include_str!("../../../design/api/domains/execution/contract.json"),
            "coordination" => {
                include_str!("../../../design/api/domains/coordination/contract.json")
            }
            "files" => include_str!("../../../design/api/domains/files/contract.json"),
            "delivery" => include_str!("../../../design/api/domains/delivery/contract.json"),
            _ => include_str!("../../../design/api/domains/events/contract.json"),
        })
        .unwrap();
        let manifest = &actual["domains"][domain];
        for (name, export) in design["exports"].as_object().unwrap() {
            let kind = export["kind"].as_str().unwrap();
            let group = match kind {
                "object" => "objects",
                "event" => "events",
                "action" => "actions",
                other => panic!("unknown kind {other}"),
            };
            let entry = &manifest[group][name];
            assert!(entry.is_object(), "{domain}.{name} missing from descriptor");
            let mut fields = serde_json::Map::new();
            for (field, spec) in export["fields"].as_object().unwrap() {
                fields.insert(
                    field.clone(),
                    Value::from(map_design_type(spec.as_str().unwrap())),
                );
            }
            assert_eq!(
                entry["fields"],
                Value::Object(fields),
                "{domain}.{name} fields"
            );
            let states = export.get("states").cloned().unwrap_or_else(|| json!({}));
            if kind == "action" {
                assert_eq!(entry["effect"], export["effect"], "{domain}.{name} effect");
                assert_eq!(
                    entry["permission"], export["permission"],
                    "{domain}.{name} permission"
                );
            } else {
                assert_eq!(entry["states"], states, "{domain}.{name} states");
            }
        }
        for (group, kind) in [
            ("objects", "object"),
            ("events", "event"),
            ("actions", "action"),
        ] {
            let declared: std::collections::BTreeSet<_> = design["exports"]
                .as_object()
                .unwrap()
                .iter()
                .filter(|(_, e)| e["kind"].as_str().unwrap() == kind)
                .map(|(n, _)| n.clone())
                .collect();
            let mirrored: std::collections::BTreeSet<_> = manifest[group]
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect();
            assert_eq!(
                declared, mirrored,
                "{domain}.{group} drifted from the reviewed candidate"
            );
        }
    }
}

fn round_trip<T>(name: &str, value: &Value)
where
    T: DeserializeOwned + serde::Serialize + Debug,
{
    let decoded: T =
        serde_json::from_value(value.clone()).unwrap_or_else(|e| panic!("{name} decode: {e}"));
    let back = serde_json::to_value(&decoded).unwrap();
    assert_eq!(&back, value, "{name} round trip");
}

#[test]
fn new_v0_1_samples_round_trip() {
    let samples: Value = serde_json::from_str(include_str!("../../api.sample.v0.1.json")).unwrap();
    let samples = samples.as_object().unwrap();
    let mut covered = 0;
    macro_rules! cases {
        ($($name:literal => $ty:ty;)*) => {$(
            round_trip::<$ty>($name, &samples[$name]);
            covered += 1;
        )*};
    }
    cases! {
        "User" => coordination::User;
        "Team" => coordination::Team;
        "Participation" => coordination::Participation;
        "Bot" => coordination::Bot;
        "BotConfig" => coordination::BotConfig;
        "BotMemory" => coordination::BotMemory;
        "Director" => coordination::Director;
        "CoordinationProposal" => coordination::CoordinationProposal;
        "CoordinationStep" => coordination::CoordinationStep;
        "DirectorInvitation" => coordination::DirectorInvitation;
        "Chat" => chat::Chat;
        "Message" => chat::Message;
        "ChatTarget" => chat::ChatTarget;
        "Draft" => chat::Draft;
        "Checkpoint" => chat::Checkpoint;
        "Harness" => harness::Harness;
        "Session" => harness::Session;
        "HarnessCapabilities" => harness::HarnessCapabilities;
        "SessionRoute" => harness::SessionRoute;
        "Run" => execution::Run;
        "Receipt" => execution::Receipt;
        "ExecutionScope" => execution::ExecutionScope;
        "ExecutionGrant" => execution::ExecutionGrant;
        "RunApproval" => execution::RunApproval;
        "RunStop" => execution::RunStop;
        "ToolReturn" => execution::ToolReturn;
        "Project" => project::Project;
        "ProjectLink" => project::ProjectLink;
        "Goal" => project::Goal;
        "Task" => project::Task;
        "TaskDependency" => project::TaskDependency;
        "TaskLink" => project::TaskLink;
        "Source" => files::Source;
        "Material" => files::Material;
        "MaterialVersion" => files::MaterialVersion;
        "Reference" => files::Reference;
        "WorkLocation" => files::WorkLocation;
        "Repository" => files::Repository;
        "Worktree" => files::Worktree;
        "Branch" => files::Branch;
        "Commit" => files::Commit;
        "GitPlan" => files::GitPlan;
        "Artifact" => delivery::Artifact;
        "ArtifactVersion" => delivery::ArtifactVersion;
        "Report" => delivery::Report;
        "Delivery" => delivery::Delivery;
        "Evidence" => delivery::Evidence;
        "DecisionPoint" => delivery::DecisionPoint;
        "Decision" => delivery::Decision;
        "Cursor" => events::Cursor;
        "ViewQuery" => events::ViewQuery;
        "ViewRow" => events::ViewRow;
        "ViewPage" => events::ViewPage;
        "ViewSubscription" => events::ViewSubscription;
        "ViewBatch" => events::ViewBatch;
        "ViewChanged" => events::ViewChanged;
        "ProjectChanged" => project::ProjectChanged;
        "MessageSaved" => chat::MessageSaved;
        "HarnessCapabilitiesChanged" => harness::HarnessCapabilitiesChanged;
        "RunChanged" => execution::RunChanged;
        "ParticipantChanged" => coordination::ParticipantChanged;
        "SourceChanged" => files::SourceChanged;
        "DeliveryChanged" => delivery::DeliveryChanged;
    }
    assert_eq!(covered, samples.len(), "every sample is exercised");
}

fn hello(required: &[&str], optional: &[&str]) -> ApiHello {
    ApiHello {
        client: "synthetic-client".to_string(),
        versions: vec!["0.1".to_string()],
        required: required.iter().map(|s| s.to_string()).collect(),
        optional: optional.iter().map(|s| s.to_string()).collect(),
    }
}

#[test]
fn negotiation_accepts_full_overlap() {
    let welcome = negotiate(
        &hello(&["chat.read", "chat.write"], &["events.read"]),
        &supported_all(),
    );
    assert_eq!(welcome.verdict, VERDICT_ACCEPTED);
    assert_eq!(welcome.protocol.as_deref(), Some(API_VERSION));
    assert!(welcome.refused.is_empty());
    assert!(welcome.granted.contains(&"chat.read".to_string()));
    assert!(welcome.granted.contains(&"events.read".to_string()));
}

#[test]
fn negotiation_rejects_version_mismatch() {
    let mut request = hello(&["chat.read"], &[]);
    request.versions = vec!["0.0".to_string(), "9.9".to_string()];
    let welcome = negotiate(&request, &supported_all());
    assert_eq!(welcome.verdict, VERDICT_REJECTED);
    assert_eq!(welcome.protocol, None);
    assert_eq!(welcome.refused[0].code, code::UNSUPPORTED_VERSION);
}

#[test]
fn negotiation_rejects_unknown_required_capability() {
    let welcome = negotiate(&hello(&["chat.read", "time.travel"], &[]), &supported_all());
    assert_eq!(welcome.verdict, VERDICT_REJECTED);
    assert_eq!(welcome.refused[0].capability, "time.travel");
    assert_eq!(welcome.refused[0].code, code::CAPABILITY_MISSING);
}

#[test]
fn negotiation_rejects_missing_required_read() {
    let supported: Vec<String> = supported_all()
        .into_iter()
        .filter(|c| c != "chat.read")
        .collect();
    let welcome = negotiate(&hello(&["chat.read", "chat.write"], &[]), &supported);
    assert_eq!(welcome.verdict, VERDICT_REJECTED);
}

#[test]
fn negotiation_downgrades_to_read_only_without_writes() {
    let supported: Vec<String> = supported_all()
        .into_iter()
        .filter(|c| c != "execution.execute" && c != "execution.disclose")
        .collect();
    let request = hello(
        &["execution.read", "execution.execute"],
        &["execution.disclose"],
    );
    let welcome = negotiate(&request, &supported);
    assert_eq!(welcome.verdict, VERDICT_READ_ONLY);
    assert_eq!(welcome.refused.len(), 1);
    assert_eq!(welcome.refused[0].capability, "execution.execute");
    assert!(welcome.granted.contains(&"execution.read".to_string()));
    assert!(!welcome.granted.contains(&"execution.disclose".to_string()));
}

#[test]
fn negotiation_ignores_unknown_optional_capability() {
    let welcome = negotiate(
        &hello(&["chat.read"], &["unknown.optional"]),
        &supported_all(),
    );
    assert_eq!(welcome.verdict, VERDICT_ACCEPTED);
    assert!(!welcome.granted.contains(&"unknown.optional".to_string()));
}

fn accepted_welcome() -> ApiWelcome {
    negotiate(
        &hello(&["execution.read", "execution.execute"], &[]),
        &supported_all(),
    )
}

#[test]
fn check_action_accepts_valid_dispatch() {
    let grant = check_action(
        &accepted_welcome(),
        "SubmitRun",
        &json!({"requestId": "K1", "expectedRevision": 3, "scopeId": "scope-1"}),
    )
    .unwrap();
    assert_eq!(grant.domain, "execution");
    assert_eq!(grant.effect, "dispatch");
    assert_eq!(grant.capability, "execution.execute");
}

#[test]
fn check_action_rejects_missing_target() {
    let error = check_action(
        &accepted_welcome(),
        "SubmitRun",
        &json!({"requestId": "K1", "expectedRevision": 3}),
    )
    .unwrap_err();
    assert_eq!(error.code, code::TARGET_MISSING);
}

#[test]
fn check_action_rejects_mistyped_target() {
    let error = check_action(
        &accepted_welcome(),
        "SubmitRun",
        &json!({"requestId": "K1", "expectedRevision": 3, "scopeId": 42}),
    )
    .unwrap_err();
    assert_eq!(error.code, code::TARGET_MISMATCH);
}

#[test]
fn check_action_rejects_unknown_action_and_field() {
    let error = check_action(&accepted_welcome(), "LaunchMissiles", &json!({})).unwrap_err();
    assert_eq!(error.code, code::ACTION_UNKNOWN);
    let error = check_action(
        &accepted_welcome(),
        "SubmitRun",
        &json!({"requestId": "K1", "expectedRevision": 3, "scopeId": "s", "grant": true}),
    )
    .unwrap_err();
    assert_eq!(error.code, code::INVALID);
}

#[test]
fn check_action_enforces_negotiation() {
    let mut request = hello(&["execution.read"], &[]);
    let welcome = negotiate(&request, &supported_all());
    let error = check_action(
        &welcome,
        "SubmitRun",
        &json!({"requestId": "K1", "expectedRevision": 3, "scopeId": "s"}),
    )
    .unwrap_err();
    assert_eq!(error.code, code::CAPABILITY_MISSING);

    let supported: Vec<String> = supported_all()
        .into_iter()
        .filter(|c| c != "execution.execute")
        .collect();
    request.required.push("execution.execute".to_string());
    let degraded = negotiate(&request, &supported);
    assert_eq!(degraded.verdict, VERDICT_READ_ONLY);
    let error = check_action(
        &degraded,
        "SubmitRun",
        &json!({"requestId": "K1", "expectedRevision": 3, "scopeId": "s"}),
    )
    .unwrap_err();
    assert_eq!(error.code, code::READ_ONLY);

    let rejected = negotiate(&hello(&["no.such"], &[]), &supported_all());
    let error = check_action(&rejected, "ReadRun", &json!({})).unwrap_err();
    assert_eq!(error.code, code::NOT_PERMITTED);
}

#[test]
fn api_error_codes_do_not_reuse_internal_judgement_names() {
    let forbidden = [
        "denied", "conflict", "revoked", "expired", "stale", "busy", "notsent", "unknown",
        "accepted",
    ];
    let catalog = descriptor();
    for entry in catalog["errors"].as_array().unwrap() {
        let code = entry["code"].as_str().unwrap();
        let normalized: String = code.chars().filter(|c| *c != '_').collect();
        for name in forbidden {
            assert_ne!(
                normalized, name,
                "code {code} reuses internal judgement name"
            );
        }
        assert!(
            entry["allowed"].as_array().unwrap().len() >= 2,
            "code {code} lacks allowed actions"
        );
    }
}

#[test]
fn error_model_serializes_with_scope_and_allowed_actions() {
    let error = ApiError::new(
        code::TARGET_MISSING,
        "缺少 chatId。",
        Some("SaveMessage".into()),
        &["明确目标后重新提交"],
    );
    let wire = serde_json::to_value(&error).unwrap();
    assert_eq!(wire["code"], "target_missing");
    assert_eq!(wire["scope"], "SaveMessage");
    let back: ApiError = serde_json::from_value(wire).unwrap();
    assert_eq!(back, error);
}

use std::collections::BTreeSet;

#[test]
fn error_mapping_covers_every_canonical_code() {
    let descriptor = descriptor();
    let catalog: BTreeSet<&str> = descriptor["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["code"].as_str().unwrap())
        .collect();
    let mapped: BTreeSet<&str> = descriptor["errorMapping"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["code"].as_str().unwrap())
        .collect();
    assert_eq!(catalog, mapped, "every canonical code needs a mapping row");
}

#[test]
fn error_mapping_preserves_frozen_v1_strings() {
    let compat: Value = serde_json::from_str(include_str!("../../compat/v1.json")).unwrap();
    let mut frozen = BTreeSet::new();
    for command in compat["commands"].as_object().unwrap().values() {
        for error in command["errors"].as_array().unwrap() {
            frozen.insert(error.as_str().unwrap().to_string());
        }
    }
    let mapping = &descriptor()["errorMapping"];
    let mut listed = BTreeSet::new();
    for string in mapping["v1Only"].as_array().unwrap() {
        listed.insert(string.as_str().unwrap().to_string());
    }
    for row in mapping["rows"].as_array().unwrap() {
        for string in row["v1"].as_array().unwrap() {
            listed.insert(string.as_str().unwrap().to_string());
        }
    }
    assert_eq!(
        frozen, listed,
        "every frozen v1 error string must appear verbatim in the mapping"
    );
}

#[test]
fn error_mapping_outcomes_stay_internal() {
    let mapping = &descriptor()["errorMapping"];
    let declared: BTreeSet<&str> = mapping["outcomeNames"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(declared.len(), 9, "all core judgement names documented");
    let result_only: BTreeSet<&str> = mapping["resultOnlyOutcomes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    for name in &result_only {
        assert!(declared.contains(name), "{name} missing from outcomeNames");
    }
    for row in mapping["rows"].as_array().unwrap() {
        let code = row["code"].as_str().unwrap();
        let normalized: String = code
            .chars()
            .filter(|c| *c != '_')
            .collect::<String>()
            .to_lowercase();
        for name in &declared {
            assert_ne!(
                normalized,
                name.to_lowercase(),
                "code {code} collides with internal judgement {name}"
            );
        }
        for outcome in row["outcomes"].as_array().unwrap() {
            let name = outcome.as_str().unwrap();
            assert!(declared.contains(name), "undeclared outcome {name}");
            assert!(
                !result_only.contains(name),
                "result-only judgement {name} must not map to an error code"
            );
        }
    }
}

#[test]
fn error_mapping_records_semantic_swaps() {
    let rows = descriptor()["errorMapping"]["rows"]
        .as_array()
        .unwrap()
        .clone();
    let by_code = |code: &str| {
        rows.iter()
            .find(|r| r["code"].as_str().unwrap() == code)
            .unwrap_or_else(|| panic!("missing row {code}"))
            .clone()
    };
    let has_candidate =
        |row: &Value, domain: &str, name: &str| {
            row["candidates"].as_array().unwrap().iter().any(|c| {
                c["domain"].as_str().unwrap() == domain && c["name"].as_str().unwrap() == name
            })
        };
    // project conflict means an old revision; chat/coordination call that stale.
    let revision = by_code(code::REVISION_MISMATCH);
    assert!(has_candidate(&revision, "project", "conflict"));
    assert!(has_candidate(&revision, "chat", "stale"));
    assert!(has_candidate(&revision, "coordination", "stale"));
    assert!(!revision["note"].as_str().unwrap().is_empty());
    // project reused means same id with new content; chat/coordination call
    // that conflict — the two rows document the swap.
    let request = by_code(code::REQUEST_MISMATCH);
    assert!(has_candidate(&request, "project", "reused"));
    assert!(has_candidate(&request, "chat", "conflict"));
    assert!(has_candidate(&request, "coordination", "conflict"));
    assert!(!request["note"].as_str().unwrap().is_empty());
    // unavailable carries two meanings across domains.
    let temporary = by_code(code::TEMPORARILY_UNAVAILABLE);
    assert!(has_candidate(&temporary, "chat", "unavailable"));
    assert!(has_candidate(&temporary, "files", "unavailable"));
    assert!(!temporary["note"].as_str().unwrap().is_empty());
    // delivery PascalCase candidates are recorded as mapping sources.
    let mismatch = by_code(code::TARGET_MISMATCH);
    assert!(has_candidate(&mismatch, "delivery", "SourceConflict"));
    assert!(has_candidate(&mismatch, "delivery", "Clarify"));
}

#[test]
fn event_envelope_lists_known_deviations() {
    let descriptor = descriptor();
    let envelope = &descriptor["eventEnvelope"];
    assert_eq!(envelope["canonical"]["idField"], "eventId");
    assert_eq!(envelope["canonical"]["timestampField"], "occurredAt");
    let deviations = envelope["deviations"].as_array().unwrap();
    for deviation in deviations {
        assert!(
            deviation["status"]
                .as_str()
                .unwrap()
                .starts_with("适配未决"),
            "deviation must stay adaptation-pending"
        );
        let domain = deviation["domain"].as_str().unwrap();
        for event in deviation["events"].as_array().unwrap() {
            let name = event.as_str().unwrap();
            assert!(
                descriptor["domains"][domain]["events"][name].is_object(),
                "{domain}.{name} listed but not mirrored"
            );
        }
    }
    // The mirror keeps the design field names: ViewChanged ships `id`.
    let view_changed = &descriptor["domains"]["events"]["events"]["ViewChanged"]["fields"];
    let fields = view_changed.as_object().unwrap();
    assert!(fields.contains_key("id"));
    assert!(!fields.contains_key("eventId"));
    let chat = deviations
        .iter()
        .find(|d| d["domain"].as_str().unwrap() == "chat")
        .unwrap();
    for name in ["ChatChanged", "MessageSaved", "CheckpointSaved"] {
        assert!(
            chat["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e.as_str().unwrap() == name),
            "chat deviation must list {name}"
        );
    }
}

#[test]
fn gaps_cover_review_findings() {
    let descriptor = descriptor();
    let gaps = descriptor["gaps"].as_array().unwrap();
    let ids: BTreeSet<&str> = gaps.iter().map(|g| g["id"].as_str().unwrap()).collect();
    let expected: BTreeSet<&str> = [
        "files-request-id",
        "harness-cutoff-revision",
        "readme-only-enums",
        "events-read-mutates",
        "cross-domain-name-collisions",
        "version-three-meanings",
        "not-sent-spelling",
    ]
    .into_iter()
    .collect();
    assert_eq!(ids, expected);
    for gap in gaps {
        assert!(
            ["open", "documented"].contains(&gap["status"].as_str().unwrap()),
            "unknown gap status"
        );
        assert!(!gap["topic"].as_str().unwrap().is_empty());
        assert!(!gap["detail"].as_str().unwrap().is_empty());
    }
}

#[test]
fn read_only_degradation_is_observable_in_types() {
    let supported: Vec<String> = supported_all()
        .into_iter()
        .filter(|c| c != "execution.execute")
        .collect();
    let welcome = negotiate(
        &hello(&["execution.read", "execution.execute"], &[]),
        &supported,
    );
    assert_eq!(welcome.verdict, VERDICT_READ_ONLY);
    let refusal = welcome
        .refused
        .iter()
        .find(|r| r.capability == "execution.execute")
        .unwrap();
    assert_eq!(refusal.code, code::CAPABILITY_MISSING);
    assert!(!refusal.reason.is_empty());
    let error = check_action(
        &welcome,
        "SubmitRun",
        &json!({"requestId": "K1", "expectedRevision": 3, "scopeId": "s"}),
    )
    .unwrap_err();
    assert_eq!(error.code, code::READ_ONLY);
    assert!(
        !error.allowed.is_empty(),
        "read-only degradation must list the actions still allowed"
    );
}

fn save_message_payload() -> Value {
    json!({
        "requestId": "K9",
        "chatId": "chat-1",
        "expectedRevision": 2,
        "text": "原话",
        "referenceIds": [],
        "targetId": null,
        "draftRevision": null,
    })
}

#[test]
fn read_only_verdict_never_grants_mutating_capabilities() {
    let supported: Vec<String> = supported_all()
        .into_iter()
        .filter(|c| c != "execution.execute")
        .collect();
    let request = hello(
        &["chat.read", "execution.read", "execution.execute"],
        &["chat.write", "execution.external_read"],
    );
    let welcome = negotiate(&request, &supported);
    assert_eq!(welcome.verdict, VERDICT_READ_ONLY);
    for capability in &welcome.granted {
        let permission = capability.rsplit('.').next().unwrap();
        assert!(
            matches!(permission, "read" | "external_read"),
            "read-only verdict granted mutating capability {capability}"
        );
    }
    assert!(welcome.granted.contains(&"chat.read".to_string()));
    assert!(welcome.granted.contains(&"execution.read".to_string()));
    assert!(welcome
        .granted
        .contains(&"execution.external_read".to_string()));
    assert!(!welcome.granted.contains(&"chat.write".to_string()));

    // Writes and executes are rejected even though chat.write is supported.
    let error = check_action(&welcome, "SaveMessage", &save_message_payload()).unwrap_err();
    assert_eq!(error.code, code::READ_ONLY);
    let error = check_action(
        &welcome,
        "SubmitRun",
        &json!({"requestId": "K1", "expectedRevision": 3, "scopeId": "s"}),
    )
    .unwrap_err();
    assert_eq!(error.code, code::READ_ONLY);

    // Local reads and proven side-effect-free external reads stay available.
    check_action(
        &welcome,
        "ReconcileRun",
        &json!({"requestId": "K2", "expectedRevision": 1, "runId": "run-1"}),
    )
    .unwrap();

    // A polluted granted list cannot reopen writes under a read-only verdict.
    let mut polluted = welcome.clone();
    polluted.granted.push("chat.write".to_string());
    let error = check_action(&polluted, "SaveMessage", &save_message_payload()).unwrap_err();
    assert_eq!(error.code, code::READ_ONLY);
}

#[test]
fn accepted_negotiation_still_allows_writes() {
    let welcome = negotiate(&hello(&["chat.read", "chat.write"], &[]), &supported_all());
    assert_eq!(welcome.verdict, VERDICT_ACCEPTED);
    let grant = check_action(&welcome, "SaveMessage", &save_message_payload()).unwrap();
    assert_eq!(grant.domain, "chat");
    assert_eq!(grant.capability, "chat.write");
}

#[test]
fn event_envelope_deviations_are_complete_both_ways() {
    let descriptor = descriptor();
    let timestamps = ["occurredAt", "at", "recordedAt"];
    let mut must_list = BTreeSet::new();
    let mut canonical_deviants = BTreeSet::new();
    for (domain, manifest) in descriptor["domains"].as_object().unwrap() {
        for (name, event) in manifest["events"].as_object().unwrap() {
            let fields = event["fields"].as_object().unwrap();
            let has_timestamp = timestamps.iter().any(|f| fields.contains_key(*f));
            let has_canonical_id = fields.contains_key("eventId");
            if !has_timestamp || !has_canonical_id {
                must_list.insert(format!("{domain}.{name}"));
            }
            if !has_canonical_id || !fields.contains_key("occurredAt") {
                canonical_deviants.insert(format!("{domain}.{name}"));
            }
        }
    }
    let mut listed = BTreeSet::new();
    for deviation in descriptor["eventEnvelope"]["deviations"]
        .as_array()
        .unwrap()
    {
        let domain = deviation["domain"].as_str().unwrap();
        for event in deviation["events"].as_array().unwrap() {
            listed.insert(format!("{domain}.{}", event.as_str().unwrap()));
        }
    }
    for missing in must_list.difference(&listed) {
        panic!("event {missing} deviates from the envelope but is not listed");
    }
    for extra in listed.difference(&canonical_deviants) {
        panic!("event {extra} is listed but matches the canonical envelope");
    }
    // The six events found in review are covered explicitly.
    for expected in [
        "harness.HarnessCapabilitiesChanged",
        "harness.SessionBound",
        "harness.SessionAvailabilityChanged",
        "project.GoalCreated",
        "project.ProjectChanged",
        "project.TaskChanged",
    ] {
        assert!(listed.contains(expected), "{expected} not in deviations");
    }
}

/// Candidate vocabulary collected from the reviewed domain READMEs (chat 写权
/// 一节, coordination 去重一段, project 提示类别表, files 动作表与并发恢复段,
/// delivery RegisterDelivery/RecordDecision/重验段, events 游标段) and the
/// execution/harness rehearsal scripts. Each entry must be classified exactly
/// once: mapped to a canonical error code, listed as a non-error candidate,
/// kept as a desktop v1 string, or documented as an internal result.
const README_CANDIDATES: &[(&str, &str, &str)] = &[
    // (domain, name, expected) — expected is "code:<canonical>", "non_error",
    // "internal" or "v1".
    ("chat", "conflict", "code:request_mismatch"),
    ("chat", "stale", "code:revision_mismatch"),
    ("chat", "invalid", "code:invalid"),
    ("chat", "unavailable", "code:temporarily_unavailable"),
    ("chat", "denied", "code:not_permitted"),
    ("chat", "unknown", "code:outcome_uncertain"),
    ("chat", "blocked", "non_error"),
    ("chat", "not-sent", "internal"),
    ("coordination", "conflict", "code:request_mismatch"),
    ("coordination", "stale", "code:revision_mismatch"),
    ("coordination", "denied", "code:not_permitted"),
    ("coordination", "clarify", "code:target_mismatch"),
    ("coordination", "expired", "code:authorization_expired"),
    ("coordination", "busy", "code:write_lock_held"),
    ("coordination", "unknown", "code:outcome_uncertain"),
    ("project", "reused", "code:request_mismatch"),
    ("project", "conflict", "code:revision_mismatch"),
    ("project", "invalid", "code:invalid"),
    ("project", "cycle", "code:invalid"),
    ("project", "ambiguous", "code:target_mismatch"),
    ("project", "denied", "code:not_permitted"),
    ("project", "expired", "code:authorization_expired"),
    ("project", "revoked", "code:authorization_withdrawn"),
    ("project", "unavailable", "code:temporarily_unavailable"),
    ("project", "interrupted", "code:outcome_uncertain"),
    ("project", "unknown", "code:outcome_uncertain"),
    ("project", "basis", "non_error"),
    ("project", "paused", "non_error"),
    ("project", "blocked", "non_error"),
    ("files", "range", "code:target_mismatch"),
    ("files", "stale", "code:revision_mismatch"),
    ("files", "clarify", "code:target_mismatch"),
    ("files", "unavailable", "code:temporarily_unavailable"),
    ("files", "denied", "code:not_permitted"),
    ("files", "conflict", "code:request_mismatch"),
    ("files", "busy", "code:write_lock_held"),
    ("files", "unknown", "code:outcome_uncertain"),
    ("files", "revoked", "code:authorization_withdrawn"),
    ("delivery", "SourceConflict", "code:target_mismatch"),
    ("delivery", "Clarify", "code:target_mismatch"),
    ("delivery", "WrongEvidence", "code:revision_mismatch"),
    ("delivery", "CorrectionRequired", "code:invalid"),
    ("delivery", "NoSupport", "code:invalid"),
    ("delivery", "ExplainDisagreement", "code:invalid"),
    ("delivery", "RevisionConflict", "code:revision_mismatch"),
    ("delivery", "Stale", "code:revision_mismatch"),
    ("delivery", "Unavailable", "code:temporarily_unavailable"),
    ("delivery", "Unsupported", "code:invalid"),
    ("harness", "unavailable", "code:session_unavailable"),
    ("harness", "conflict", "code:session_unavailable"),
    ("harness", "spent", "code:authorization_spent"),
    ("harness", "busy", "code:write_lock_held"),
    ("harness", "stale", "code:revision_mismatch"),
    ("harness", "hidden", "code:not_permitted"),
    ("harness", "ambiguous", "code:target_mismatch"),
    ("harness", "unsupported", "code:capability_missing"),
    ("harness", "scope_changed", "code:target_mismatch"),
    ("harness", "owner_conflict", "code:session_unavailable"),
    ("harness", "denied", "code:not_permitted"),
    ("harness", "offline", "code:temporarily_unavailable"),
    ("harness", "expired", "code:authorization_expired"),
    ("harness", "incomplete", "non_error"),
    ("project", "unsupported", "code:capability_missing"),
    ("execution", "spent", "code:authorization_spent"),
    ("execution", "busy", "code:write_lock_held"),
    ("execution", "stale", "code:revision_mismatch"),
    ("events", "invalid", "code:invalid"),
    ("events", "conflict", "code:request_mismatch"),
    ("events", "denied", "code:not_permitted"),
    ("events", "unsupported", "code:unsupported_version"),
    ("events", "reset", "non_error"),
    ("events", "closed", "non_error"),
    ("events", "paused", "non_error"),
];

/// Source tables named by errorMapping.coverage, transcribed independently
/// from the reviewed READMEs. Every name in each table must be classified in
/// README_CANDIDATES, so dropping a classification fails the test even if the
/// mapping and the candidate list were to drift together.
/// design/api/domains/project/README.md 提示类别表（「失败」表全六行）。
const PROJECT_HINT_TABLE: &[&str] = &[
    "ambiguous",
    "invalid",
    "cycle",
    "denied",
    "expired",
    "revoked",
    "conflict",
    "reused",
    "basis",
    "paused",
    "blocked",
    "interrupted",
    "unknown",
    "unsupported",
];
/// design/api/domains/harness/README.md 动作、结果和错误表（五个意图行的失败列）与同号异参段。
const HARNESS_RESULT_TABLE: &[&str] = &[
    "hidden",
    "ambiguous",
    "stale",
    "unsupported",
    "scope_changed",
    "owner_conflict",
    "denied",
    "offline",
    "expired",
    "incomplete",
    "conflict",
];

#[test]
fn candidate_vocabulary_is_exhaustively_classified() {
    for name in PROJECT_HINT_TABLE {
        assert!(
            README_CANDIDATES
                .iter()
                .any(|(d, n, _)| *d == "project" && *n == *name),
            "project 提示类别表的 {name} 未分类"
        );
    }
    for name in HARNESS_RESULT_TABLE {
        assert!(
            README_CANDIDATES
                .iter()
                .any(|(d, n, _)| *d == "harness" && *n == *name),
            "harness 动作结果表的 {name} 未分类"
        );
    }
    let mapping = &descriptor()["errorMapping"];
    let rows = mapping["rows"].as_array().unwrap();
    let non_error = mapping["nonErrorCandidates"].as_array().unwrap();
    let mut classified = BTreeSet::new();
    for (domain, name, expected) in README_CANDIDATES {
        let key = format!("{domain}.{name}");
        classified.insert(key.clone());
        match *expected {
            "non_error" => {
                assert!(
                    non_error
                        .iter()
                        .any(|c| c["domain"].as_str().unwrap() == *domain
                            && c["name"].as_str().unwrap() == *name),
                    "{key} missing from nonErrorCandidates"
                );
                assert!(
                    !rows
                        .iter()
                        .any(|r| r["candidates"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|c| c["domain"].as_str().unwrap() == *domain
                                && c["name"].as_str().unwrap() == *name)),
                    "{key} is a non-error candidate but appears in error rows"
                );
            }
            "internal" => {
                assert!(
                    mapping["resultOnlyOutcomes"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|o| o
                            .as_str()
                            .unwrap()
                            .eq_ignore_ascii_case(&name.replace('-', ""))),
                    "{key} missing from resultOnlyOutcomes"
                );
            }
            "v1" => {
                assert!(
                    mapping["v1Only"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|v| v == name),
                    "{key} missing from v1Only"
                );
            }
            code => {
                let code = code.strip_prefix("code:").unwrap();
                let row = rows
                    .iter()
                    .find(|r| r["code"].as_str().unwrap() == code)
                    .unwrap_or_else(|| panic!("missing row {code}"));
                assert!(
                    row["candidates"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|c| c["domain"].as_str().unwrap() == *domain
                            && c["name"].as_str().unwrap() == *name),
                    "{key} not registered under {code}"
                );
            }
        }
    }
    // Reverse: every registered candidate must come from the reviewed sources.
    for row in rows {
        for candidate in row["candidates"].as_array().unwrap() {
            let key = format!(
                "{}.{}",
                candidate["domain"].as_str().unwrap(),
                candidate["name"].as_str().unwrap()
            );
            assert!(classified.contains(&key), "unreviewed candidate {key}");
        }
    }
    for candidate in non_error {
        let key = format!(
            "{}.{}",
            candidate["domain"].as_str().unwrap(),
            candidate["name"].as_str().unwrap()
        );
        assert!(classified.contains(&key), "unreviewed candidate {key}");
    }
}

#[test]
fn review_flagged_names_are_registered() {
    let rows = descriptor()["errorMapping"]["rows"]
        .as_array()
        .unwrap()
        .clone();
    let has = |code: &str, domain: &str, name: &str| {
        rows.iter()
            .find(|r| r["code"].as_str().unwrap() == code)
            .unwrap_or_else(|| panic!("missing row {code}"))["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["domain"].as_str().unwrap() == domain && c["name"].as_str().unwrap() == name)
    };
    assert!(has(code::AUTHORIZATION_SPENT, "execution", "spent"));
    assert!(has(code::AUTHORIZATION_SPENT, "harness", "spent"));
    assert!(has(code::REVISION_MISMATCH, "delivery", "WrongEvidence"));
    assert!(has(code::REVISION_MISMATCH, "delivery", "RevisionConflict"));
    assert!(has(code::REVISION_MISMATCH, "delivery", "Stale"));
    assert!(has(
        code::TEMPORARILY_UNAVAILABLE,
        "delivery",
        "Unavailable"
    ));
    assert!(has(code::INVALID, "delivery", "Unsupported"));
    assert!(has(code::TARGET_MISMATCH, "coordination", "clarify"));
    assert!(has(code::UNSUPPORTED_VERSION, "events", "unsupported"));
    assert!(has(code::REVISION_MISMATCH, "harness", "stale"));
    assert!(has(code::CAPABILITY_MISSING, "project", "unsupported"));
    assert!(has(code::CAPABILITY_MISSING, "harness", "unsupported"));
    assert!(has(code::SESSION_UNAVAILABLE, "harness", "owner_conflict"));
    assert!(has(code::TARGET_MISMATCH, "harness", "scope_changed"));
    let non_error = descriptor()["errorMapping"]["nonErrorCandidates"]
        .as_array()
        .unwrap()
        .clone();
    for name in ["reset", "closed"] {
        assert!(
            non_error
                .iter()
                .any(|c| c["domain"].as_str().unwrap() == "events"
                    && c["name"].as_str().unwrap() == name),
            "events.{name} missing from nonErrorCandidates"
        );
    }
}

#[test]
fn request_id_is_a_contract_parameter_not_a_target() {
    let mut payload = save_message_payload();
    payload.as_object_mut().unwrap().remove("requestId");
    let welcome = negotiate(&hello(&["chat.read", "chat.write"], &[]), &supported_all());
    let error = check_action(&welcome, "SaveMessage", &payload).unwrap_err();
    assert_eq!(
        error.code,
        code::INVALID,
        "missing requestId is not a target"
    );
    let payload = json!({
        "requestId": 42,
        "chatId": "chat-1",
        "expectedRevision": 2,
        "text": "原话",
        "referenceIds": [],
        "targetId": null,
        "draftRevision": null,
    });
    let error = check_action(&welcome, "SaveMessage", &payload).unwrap_err();
    assert_eq!(
        error.code,
        code::INVALID,
        "mistyped requestId is not a target"
    );
}

#[test]
fn i64_fields_reject_values_above_i64_max() {
    let welcome = accepted_welcome();
    let payload =
        |revision: Value| json!({"requestId": "K1", "expectedRevision": revision, "scopeId": "s"});
    check_action(&welcome, "SubmitRun", &payload(json!(i64::MAX))).unwrap();
    check_action(&welcome, "SubmitRun", &payload(json!(-1))).unwrap();
    let error =
        check_action(&welcome, "SubmitRun", &payload(json!(i64::MAX as u64 + 1))).unwrap_err();
    assert_eq!(error.code, code::INVALID);
    let error = check_action(&welcome, "SubmitRun", &payload(json!(u64::MAX))).unwrap_err();
    assert_eq!(error.code, code::INVALID);
}
