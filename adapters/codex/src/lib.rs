//! In-memory transport. Never invokes a client or reads a profile.
use handoff::*;
#[derive(Default)]
pub struct Wire {
    pub sent: Vec<(Lease, Request)>,
    pub reads: usize,
    pub lose_receipt: bool,
    pub lookup_result: Option<(Request, String)>,
    pub pending: Vec<Route>,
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
impl Wire {
    pub fn answer(&mut self, route: &Route) -> bool {
        let matched = self.pending.contains(route);
        self.pending.retain(|v| v != route);
        matched
    }
    pub fn exited(&mut self, exit: &Exit) {
        self.pending.retain(|r| !exit.affected.contains(&r.lease))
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
    wire.pending.push(a.clone());
    assert!(!wire.answer(&b));
    b = a.clone();
    b.connection += 1;
    assert!(!wire.answer(&b));
    assert!(wire.answer(&a));
    assert!(!wire.answer(&a));
    wire.pending.push(a.clone());
    wire.exited(&Exit {
        instance: 1,
        generation: 1,
        affected: vec![a.lease.clone()],
    });
    let mut replacement = a.clone();
    replacement.lease.generation += 1;
    wire.pending.push(replacement.clone());
    assert!(!wire.answer(&a));
    assert!(wire.answer(&replacement));
}
