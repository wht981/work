//! v1. Only Scene and Decision cross the WebView write boundary.
use serde::{Deserialize, Serialize};
mod ipc;
use ipc::TypeScript;
pub use ipc::*;
macro_rules! record {
    ($name:ident { $($key:ident: $value:ty),* $(,)? }) => {
        #[derive(Clone,Debug,PartialEq,Eq,Deserialize,Serialize)]
        #[serde(deny_unknown_fields)]
        pub struct $name { $(pub $key: $value),* }
        impl TypeScript for $name {
            fn name() -> String { stringify!($name).into() }
            fn declare() -> String {
                let fields = [$(format!("{}: {}", stringify!($key), <$value>::name())),*];
                format!("type {} = {{ {} }}\n", Self::name(), fields.join("; "))
            }
        }
    };
}
record!(Anchor {
    start: u32,
    end: u32,
    direction: String,
    scroll: u32
});
record!(Scene {
    material: String,
    version: String,
    paper: Anchor,
    draft: String,
    note: Anchor,
    focus: String
});
record!(Report {source:String,account:String,event:String,target:String,version:String,time:String,title:String,evidence:String,attempt:Option<String>});
record!(Decision {
    target: String,
    version: String,
    event: String,
    action: String,
    reason: String
});
record!(Snapshot {revision:i64,scene:Scene,report:Report,decision:Option<Decision>});
record!(Change {expected:i64,scene:Scene,decision:Option<Decision>});
record!(Selection {
    expected: i64,
    event: String
});
record!(SaveArgs { change: Change });
record!(FinishArgs { quit: bool });
record!(Request {
    id: String,
    target: String,
    version: String,
    intent: String,
    source: String,
    account: String,
    profile: String,
    thread: String,
    scope: String,
    tool: String,
    destination: String,
    budget: u32
});
record!(Sample {paper:String,scene:Scene,reports:Vec<Report>,request:Request});
pub fn sample() -> Sample {
    serde_json::from_str(include_str!("../sample.json")).expect("checked-in fixture")
}

// A lease identifies an instance, never a right to perform an operation.
record!(Config {
    account: String,
    profile: String,
    launch: String
});
record!(Lease {
    instance: u64,
    generation: u64,
    id: u64
});
record!(Exit {instance:u64,generation:u64,affected:Vec<Lease>});
record!(Route {
    lease: Lease,
    connection: u64,
    thread: String,
    turn: String,
    item: String,
    approval: String
});
pub trait Pool {
    fn acquire(&mut self, config: Config) -> Option<Lease>;
    fn release(&mut self, lease: &Lease);
    fn take_exit(&mut self) -> Option<Exit>;
}
pub trait Connection {
    // None means the transport cannot prove acceptance.
    fn send(&mut self, lease: &Lease, request: &Request) -> Option<String>;
    fn lookup(&mut self, request: &Request) -> Option<String>;
}
