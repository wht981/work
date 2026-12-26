use crate::coordination::store::returns;
use handoff::api::execution::{ReturnToolResult, ToolReturn};

// The dispatch side alone checks the route, environment and disclosure permit.
// Both the frozen request and the persisted mirror identify the same result.
pub(super) struct Target<'a> {
    run: &'a str,
    call: &'a str,
    review: &'a str,
    delivery: &'a str,
    version: &'a str,
}

impl<'a> From<&'a ReturnToolResult> for Target<'a> {
    fn from(req: &'a ReturnToolResult) -> Self {
        Self {
            run: &req.run_id,
            call: &req.call_id,
            review: &req.review_run_id,
            delivery: &req.delivery_id,
            version: &req.version,
        }
    }
}

impl<'a> From<&'a returns::ReturnRow> for Target<'a> {
    fn from(row: &'a returns::ReturnRow) -> Self {
        Self {
            run: &row.run_id,
            call: &row.call_id,
            review: &row.review_run_id,
            delivery: &row.delivery_id,
            version: &row.version,
        }
    }
}

impl Target<'_> {
    pub(super) fn matches(&self, result: &ToolReturn) -> bool {
        self.run == result.run_id
            && self.call == result.call_id
            && self.review == result.review_run_id
            && self.delivery == result.delivery_id
            && self.version == result.version
    }
}
