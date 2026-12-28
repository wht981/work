//! #165, sample v1. Only compiled for tests. No vendor protocol, process,
//! authorization store or write port. See engineering/RUNTIME-PLAN.md.
use super::SessionPrincipal;
use crate::dispatch::{
    ReceiptObservation, ReconcilePort, ReconcileRequest, ReturnProof, ReturnReconcileRequest,
};
use handoff::Lease;
use std::io::{self, Read};

mod tests;

const SCHEMA: u32 = 1;
const LOOKUP: &str = "lookup.read";

#[derive(Debug, PartialEq, Eq)]
enum Refusal {
    Unsupported,
    WrongOrigin,
}

#[derive(Default)]
struct Capabilities {
    lookup: bool,
}

fn negotiate(schema: u32, required: &[&str], optional: &[&str]) -> Result<Capabilities, Refusal> {
    if schema != SCHEMA || required.iter().any(|name| *name != LOOKUP) {
        return Err(Refusal::Unsupported);
    }
    Ok(Capabilities {
        lookup: required.contains(&LOOKUP) || optional.contains(&LOOKUP),
    })
}

// IF-03. A single reader borrows an existing lease. The pool supplies the
// current live lease at each read. EOF is not a process exit notification.
struct Channel<'a, R> {
    lease: &'a Lease,
    reader: R,
}

impl<R: Read> Channel<'_, R> {
    fn read(&mut self, live: Option<&Lease>, buf: &mut [u8]) -> io::Result<usize> {
        if live != Some(self.lease) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.reader.read(buf)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RequestId<'a> {
    Number(i64),
    Text(&'a str),
}

// IF-04. Supplied out of band. A session-only update has no request ID.
// Lease.generation, connection and ReconcileRequest.generation are independent.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Origin<'a> {
    source: &'a str,
    account: &'a str,
    profile: &'a str,
    lease: &'a Lease,
    connection: u64,
    session: &'a str,
    request: Option<RequestId<'a>>,
}

struct Binding<'a> {
    origin: Origin<'a>,
    attempt: &'a ReconcileRequest,
    native_object: &'a str,
    native_run: &'a str,
}

/// A single previously normalized reply, never a new send or session load.
/// Dispatch still owns authorization, query deduplication and receipt state.
#[derive(Default)]
struct ReadOnly<'a> {
    binding: Option<Binding<'a>>,
    reply: Option<ReceiptObservation>,
}

impl<'a> ReadOnly<'a> {
    fn bind(
        caps: Capabilities,
        principal: &SessionPrincipal,
        binding: Binding<'a>,
    ) -> Result<Self, Refusal> {
        if !caps.lookup || !principal.has("read") || !principal.has("external_read") {
            return Err(Refusal::Unsupported);
        }
        let o = binding.origin;
        let q = binding.attempt;
        let subject = (o.source, o.account, o.profile);
        if subject
            != (
                principal.source_id(),
                principal.account_id(),
                principal.profile_id(),
            )
            || subject
                != (
                    q.source_id.as_str(),
                    q.account_id.as_str(),
                    q.profile_id.as_str(),
                )
            || [
                o.source,
                o.account,
                o.profile,
                o.session,
                binding.native_object,
                binding.native_run,
                &q.run_id,
                &q.route_ref,
            ]
            .iter()
            .any(|s| s.trim().is_empty())
            || o.request.is_none()
            || matches!(o.request, Some(RequestId::Text(id)) if id.trim().is_empty())
        {
            return Err(Refusal::WrongOrigin);
        }
        Ok(Self {
            binding: Some(binding),
            reply: None,
        })
    }

    fn observe(&mut self, origin: Origin<'_>, reply: ReceiptObservation) -> Result<(), Refusal> {
        let binding = self.binding.as_ref().ok_or(Refusal::Unsupported)?;
        let q = binding.attempt;
        if origin != binding.origin
            || reply.run_id != q.run_id
            || reply.source_id != q.source_id
            || reply.account_id != q.account_id
            || reply.profile_id != q.profile_id
            || reply.route_id != q.route_ref
            || reply.generation != q.generation
            || reply.target_version != q.target_version
            || reply.native_object_id != binding.native_object
            || reply.native_run_id.as_deref() != Some(binding.native_run)
        {
            return Err(Refusal::WrongOrigin);
        }
        if self.reply.is_some() {
            return Err(Refusal::Unsupported);
        }
        self.reply = Some(reply);
        Ok(())
    }
}

impl ReconcilePort for ReadOnly<'_> {
    fn supports_reconcile(&self, query: &ReconcileRequest) -> bool {
        self.binding.as_ref().is_some_and(|b| b.attempt == query)
    }

    fn lookup(&mut self, query: &ReconcileRequest) -> Option<ReceiptObservation> {
        if !self.supports_reconcile(query) {
            return None;
        }
        let observation = self.reply.take()?;
        self.binding = None;
        Some(observation)
    }

    fn supports_return(&self, _: &ReturnReconcileRequest) -> bool {
        false
    }

    fn lookup_return(&mut self, _: &ReturnReconcileRequest) -> Option<ReturnProof> {
        None
    }
}
