//! Lists exact scopes containing records without ranking their contents.

use super::*;

impl Store {
    /// List up to 100 distinct record scopes in byte order after an exclusive cursor.
    /// Historical records count so archive browsers can still find them.
    pub fn record_scopes_after(&self, after: Option<&str>, limit: usize) -> Result<Vec<String>> {
        self.verify_file()?;
        let mut statement = self.conn.prepare_cached(
            "SELECT DISTINCT scope FROM decisions WHERE scope > ?1
             ORDER BY scope LIMIT ?2",
        )?;
        let rows = statement
            .query_map(params![after.unwrap_or(""), limit.min(100) as u32], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        self.verify_file()?;
        Ok(rows)
    }
}
