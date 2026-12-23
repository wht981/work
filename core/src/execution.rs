//! Trusted simulation entry. No grant, execution or reconciliation command is registered in the WebView.
use anyhow::{ensure, Result};
use handoff::{Config, Pool, Request};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Denied,
    Conflict,
    Revoked,
    Expired,
    Stale,
    Busy,
    NotSent,
    Unknown,
    Accepted(String),
}

fn existing(db: &Connection, r: &Request) -> Result<Option<Outcome>> {
    let value: Option<(String, Option<String>,String)> = db
        .query_row(
            "SELECT request, external_id, state FROM attempts LEFT JOIN receipts USING(id) WHERE id=?",
            [&r.id],
            |row| Ok((row.get(0)?, row.get(1)?,row.get(2)?)),
        )
        .optional()?;
    let json = serde_json::to_string(r)?;
    Ok(value.map(|(old, id, state)| {
        if old != json {
            Outcome::Conflict
        } else if state == "not_sent" {
            Outcome::NotSent
        } else {
            id.map_or(Outcome::Unknown, Outcome::Accepted)
        }
    }))
}
fn receipt(db: &mut Connection, r: &Request, id: Option<String>) -> Result<Outcome> {
    let Some(id) = id.filter(|s| !s.trim().is_empty()) else {
        return Ok(Outcome::Unknown);
    };
    let tx = db.transaction()?;
    tx.execute("INSERT INTO receipts VALUES(?,?)", params![r.id, id])?;
    tx.execute("UPDATE attempts SET state='accepted' WHERE id=?", [&r.id])?;
    tx.commit()?;
    Ok(Outcome::Accepted(id))
}
impl<P: Pool, W: handoff::Connection> crate::Core<P, W> {
    // Only isolated snapshot checks can be approved by the trusted test harness.
    pub fn mock_approve(&self, r: &Request, expires: i64) -> Result<()> {
        let mut allowed = handoff::sample().request;
        allowed.id = r.id.clone();
        ensure!(
            !r.id.trim().is_empty() && r == &allowed,
            "unsupported scope"
        );
        self.db.execute(
            "INSERT INTO grants VALUES(?,?,1,?,0,0)",
            params![r.id, serde_json::to_string(r)?, expires],
        )?;
        Ok(())
    }
    pub fn revoke(&self, id: &str) -> Result<()> {
        self.db.execute(
            "UPDATE grants SET revoked=1,revision=revision+1 WHERE id=?",
            [id],
        )?;
        Ok(())
    }
    pub fn dispatch(&mut self, r: &Request, now: i64) -> Result<Outcome> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(outcome) = existing(&tx, r)? {
            return Ok(outcome);
        }
        let grant = tx
            .query_row(
                "SELECT request,revision,expires,revoked,spent FROM grants WHERE id=?",
                [&r.id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, bool>(3)?,
                        row.get::<_, bool>(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((bound, revision, expires, revoked, spent)) = grant else {
            return Ok(Outcome::Denied);
        };
        if bound != serde_json::to_string(r)? {
            return Ok(Outcome::Conflict);
        }
        if revoked {
            return Ok(Outcome::Revoked);
        }
        if spent {
            return Ok(Outcome::Denied);
        }
        if now >= expires {
            return Ok(Outcome::Expired);
        }
        if !tx
            .prepare("SELECT 1 FROM tasks WHERE id=? AND current_version=?")?
            .exists(params![r.target, r.version])?
        {
            return Ok(Outcome::Stale);
        }
        let writer = serde_json::to_string(&(&r.source, &r.account, &r.profile, &r.thread))?;
        if tx
            .prepare("SELECT 1 FROM attempts WHERE writer=? AND state IN ('unknown','accepted')")?
            .exists([&writer])?
        {
            return Ok(Outcome::Busy);
        }
        ensure!(
            tx.execute(
                "UPDATE grants SET spent=1 WHERE id=? AND revision=? AND spent=0 AND revoked=0",
                params![r.id, revision]
            )? == 1,
            "grant"
        );
        // Lose the process anywhere after commit and recovery can only query this attempt.
        tx.execute(
            "INSERT INTO attempts VALUES(?,?,?,?,'unknown',NULL)",
            params![r.id, bound, writer, revision],
        )?;
        tx.commit()?;
        let cfg = Config {
            account: r.account.clone(),
            profile: r.profile.clone(),
            launch: "fixture-v1".into(),
        };
        let Some(lease) = self.pool.acquire(cfg) else {
            // No send was possible. Preserve the spent grant and the original
            // result, releasing only this writer. A crash before this update
            // remains unknown and must never be automatically retried.
            let changed = self.db.execute(
                "UPDATE attempts SET state='not_sent' WHERE id=? AND state='unknown' AND lease IS NULL",
                [&r.id],
            )?;
            ensure!(changed == 1, "attempt");
            return Ok(Outcome::NotSent);
        };
        let result = (|| {
            self.db.execute(
                "UPDATE attempts SET lease=? WHERE id=?",
                params![serde_json::to_string(&lease)?, r.id],
            )?;
            receipt(&mut self.db, r, self.wire.send(&lease, r))
        })();
        self.pool.release(&lease);
        result
    }
    pub fn reconcile(&mut self, r: &Request, now: i64) -> Result<Outcome> {
        match existing(&self.db, r)? {
            Some(Outcome::Unknown)
                if self
                    .db
                    .prepare("SELECT 1 FROM grants WHERE id=? AND revoked=0 AND expires>?")?
                    .exists(params![r.id, now])? =>
            {
                receipt(&mut self.db, r, self.wire.lookup(r))
            }
            other => Ok(other.unwrap_or(Outcome::Denied)),
        }
    }
}
