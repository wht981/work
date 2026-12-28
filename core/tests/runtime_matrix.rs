//! D2 probes use public ports. Only the independent observer opens the closed
//! fixture database, read-only, to count durable effects.
#[path = "runtime_matrix/chat.rs"]
mod chat;
#[path = "runtime_matrix/chat_writer.rs"]
mod chat_writer;
#[path = "runtime_matrix/dispatch.rs"]
mod dispatch;

use handoff::{Config, Connection, Decision, Exit, Lease, Pool, Request};
use records::{Core, Outcome};
use serde_json::json;
use std::{cell::Cell, env, fs, path::PathBuf, process, rc::Rc};

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = env::temp_dir().join(format!("work-d2-{name}-{}", process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[derive(Clone, Default)]
struct Counters {
    starts: Rc<Cell<usize>>,
    sends: Rc<Cell<usize>>,
}

impl Pool for Counters {
    fn acquire(&mut self, _: Config) -> Option<Lease> {
        self.starts.set(self.starts.get() + 1);
        Some(Lease {
            instance: 1,
            generation: 1,
            id: 1,
        })
    }
    fn release(&mut self, _: &Lease) {}
    fn take_exit(&mut self) -> Option<Exit> {
        None
    }
}

impl Connection for Counters {
    fn send(&mut self, _: &Lease, _: &Request) -> Option<String> {
        self.sends.set(self.sends.get() + 1);
        Some("fixture".into())
    }
    fn lookup(&mut self, _: &Request) -> Option<String> {
        panic!("local selection must never query a client")
    }
}

#[test]
fn manual_reopen() -> anyhow::Result<()> {
    let scratch = Scratch::new("manual");
    let file = scratch.0.join("core.db");
    let counts = Counters::default();
    let open =
        || Ok::<_, anyhow::Error>(Core::open(&file)?.with_ports(counts.clone(), counts.clone()));
    let mut core = open()?;
    let mut request = handoff::sample().request;
    let denied = core.dispatch(&request, 10)?;
    assert_eq!(denied, Outcome::Denied);
    core.mock_approve(&request, 30)?;
    core.revoke(&request.id)?;
    let revoked = core.dispatch(&request, 11)?;
    assert_eq!(revoked, Outcome::Revoked);
    let mut first = core.select(0, "ime-c")?;
    first.scene.draft.push_str("保留");
    let decision = Decision {
        event: first.report.event,
        target: first.report.target,
        version: first.report.version,
        action: "defer".into(),
        reason: String::new(),
    };
    core.save(first.revision, &first.scene, Some(&decision))?;
    drop(core);
    let mut reopened = open()?;
    let restored = reopened.read()?;
    assert_eq!(restored.decision.as_ref(), Some(&decision));
    assert_eq!(restored.scene, first.scene);
    let (starts, sends) = (counts.starts.get(), counts.sends.get());
    assert_eq!((starts, sends), (0, 0));
    request.id.push_str("-control");
    reopened.mock_approve(&request, 30)?;
    assert!(matches!(
        reopened.dispatch(&request, 12)?,
        Outcome::Accepted(_)
    ));
    assert_eq!((counts.starts.get(), counts.sends.get()), (1, 1));
    println!(
        "D2 {}",
        json!({
            "pool.starts": starts, "wire.sends": sends,
            "core.denials": usize::from(denied == Outcome::Denied) + usize::from(revoked == Outcome::Revoked),
            "reopen.decision": restored.decision.unwrap().action,
            "reopen.draft": usize::from(restored.scene == first.scene), "control.sends": counts.sends.get() - sends
        })
    );
    Ok(())
}

#[test]
fn message_replay() {
    let workspace = Scratch::new("chat");
    println!("D2 {}", chat::observe(&workspace.0.join("core.db")));
}

#[test]
fn crash_recovery() {
    if let Ok(cut) = env::var("WORK_D2_CHILD_CUT") {
        dispatch::child(&cut);
    }
    let workspace = Scratch::new("faults");
    println!("D2 {}", dispatch::recover(&workspace.0));
}

#[test]
fn pending_writer_observation() {
    let workspace = Scratch::new("pending");
    println!(
        "D2 {}",
        dispatch::pending_writer(&workspace.0.join("core.db"))
    );
}

#[test]
fn pending_chat_writer_observation() {
    let workspace = Scratch::new("pending-chat");
    println!("D2 {}", chat_writer::observe(&workspace.0));
}
