use super::SessionPrincipal;
use crate::delivery::{Clock, DeliveryApi, SystemClock};
use handoff::api::code;
use handoff::api::ApiError;

// Use the same trusted instant for authorization and the recorded facts.
struct DeliveryTime(String);

impl Clock for DeliveryTime {
    fn now(&self) -> String {
        self.0.clone()
    }
}

impl<P, W> crate::Core<P, W> {
    // Check the current session before any domain call, including journal replay.
    fn delivery_time(
        &self,
        session: &SessionPrincipal,
        clock: &dyn Clock,
    ) -> Result<DeliveryTime, ApiError> {
        if session.grant_revision < 1 {
            return Err(ApiError::new(
                code::NOT_PERMITTED,
                "交付会话授权修订无效。",
                None,
                &["重新核实授权"],
            ));
        }
        let at = clock.now();
        let invalid = || ApiError::new(code::INVALID, "无法核实交付时刻。", None, &[]);
        let (local, tail) = at.split_at_checked(19).ok_or_else(invalid)?;
        // Grants expire at whole seconds. Drop fractions before SQLite can
        // round the final fraction of a valid second up to the deadline.
        let zone = if let Some(fraction) = tail.strip_prefix('.') {
            let zone = fraction.trim_start_matches(|c: char| c.is_ascii_digit());
            if zone.len() == fraction.len() {
                return Err(invalid());
            }
            zone
        } else {
            tail
        };
        if !matches!(zone.as_bytes(), b"Z" | [b'+' | b'-', _, _, b':', _, _]) {
            return Err(invalid());
        }
        let now: i64 = self
            .db
            .query_row(
                "SELECT unixepoch(?1 || ?2)
                 WHERE strftime('%Y-%m-%dT%H:%M:%S', ?1, '+0 seconds') = ?1",
                [local, zone],
                |row| row.get(0),
            )
            .map_err(|_| invalid())?;
        if now >= session.grant_expires_at {
            return Err(ApiError::new(
                code::AUTHORIZATION_EXPIRED,
                "交付会话授权已过期。",
                None,
                &["重新核实授权"],
            ));
        }
        Ok(DeliveryTime(at))
    }

    pub fn compose_delivery_read(
        &self,
        session: &SessionPrincipal,
        input: &handoff::api::delivery::ReadDeliveries,
    ) -> Result<crate::delivery::DeliverySnapshot, ApiError> {
        session.require("read")?;
        self.delivery_time(session, &SystemClock)?;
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
        let at = self.delivery_time(session, clock)?;
        let api = DeliveryApi::new(&session.user_id);
        api.register_delivery(&mut self.db, &session.delivery_access(), &at, input)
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
        let at = self.delivery_time(session, clock)?;
        let api = DeliveryApi::new(&session.user_id);
        api.link_evidence(&mut self.db, &session.delivery_access(), &at, source, input)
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
        let at = self.delivery_time(session, clock)?;
        let api = DeliveryApi::new(&session.user_id);
        api.record_decision(&mut self.db, &session.delivery_access(), &at, input)
    }
}
