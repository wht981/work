//! In-memory transport. Never invokes a client or reads a profile.
use handoff::*;
#[derive(Default)]
pub struct Wire {
    pub sent: Vec<(Lease, Request)>,
    pub reads: usize,
    pub lose_receipt: bool,
    pub lookup_result: Option<(Request, String)>,
    pub approvals: Approvals,
}
impl Connection for Wire {
    fn send(&mut self, l: &Lease, r: &Request) -> Option<String> {
        self.sent.push((l.clone(), r.clone()));
        (!self.lose_receipt).then(|| format!("mock/{}", r.id))
    }
    fn lookup(&mut self, r: &Request) -> Option<String> {
        self.reads += 1;
        self.lookup_result
            .as_ref()
            .filter(|(request, _)| request == r)
            .map(|(_, receipt)| receipt.clone())
    }
}
// The transport reports connection changes explicitly. A delayed approval
// cannot elect itself as the current connection. Epochs increase per instance.
#[derive(Default)]
pub struct Approvals {
    epochs: std::collections::BTreeMap<u64, (u64, u64)>,
    pending: Vec<Route>,
    resolved: Vec<Route>,
}
impl Approvals {
    fn current(&self, r: &Route) -> bool {
        r.connection != u64::MAX
            && self.epochs.get(&r.lease.instance) == Some(&(r.lease.generation, r.connection))
    }
    fn retire(&mut self, instance: u64) {
        self.pending.retain(|r| r.lease.instance != instance);
        self.resolved.retain(|r| r.lease.instance != instance);
    }
}
impl Wire {
    pub fn connected(&mut self, lease: &Lease, connection: u64) -> bool {
        let epoch = (lease.generation, connection);
        if connection == u64::MAX
            || self
                .approvals
                .epochs
                .get(&lease.instance)
                .is_some_and(|e| *e >= epoch)
        {
            return false;
        }
        self.approvals.retire(lease.instance);
        self.approvals.epochs.insert(lease.instance, epoch);
        true
    }
    pub fn request(&mut self, route: Route) -> bool {
        let a = &mut self.approvals;
        if !a.current(&route) || a.pending.contains(&route) || a.resolved.contains(&route) {
            return false;
        }
        a.pending.push(route);
        true
    }
    /// A peer can resolve an item before its request arrives locally.
    pub fn resolved(&mut self, route: &Route) {
        let a = &mut self.approvals;
        if a.current(route) && !a.resolved.contains(route) {
            a.pending.retain(|r| r != route);
            a.resolved.push(route.clone());
        }
    }
    pub fn answer(&mut self, route: &Route) -> bool {
        if !self.approvals.current(route) || !self.approvals.pending.contains(route) {
            return false;
        }
        self.resolved(route);
        true
    }
    pub fn exited(&mut self, exit: &Exit) {
        let a = &mut self.approvals;
        if a.epochs
            .get(&exit.instance)
            .is_some_and(|e| e.0 > exit.generation)
        {
            return;
        }
        a.retire(exit.instance);
        // Fence the entire exited generation, including delayed reconnects.
        a.epochs.insert(exit.instance, (exit.generation, u64::MAX));
    }
}
#[test]
fn focus_is_not_a_route_and_previous_generation_cannot_approve() {
    let mut wire = Wire::default();
    let a = Route {
        lease: Lease {
            instance: 1,
            generation: 1,
            id: 5,
        },
        connection: 2,
        thread: "A".into(),
        turn: "turn".into(),
        item: "call".into(),
        approval: "1".into(),
    };
    let mut b = a.clone();
    b.thread = "B".into();
    assert!(wire.connected(&a.lease, a.connection));
    assert!(wire.request(a.clone()));
    assert!(!wire.answer(&b));
    b = a.clone();
    b.connection += 1;
    assert!(!wire.answer(&b));
    assert!(wire.answer(&a));
    assert!(!wire.answer(&a));
    let mut unhandled = a.clone();
    unhandled.approval = "2".into();
    assert!(wire.request(unhandled.clone()));
    wire.exited(&Exit {
        instance: 1,
        generation: 1,
        affected: vec![a.lease.clone()],
    });
    let mut replacement = a.clone();
    replacement.lease.generation += 1;
    assert!(!wire.answer(&unhandled));
    assert!(!wire.connected(&a.lease, a.connection + 1));
    assert!(wire.connected(&replacement.lease, replacement.connection));
    assert!(wire.request(replacement.clone()));
    assert!(!wire.answer(&a));
    assert!(wire.answer(&replacement));
}

#[test]
fn resolved_replay_and_same_process_reconnection_are_fenced() {
    let mut wire = Wire::default();
    let old = Route {
        lease: Lease {
            instance: 4,
            generation: 1,
            id: 1,
        },
        connection: 1,
        thread: "t".into(),
        turn: "turn".into(),
        item: "item".into(),
        approval: "7".into(),
    };
    assert!(wire.connected(&old.lease, 1));
    assert!(wire.request(old.clone()));
    assert!(!wire.request(old.clone()));
    let mut peer = old.clone();
    peer.approval = "8".into();
    assert!(wire.request(peer.clone()));
    wire.resolved(&peer);
    assert!(!wire.answer(&peer));
    assert!(!wire.request(peer.clone()));
    peer.approval = "9".into();
    wire.resolved(&peer);
    assert!(!wire.request(peer));
    let mut new = old.clone();
    new.connection = 2;
    assert!(wire.connected(&new.lease, 2));
    assert!(wire.request(new.clone()));
    assert!(!wire.connected(&old.lease, 1));
    assert!(!wire.answer(&old));
    assert!(!wire.request(old.clone()));
    wire.resolved(&old);
    assert!(wire.answer(&new));
    assert!(!wire.request(new.clone()));
    assert!(!wire.answer(&new));
}
