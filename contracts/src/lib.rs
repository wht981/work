//! v1. Only Scene and Decision cross the WebView write boundary.
use serde::{Deserialize, Serialize};
macro_rules! record {
    ($name:ident { $($key:ident: $value:ty),* $(,)? }) => {
        #[derive(Clone,Debug,PartialEq,Eq,Deserialize,Serialize)]
        #[serde(deny_unknown_fields)]
        pub struct $name { $(pub $key: $value),* }
    };
}
mod desktop;
pub use desktop::*;
mod ipc;
pub use ipc::decode;
// Public API v0.1 lives in its own namespace; desktop v1 above is unchanged.
pub mod api;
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
