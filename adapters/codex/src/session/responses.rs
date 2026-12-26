//! Validate reply identity before surfacing content or settling an attempt.
use super::{Capabilities, Evidence, Notice, Pending, RejectReason, Session, Transport};
use crate::Value;

fn mismatch() -> Notice {
    Notice::Rejected(RejectReason::Unroutable(
        "response identity mismatch".into(),
    ))
}

// The simulated protocol can omit identity fields. If supplied they must
// corroborate the frozen target, even when the JSON-RPC response id matches.
fn contradicts(result: &Value, key: &str, expected: &str) -> bool {
    result
        .get(key)
        .is_some_and(|got| got.as_str() != Some(expected))
}

impl<T: Transport> Session<T> {
    fn wrong_target(&self, result: &Value, thread: &str) -> bool {
        contradicts(result, "accountId", &self.account)
            || contradicts(result, "profileId", &self.profile)
            || contradicts(result, "threadId", thread)
            || result
                .get("thread")
                .is_some_and(|v| contradicts(v, "id", thread))
    }

    fn wrong_attempt(&self, result: &Value, attempt: &str) -> bool {
        contradicts(result, "requestId", attempt)
            || self.targets.get(attempt).is_some_and(|(thread, turn)| {
                self.wrong_target(result, thread) || contradicts(result, "turnId", turn)
            })
    }

    fn settle(&mut self, id: String, attempt: String, result: Value) -> Notice {
        let Some(receipt) = result
            .get("receipt")
            .and_then(Value::as_str)
            .filter(|v| !v.trim().is_empty())
        else {
            return Notice::Response { id, result };
        };
        if self
            .receipts
            .get(&attempt)
            .is_some_and(|known| known != receipt)
        {
            // Preserve the first evidence but flag the attempt as unresolved.
            // Older in-flight replies cannot undo the conflict. Only a
            // fresh, explicitly authorized lookup may corroborate the first.
            self.pending.retain(|id, pending| {
                if matches!(pending, Pending::Status { attempt: other, .. } if other == &attempt) {
                    self.fenced.insert(id.clone());
                    return false;
                }
                true
            });
            self.unknown.insert(attempt);
            return mismatch();
        }
        self.unknown.remove(&attempt);
        self.receipts.insert(attempt.clone(), receipt.to_owned());
        Notice::Receipt {
            attempt,
            receipt: receipt.to_owned(),
        }
    }

    pub(super) fn result(&mut self, id: String, result: Value) -> Notice {
        match self.pending.remove(&id) {
            Some(Pending::Handshake) => {
                match Capabilities::from_result(&result, Evidence::Simulated) {
                    Ok(caps) => {
                        self.caps = Some(caps.clone());
                        Notice::Ready(caps)
                    }
                    Err(reason) => Notice::Rejected(RejectReason::Malformed(reason)),
                }
            }
            Some(Pending::Status { attempt, permit }) => {
                if self.check(&permit, &permit.thread).is_err()
                    || self.wrong_target(&result, &permit.thread)
                    || self.wrong_attempt(&result, &attempt)
                {
                    return mismatch();
                }
                self.settle(id, attempt, result)
            }
            Some(Pending::Read(permit)) => {
                if contradicts(&result, "requestId", &id)
                    || self.check(&permit, &permit.thread).is_err()
                    || self.wrong_target(&result, &permit.thread)
                {
                    return mismatch();
                }
                Notice::Response { id, result }
            }
            Some(Pending::Turn) => {
                if self.wrong_attempt(&result, &id) {
                    self.unknown.insert(id);
                    return mismatch();
                }
                Notice::Response { id, result }
            }
            None if self.fenced.contains(&id) => Notice::Rejected(RejectReason::FencedId(id)),
            None => Notice::Rejected(RejectReason::UnknownId(id)),
        }
    }
}
