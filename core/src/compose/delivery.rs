use super::SessionPrincipal;
use crate::delivery::DeliveryApi;
use handoff::api::code;
use handoff::api::ApiError;

impl<P, W> crate::Core<P, W> {
    pub fn compose_delivery_read(
        &self,
        session: &SessionPrincipal,
        input: &handoff::api::delivery::ReadDeliveries,
    ) -> Result<crate::delivery::DeliverySnapshot, ApiError> {
        session.require("read")?;
        let api = DeliveryApi::new(&session.user_id);
        api.read_deliveries(&self.db, &session.delivery_access(), input)
    }

    pub fn compose_delivery_register(
        &mut self,
        session: &SessionPrincipal,
        clock: &dyn crate::delivery::Clock,
        input: &handoff::api::delivery::RegisterDelivery,
    ) -> Result<crate::delivery::RegisterDeliveryOutcome, ApiError> {
        session.require("write")?;
        if session.actor_kind != "user" || session.actor_id != session.user_id {
            return Err(ApiError::new(
                code::NOT_PERMITTED,
                "Bot 不能登记交付。",
                None,
                &["由本人登记"],
            ));
        }
        let api = DeliveryApi::new(&session.user_id);
        api.register_delivery(&mut self.db, &session.delivery_access(), clock, input)
    }

    pub fn compose_delivery_link_evidence(
        &mut self,
        session: &SessionPrincipal,
        clock: &dyn crate::delivery::Clock,
        source: &dyn crate::delivery::EvidenceSource,
        input: &handoff::api::delivery::LinkEvidence,
    ) -> Result<crate::delivery::LinkEvidenceOutcome, ApiError> {
        session.require("write")?;
        session.require("external_read")?;
        let api = DeliveryApi::new(&session.user_id);
        api.link_evidence(
            &mut self.db,
            &session.delivery_access(),
            clock,
            source,
            input,
        )
    }

    pub fn compose_delivery_decision(
        &mut self,
        session: &SessionPrincipal,
        clock: &dyn crate::delivery::Clock,
        input: &handoff::api::delivery::RecordDecision,
    ) -> Result<crate::delivery::RecordDecisionOutcome, ApiError> {
        session.require("write")?;
        if session.actor_kind != "user" || session.actor_id != session.user_id {
            return Err(ApiError::new(
                code::NOT_PERMITTED,
                "只有本人可以记录判断，Bot/Director 不得代批。",
                None,
                &["由本人判断"],
            ));
        }
        let api = DeliveryApi::new(&session.user_id);
        api.record_decision(&mut self.db, &session.delivery_access(), clock, input)
    }
}
