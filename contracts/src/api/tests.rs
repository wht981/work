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
