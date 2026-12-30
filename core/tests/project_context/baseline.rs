//! Synthetic P6 port for standalone tests on 40a0615, which predates the
//! bound API. The registered-facade check never compiles this file.
//! Exercise the original SQLite dedup engine using a scoped fixture purpose
//! as its extra input. Neither production requests nor external ports use
//! that representation. There is no second ledger or in-memory replay map.
use handoff::api::files::DiscloseReference;
use records::compose::SessionPrincipal;
use records::materials::{
    DiscloseOutcome, DisclosePort, DiscloseReply, DiscloseRequest, DiscloseVerdict, PortResult,
};

pub trait BaselineDisclosure {
    fn compose_materials_disclose_reference_bound(
        &self,
        who: &SessionPrincipal,
        now: i64,
        req: &DiscloseReference,
        binding: &str,
        port: &dyn DisclosePort,
    ) -> PortResult<DiscloseOutcome>;
}

impl<P, W> BaselineDisclosure for records::Core<P, W> {
    fn compose_materials_disclose_reference_bound(
        &self,
        who: &SessionPrincipal,
        now: i64,
        req: &DiscloseReference,
        binding: &str,
        port: &dyn DisclosePort,
    ) -> PortResult<DiscloseOutcome> {
        let fixture = DiscloseReference {
            purpose_id: serde_json::json!([req.purpose_id, binding]).to_string(),
            ..req.clone()
        };
        let adapter = FixturePurpose {
            original: &req.purpose_id,
            qualified: &fixture.purpose_id,
            port,
        };
        self.compose_materials_disclose_reference(who, now, &fixture, &adapter)
    }
}

struct FixturePurpose<'a> {
    original: &'a str,
    qualified: &'a str,
    port: &'a dyn DisclosePort,
}

impl FixturePurpose<'_> {
    fn request(&self, req: &DiscloseRequest) -> DiscloseRequest {
        assert_eq!(req.purpose_id, self.qualified);
        DiscloseRequest {
            purpose_id: self.original.into(),
            ..req.clone()
        }
    }
}

impl DisclosePort for FixturePurpose<'_> {
    fn authorize(&self, req: &DiscloseRequest) -> DiscloseVerdict {
        self.port.authorize(&self.request(req))
    }
    fn deliver(&self, req: &DiscloseRequest) -> PortResult<DiscloseReply> {
        self.port.deliver(&self.request(req))
    }
}
