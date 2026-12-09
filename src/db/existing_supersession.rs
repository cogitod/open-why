//! Retiring a current record in favour of another record that already exists in its scope.

use super::*;
use crate::store::{
    ExistingSupersessionError, ExistingSupersessionErrorCode as Code, ExistingSupersessionOutcome,
};

struct LifecycleState {
    scope: String,
    superseded_by: Option<String>,
    valid_from: Option<String>,
    valid_until: Option<String>,
}

fn refuse(code: Code) -> anyhow::Error {
    ExistingSupersessionError { code }.into()
}

fn lifecycle_state_on(conn: &Connection, id: &str) -> Result<Option<LifecycleState>> {
    Ok(conn
        .query_row(
            "SELECT scope,superseded_by,valid_from,valid_until FROM decisions WHERE id=?1",
            params![id],
            |row| {
                Ok(LifecycleState {
                    scope: row.get(0)?,
                    superseded_by: row.get(1)?,
                    valid_from: row.get(2)?,
                    valid_until: row.get(3)?,
                })
            },
        )
        .optional()?)
}

impl Store {
    /// Retire `predecessor_id` in favour of `successor_id`, a record that already exists.
    ///
    /// Both records must belong to `scope`. The successor must be current: not superseded,
    /// without an expiry, and already valid. The predecessor must be current too, unless it
    /// already names this exact successor, which is an inert replay. A request that would
    /// make the successor's history lead back to the predecessor is refused as a cycle.
    /// Refusals are [`ExistingSupersessionError`] and write nothing. The retirement time
    /// follows the same point-in-time rule as `capture(.., supersedes)`.
    pub fn supersede_with_existing(
        &self,
        scope: &str,
        predecessor_id: &str,
        successor_id: &str,
    ) -> Result<ExistingSupersessionOutcome> {
        if [scope, predecessor_id, successor_id]
            .iter()
            .any(|value| value.trim().is_empty() || value.len() > MAX_COMMIT_LINK_RECORD_ID_BYTES)
        {
            return Err(refuse(Code::InvalidRequest));
        }
        crate::privacy::check(&(scope, predecessor_id, successor_id))?;
        if predecessor_id == successor_id {
            return Err(refuse(Code::SameRecord));
        }
        let now = now_epoch();
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let predecessor =
            lifecycle_state_on(&tx, predecessor_id)?.ok_or(refuse(Code::PredecessorNotFound))?;
        let successor =
            lifecycle_state_on(&tx, successor_id)?.ok_or(refuse(Code::SuccessorNotFound))?;
        if predecessor.scope != scope || successor.scope != scope {
            return Err(refuse(Code::CrossScope));
        }
        for id in [predecessor_id, successor_id] {
            let row = Self::record_digest_row_in_scope_on(&tx, id, scope)?
                .context("scoped record disappeared inside its transaction")?;
            ensure_exact_record_replay(&row, &row)?;
        }
        if predecessor.superseded_by.as_deref() == Some(successor_id) {
            tx.rollback()?;
            return Ok(ExistingSupersessionOutcome::AlreadySuperseded {
                valid_until: predecessor.valid_until,
            });
        }
        if let Err(error) = ensure_acyclic_retirement_on(&tx, successor_id, predecessor_id, scope) {
            return Err(if error.is::<SupersessionCycle>() {
                refuse(Code::Cycle)
            } else {
                error
            });
        }
        let not_yet_valid = |valid_from: &Option<String>| {
            valid_from
                .as_deref()
                .is_some_and(|value| iso_to_epoch(value).is_none_or(|epoch| epoch > now))
        };
        if successor.superseded_by.is_some()
            || successor.valid_until.is_some()
            || not_yet_valid(&successor.valid_from)
        {
            return Err(refuse(Code::SuccessorNotCurrent));
        }
        if predecessor.superseded_by.is_some() || predecessor.valid_until.is_some() {
            return Err(refuse(Code::PredecessorNotCurrent));
        }
        let retirement = pending_retirement_time_on(&tx, predecessor_id, scope, successor_id, now)?
            .context("current predecessor has no pending retirement")?;
        let changed = tx.execute(
            "UPDATE decisions SET superseded_by=?1, valid_until=?2
             WHERE id=?3 AND scope=?4 AND superseded_by IS NULL
               AND valid_from IS ?5 AND valid_until IS ?6",
            params![
                successor_id,
                retirement.retirement_at,
                predecessor_id,
                scope,
                retirement.expected_valid_from,
                retirement.expected_valid_until
            ],
        )?;
        if changed != 1 {
            return Err(SupersessionConflict.into());
        }
        tx.commit()?;
        Ok(ExistingSupersessionOutcome::Superseded {
            valid_until: retirement.retirement_at,
        })
    }
}
