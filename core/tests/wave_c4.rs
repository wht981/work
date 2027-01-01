//! C4 observes the real Core and runs the same source audit used by reviewers.
#[path = "conversation_journey/baseline.rs"]
pub mod baseline;
#[path = "wave_c4/effects.rs"]
mod effects;
#[path = "conversation_journey/fixture.rs"]
pub mod fixture;
#[path = "conversation_journey/ports.rs"]
pub mod ports;
#[path = "wave_c4/proposal.rs"]
mod proposal;

use std::{path::Path, process::Command};

fn audit(script: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let output = Command::new("python3")
        .current_dir(root)
        .args([
            "-EsB",
            &format!("tools/runtime-acceptance/task_boundaries/{script}"),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn wave_c4_normal() {
    let report: serde_json::Value = serde_json::from_str(&audit("check.py")).unwrap();
    for line in ["B1", "B4", "B5"] {
        assert!(!report["files"][line].as_array().unwrap().is_empty());
    }
    assert_eq!(report["errors"], serde_json::json!([]));
    proposal::selection(false);
    effects::dispatch(false);
    effects::decision(false);
}

#[test]
fn wave_c4_reject() {
    assert!(audit("test_check.py").contains("C4 mutations rejected"));
    proposal::selection(true);
    effects::dispatch(true);
    effects::decision(true);
}
