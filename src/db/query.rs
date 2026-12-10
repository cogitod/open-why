use super::*;

pub(super) const CURRENT_AT_SQL: &str = " AND d.superseded_by IS NULL
    AND (d.valid_from IS NULL OR unixepoch(d.valid_from) <= ?)
    AND (d.valid_until IS NULL OR unixepoch(d.valid_until) > ?)";

pub(super) const RECORDED_DATE_RANGE_SQL: &str = " AND date(d.date) >= ? AND date(d.date) < ?";

pub(super) fn exact_scope_clause(scopes: Option<&[&str]>) -> String {
    scopes.map_or_else(String::new, |scopes| {
        let placeholders = vec!["?"; scopes.len()].join(",");
        format!(" AND d.scope IN ({placeholders})")
    })
}

impl Store {
    /// Search active decisions across scopes and hybrid-rank them. `kinds` is an optional
    /// type facet (`decision`/`fact`/`reference`/…); an empty slice applies no facet.
    pub fn search(
        &self,
        query: &str,
        scopes: &[&str],
        kinds: &[String],
        limit: usize,
    ) -> Result<Vec<Decision>> {
        self.search_with(query, scopes, kinds, limit, false)
    }

    /// `search` with supersession control. `include_superseded` relaxes the active-only filter so
    /// retired decisions surface too, providing the historical arm of "what changed and why".
    pub fn search_with(
        &self,
        query: &str,
        scopes: &[&str],
        kinds: &[String],
        limit: usize,
        include_superseded: bool,
    ) -> Result<Vec<Decision>> {
        Ok(self
            .search_records_with(query, scopes, kinds, limit, include_superseded)?
            .into_iter()
            .map(|record| Decision {
                sha: record.commit_sha,
                author: record.author,
                date: record.date,
                updated_at: record.updated_at,
                subject: record.title,
                body: record.content,
                source: record.source,
                importance: record.importance,
                kind: record.kind,
                access_count: record.access_count,
                effectiveness: record.effectiveness,
                embedding: record.embedding,
            })
            .collect())
    }

    /// Run the FTS5 lexical query (narrow-then-broad over quoted terms) and return the matched
    /// rowids ordered by `bm25(decisions_fts, 0, 10, 5, 1)`.
    pub(super) fn lexical_rowids(
        &self,
        query: &str,
        scopes: Option<&[&str]>,
        kinds: &[String],
        limit: usize,
        current_at: Option<i64>,
        recorded_range: Option<(&str, &str)>,
    ) -> Result<Vec<i64>> {
        let terms = crate::search::tokenize(query);
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let quoted: Vec<String> = terms
            .iter()
            .map(|t| format!("\"{}\"", t.replace('"', "")))
            .collect();
        let narrow_floor = limit.min(5);
        let overfetch = limit.saturating_mul(10).max(limit);

        let validity = current_at.map_or("", |_| CURRENT_AT_SQL);
        let scope_clause = exact_scope_clause(scopes);
        let kind_clause = if kinds.is_empty() {
            String::new()
        } else {
            format!(" AND d.kind IN ({})", vec!["?"; kinds.len()].join(","))
        };
        let recorded_clause = recorded_range.map_or("", |_| RECORDED_DATE_RANGE_SQL);
        let sql = format!(
            "SELECT d.rowid FROM decisions_fts
             JOIN decisions d ON d.rowid = decisions_fts.rowid
             WHERE decisions_fts MATCH ?1{validity}{scope_clause}{kind_clause}{recorded_clause}
             ORDER BY bm25(decisions_fts, 0, 10, 5, 1)
             LIMIT ?"
        );

        let run = |match_expr: &str| -> Result<Vec<i64>> {
            let mut stmt = self.conn.prepare(&sql)?;
            let mut params: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
            params.push(Box::new(match_expr.to_string()));
            if let Some(at) = current_at {
                params.extend([Box::new(at) as Box<dyn rusqlite::ToSql>, Box::new(at)]);
            }
            for s in scopes.unwrap_or_default() {
                params.push(Box::new((*s).to_string()));
            }
            for k in kinds {
                params.push(Box::new(k.clone()));
            }
            if let Some((from, before)) = recorded_range {
                params.push(Box::new(from.to_string()));
                params.push(Box::new(before.to_string()));
            }
            params.push(Box::new(overfetch as i64));
            let refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|b| b.as_ref()).collect();
            let rows = stmt.query_map(refs.as_slice(), |r| r.get::<_, i64>(0))?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        };

        if quoted.len() > 1 {
            let narrow = run(&quoted.join(" AND "))?;
            if narrow.len() >= narrow_floor {
                return Ok(narrow);
            }
            return run(&format!("({})", quoted.join(" OR ")));
        }
        run(&quoted.join(" OR "))
    }

    pub fn get(&self, id: &str) -> Result<Option<Decision>> {
        Ok(self
            .conn
            .query_row(
                "SELECT kind,title,content,importance,source,author,commit_sha,date
                 FROM decisions WHERE id=?1 AND superseded_by IS NULL
                   AND (valid_from IS NULL OR unixepoch(valid_from) <= unixepoch('now'))
                   AND (valid_until IS NULL OR unixepoch(valid_until) > unixepoch('now'))",
                params![id],
                |r| {
                    Ok(Decision {
                        kind: r.get(0)?,
                        subject: r.get(1)?,
                        body: r.get(2)?,
                        importance: r.get(3)?,
                        source: r.get(4)?,
                        author: r.get(5)?,
                        sha: r.get(6)?,
                        date: r.get(7)?,
                        ..Decision::default()
                    })
                },
            )
            .optional()?)
    }
}
