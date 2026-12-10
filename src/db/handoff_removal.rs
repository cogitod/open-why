//! Removes the selected handoff's version chain from the live store.

use super::*;

#[derive(Debug)]
pub struct HandoffRemoved;

impl std::fmt::Display for HandoffRemoved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("this handoff was removed from the store")
    }
}

impl std::error::Error for HandoffRemoved {}

impl Store {
    /// Check an exact scope and record ID without inspecting or returning its former content.
    pub fn was_handoff_removed(&self, scope: &str, id: &str) -> Result<bool> {
        was_handoff_removed_on(&self.conn, scope, id)
    }

    /// Remove the selected current handoff and its earlier versions from this exact scope.
    ///
    /// Returns the number of removed versions, zero for an exact replay, or no result if
    /// the selection is stale or unavailable. This does not edit other stores, backups, or
    /// client transcripts. It does not guarantee forensic erasure of SQLite storage.
    pub fn remove_current_handoff(&self, scope: &str, id: &str) -> Result<Option<usize>> {
        anyhow::ensure!(
            !scope.trim().is_empty()
                && scope.len() <= MAX_COMMIT_LINK_SCOPE_BYTES
                && !scope.chars().any(char::is_control)
                && !id.trim().is_empty()
                && id.len() <= MAX_COMMIT_LINK_RECORD_ID_BYTES
                && !id.chars().any(char::is_control),
            "scope and handoff id must be bounded and explicit"
        );
        crate::privacy::check(&(scope, id))?;
        self.verify_file()?;
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        if handoff_removed_in_scope(&tx, scope, id)? {
            return Ok(Some(0));
        }
        let versions = handoff_versions(&tx, scope, id)?;
        if versions.is_empty() {
            return Ok(None);
        }
        for (version, _, _) in &versions {
            anyhow::ensure!(
                matches!(
                    Self::evidence_identity_on(&tx, version, scope)?,
                    EvidenceIdentityResolution::Ok { .. }
                ),
                "handoff evidence changed before removal"
            );
            tx.execute(
                "INSERT INTO forgotten_handoffs(id,scope) VALUES (?1,?2)",
                params![version, scope],
            )?;
            tx.execute(
                "DELETE FROM decision_git_refs WHERE decision_id=?1",
                [version],
            )?;
            tx.execute("DELETE FROM feedback_log WHERE memory_id=?1", [version])?;
            anyhow::ensure!(
                tx.execute(
                    "DELETE FROM decisions WHERE id=?1 AND scope=?2",
                    params![version, scope],
                )? == 1,
                "selected handoff version changed during removal"
            );
        }
        self.verify_file()?;
        tx.commit()?;
        Ok(Some(versions.len()))
    }
}

pub(super) fn was_handoff_removed_on(conn: &Connection, scope: &str, id: &str) -> Result<bool> {
    let schema: u32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if schema == 1 {
        return Ok(false);
    }
    handoff_removed_in_scope(conn, scope, id)
}

pub(super) fn handoff_removed_in_scope(conn: &Connection, scope: &str, id: &str) -> Result<bool> {
    Ok(conn
        .prepare_cached("SELECT 1 FROM forgotten_handoffs WHERE id=?1 AND scope=?2")?
        .exists(params![id, scope])?)
}

fn handoff_versions(
    conn: &Connection,
    scope: &str,
    id: &str,
) -> Result<Vec<(String, String, String)>> {
    let mut stmt = conn.prepare(
        "WITH RECURSIVE versions(id) AS (
            SELECT id FROM decisions
             WHERE id=?1 AND scope=?2 AND kind='handoff' AND superseded_by IS NULL
            UNION
            SELECT previous.id FROM decisions AS previous
             JOIN versions ON previous.superseded_by=versions.id
            LIMIT ?3
         )
         SELECT decisions.id, decisions.scope, decisions.kind FROM versions
          JOIN decisions ON decisions.id=versions.id",
    )?;
    let versions = stmt
        .query_map(params![id, scope, MAX_SUPERSESSION_CHAIN + 1], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<rusqlite::Result<Vec<(String, String, String)>>>()?;
    anyhow::ensure!(
        versions.len() <= MAX_SUPERSESSION_CHAIN
            && versions
                .iter()
                .all(|(_, candidate_scope, kind)| candidate_scope == scope && kind == "handoff"),
        "handoff chain is outside the removal boundary"
    );
    Ok(versions)
}
