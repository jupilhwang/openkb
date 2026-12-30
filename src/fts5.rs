/// SQLite FTS5 full-text search with dual tables (trigram + porter).
///
/// Ported from Python `fts5.py`. Uses two FTS5 virtual tables for
/// complementary search strategies, fused via mini-RRF.
use std::collections::HashMap;

use rusqlite::Connection;

use crate::error::{OpenkbError, Result};
use crate::types::{SearchResult, RRF_K};

/// SQLite FTS5 search engine with trigram and porter-stemmed tables.
///
/// The `table_prefix` allows multiple instances to share a single database
/// (e.g., `""` for documents, `"mem_"` for memory blocks).
#[derive(Debug)]
pub struct FTS5Search {
    tbl_docs: String,
    tbl_fts: String,
    tbl_porter: String,
    tokenizer: String,
}

impl FTS5Search {
    /// Create a new FTS5 search engine with the given table prefix.
    ///
    /// # Errors
    /// Returns an error if `table_prefix` contains invalid characters.
    /// Only alphanumeric characters and underscores are allowed.
    pub fn new(table_prefix: &str) -> Result<Self> {
        // Validate prefix: only alphanumeric and underscore allowed
        if !table_prefix
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_')
        {
            return Err(OpenkbError::Config(format!(
                "invalid table prefix '{}': only alphanumeric and underscore allowed",
                table_prefix
            )));
        }

        Ok(Self {
            tbl_docs: format!("{table_prefix}documents"),
            tbl_fts: format!("{table_prefix}documents_fts"),
            tbl_porter: format!("{table_prefix}docs_porter"),
            tokenizer: String::from("trigram"),
        })
    }

    /// Initialize FTS5 tables in the given connection.
    ///
    /// Creates the metadata table, trigram FTS5 table (with unicode61 fallback),
    /// and porter-stemmed FTS5 table.
    pub fn init_tables(&mut self, conn: &Connection) -> Result<()> {
        // Wait on contended locks (SQLITE_BUSY) rather than relying on the
        // caller / rusqlite default — mirrors EventStore::open.
        conn.busy_timeout(std::time::Duration::from_secs(30))?;
        conn.execute_batch("PRAGMA journal_mode=WAL;")?;

        // Metadata table
        conn.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS {} (
                id TEXT PRIMARY KEY,
                path TEXT NOT NULL DEFAULT '',
                content TEXT NOT NULL,
                indexed_at INTEGER NOT NULL DEFAULT 0,
                modified_at INTEGER NOT NULL DEFAULT 0,
                content_type TEXT NOT NULL DEFAULT ''
            )",
            self.tbl_docs
        ))?;

        // Try trigram tokenizer; fall back to unicode61
        let trigram_sql = format!(
            "CREATE VIRTUAL TABLE IF NOT EXISTS {} USING fts5(id UNINDEXED, content, tokenize='trigram')",
            self.tbl_fts
        );
        match conn.execute_batch(&trigram_sql) {
            Ok(()) => {
                self.tokenizer = String::from("trigram");
            }
            Err(_) => {
                let unicode_sql = format!(
                    "CREATE VIRTUAL TABLE IF NOT EXISTS {} USING fts5(id UNINDEXED, content, tokenize='unicode61')",
                    self.tbl_fts
                );
                conn.execute_batch(&unicode_sql)?;
                self.tokenizer = String::from("unicode61");
            }
        }

        // Porter stemming table
        conn.execute_batch(&format!(
            "CREATE VIRTUAL TABLE IF NOT EXISTS {} USING fts5(doc_id UNINDEXED, title, content, tokenize='porter unicode61')",
            self.tbl_porter
        ))?;

        Ok(())
    }

    /// Upsert a document into all three tables.
    pub fn upsert(
        &self,
        conn: &Connection,
        id: &str,
        content: &str,
        path: &str,
        modified_at: i64,
        content_type: &str,
    ) -> Result<()> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);

        // Remove old FTS entries to avoid duplicates
        conn.execute(
            &format!("DELETE FROM {} WHERE id = ?1", self.tbl_fts),
            rusqlite::params![id],
        )?;
        conn.execute(
            &format!("DELETE FROM {} WHERE doc_id = ?1", self.tbl_porter),
            rusqlite::params![id],
        )?;

        // Upsert metadata
        conn.execute(
            &format!(
                "INSERT INTO {} (id, path, content, indexed_at, modified_at, content_type)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(id) DO UPDATE SET
                     path=excluded.path,
                     content=excluded.content,
                     indexed_at=excluded.indexed_at,
                     modified_at=excluded.modified_at,
                     content_type=excluded.content_type",
                self.tbl_docs
            ),
            rusqlite::params![id, path, content, now, modified_at, content_type],
        )?;

        // Insert into trigram FTS
        conn.execute(
            &format!("INSERT INTO {} (id, content) VALUES (?1, ?2)", self.tbl_fts),
            rusqlite::params![id, content],
        )?;

        // Insert into porter FTS
        let title = path.rsplit('/').next().unwrap_or("");
        conn.execute(
            &format!(
                "INSERT INTO {} (doc_id, title, content) VALUES (?1, ?2, ?3)",
                self.tbl_porter
            ),
            rusqlite::params![id, title, content],
        )?;

        Ok(())
    }

    /// Delete a document from all three tables.
    pub fn delete(&self, conn: &Connection, id: &str) -> Result<()> {
        conn.execute(
            &format!("DELETE FROM {} WHERE id = ?1", self.tbl_fts),
            rusqlite::params![id],
        )?;
        conn.execute(
            &format!("DELETE FROM {} WHERE doc_id = ?1", self.tbl_porter),
            rusqlite::params![id],
        )?;
        conn.execute(
            &format!("DELETE FROM {} WHERE id = ?1", self.tbl_docs),
            rusqlite::params![id],
        )?;
        Ok(())
    }

    /// Search both FTS5 tables and fuse results via mini-RRF.
    pub fn search(
        &self,
        conn: &Connection,
        query: &str,
        limit: usize,
    ) -> Result<Vec<SearchResult>> {
        self.search_filtered(conn, query, limit, None)
    }

    pub fn search_filtered(
        &self,
        conn: &Connection,
        query: &str,
        limit: usize,
        allowed: Option<&std::collections::HashSet<String>>,
    ) -> Result<Vec<SearchResult>> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }

        let fetch_limit = if allowed.is_some() {
            usize::MAX / 4
        } else {
            limit * 3
        };
        let trigram_results = self.search_trigram(conn, query, fetch_limit, allowed);
        let porter_results = self.search_porter(conn, query, fetch_limit, allowed);

        let mut fused = Self::mini_rrf(&trigram_results, &porter_results);
        fused.truncate(limit);
        Ok(fused)
    }

    /// Return the active tokenizer name ("trigram" or "unicode61").
    pub fn tokenizer(&self) -> &str {
        &self.tokenizer
    }

    // -- Private search helpers -----------------------------------------------

    fn search_trigram(
        &self,
        conn: &Connection,
        query: &str,
        limit: usize,
        allowed: Option<&std::collections::HashSet<String>>,
    ) -> Vec<SearchResult> {
        let escaped = query.replace('"', "\"\"");
        let match_query = format!("\"{}\"", escaped);

        let sql = format!(
            "SELECT id, rank FROM {} WHERE {} MATCH ?1 ORDER BY rank LIMIT ?2",
            self.tbl_fts, self.tbl_fts
        );

        let result = conn.prepare(&sql).and_then(|mut stmt| {
            let rows = stmt.query_map(rusqlite::params![match_query, i64::MAX], |row| {
                let id: String = row.get(0)?;
                let rank: f64 = row.get(1)?;
                Ok(SearchResult {
                    id,
                    score: if rank < 0.0 { -rank } else { rank },
                    content: String::new(),
                    path: String::new(),
                })
            })?;
            let mut out = Vec::new();
            for row in rows {
                let r = row?;
                if allowed.is_some_and(|a| !a.contains(&r.id)) {
                    continue;
                }
                out.push(r);
                if out.len() >= limit {
                    break;
                }
            }
            Ok(out)
        });

        result.unwrap_or_default()
    }

    fn search_porter(
        &self,
        conn: &Connection,
        query: &str,
        limit: usize,
        allowed: Option<&std::collections::HashSet<String>>,
    ) -> Vec<SearchResult> {
        let sql = format!(
            "SELECT doc_id, rank FROM {} WHERE {} MATCH ?1 ORDER BY rank LIMIT ?2",
            self.tbl_porter, self.tbl_porter
        );

        let result = conn.prepare(&sql).and_then(|mut stmt| {
            let rows = stmt.query_map(rusqlite::params![query, i64::MAX], |row| {
                let id: String = row.get(0)?;
                let rank: f64 = row.get(1)?;
                Ok(SearchResult {
                    id,
                    score: if rank < 0.0 { -rank } else { rank },
                    content: String::new(),
                    path: String::new(),
                })
            })?;
            let mut out = Vec::new();
            for row in rows {
                let r = row?;
                if allowed.is_some_and(|a| !a.contains(&r.id)) {
                    continue;
                }
                out.push(r);
                if out.len() >= limit {
                    break;
                }
            }
            Ok(out)
        });

        result.unwrap_or_default()
    }

    /// Fuse two ranked result lists using Reciprocal Rank Fusion.
    fn mini_rrf(list_a: &[SearchResult], list_b: &[SearchResult]) -> Vec<SearchResult> {
        let mut rrf_scores: HashMap<String, f64> = HashMap::new();

        for (rank, result) in list_a.iter().enumerate() {
            *rrf_scores.entry(result.id.clone()).or_insert(0.0) +=
                1.0 / (RRF_K + rank as f64 + 1.0);
        }
        for (rank, result) in list_b.iter().enumerate() {
            *rrf_scores.entry(result.id.clone()).or_insert(0.0) +=
                1.0 / (RRF_K + rank as f64 + 1.0);
        }

        let mut ranked: Vec<(String, f64)> = rrf_scores.into_iter().collect();
        ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

        ranked
            .into_iter()
            .map(|(id, score)| SearchResult {
                id,
                score,
                content: String::new(),
                path: String::new(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::OpenkbError;

    fn setup_db() -> Connection {
        Connection::open_in_memory().expect("in-memory db")
    }

    #[test]
    fn new_rejects_invalid_prefix_with_semicolon() {
        let result = FTS5Search::new("bad;prefix");
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(matches!(err, OpenkbError::Config(_)));
    }

    #[test]
    fn new_rejects_invalid_prefix_with_quotes() {
        let result = FTS5Search::new("bad'prefix");
        assert!(result.is_err());
    }

    #[test]
    fn new_rejects_invalid_prefix_with_dash() {
        let result = FTS5Search::new("bad-prefix");
        assert!(result.is_err());
    }

    #[test]
    fn new_accepts_valid_alphanumeric_prefix() {
        let result = FTS5Search::new("valid_prefix123");
        assert!(result.is_ok());
        let fts = result.unwrap();
        assert_eq!(fts.tbl_docs, "valid_prefix123documents");
    }

    #[test]
    fn new_accepts_empty_prefix() {
        let result = FTS5Search::new("");
        assert!(result.is_ok());
        let fts = result.unwrap();
        assert_eq!(fts.tbl_docs, "documents");
    }

    #[test]
    fn table_creation() {
        let conn = setup_db();
        let mut fts = FTS5Search::new("").expect("valid prefix");
        fts.init_tables(&conn).expect("init_tables");

        // Verify metadata table exists
        let count: i64 = conn
            .query_row("SELECT count(*) FROM documents", [], |row| row.get(0))
            .expect("query documents table");
        assert_eq!(count, 0);
    }

    #[test]
    fn table_creation_with_prefix() {
        let conn = setup_db();
        let mut fts = FTS5Search::new("mem_").expect("valid prefix");
        fts.init_tables(&conn).expect("init_tables");

        let count: i64 = conn
            .query_row("SELECT count(*) FROM mem_documents", [], |row| row.get(0))
            .expect("query mem_documents table");
        assert_eq!(count, 0);
    }

    #[test]
    fn upsert_and_search() {
        let conn = setup_db();
        let mut fts = FTS5Search::new("").expect("valid prefix");
        fts.init_tables(&conn).expect("init_tables");

        fts.upsert(
            &conn,
            "doc1",
            "hello world programming",
            "/test.md",
            1000,
            "",
        )
        .expect("upsert");

        let results = fts.search(&conn, "hello", 5).expect("search");
        assert!(!results.is_empty());
        assert_eq!(results[0].id, "doc1");
    }

    #[test]
    fn delete_and_verify_removal() {
        let conn = setup_db();
        let mut fts = FTS5Search::new("").expect("valid prefix");
        fts.init_tables(&conn).expect("init_tables");

        fts.upsert(&conn, "doc1", "hello world", "/test.md", 1000, "")
            .expect("upsert");
        fts.delete(&conn, "doc1").expect("delete");

        let results = fts.search(&conn, "hello", 5).expect("search");
        assert!(results.is_empty());
    }

    #[test]
    fn mini_rrf_fusion() {
        let list_a = vec![
            SearchResult {
                id: "d1".into(),
                score: 10.0,
                content: String::new(),
                path: String::new(),
            },
            SearchResult {
                id: "d2".into(),
                score: 5.0,
                content: String::new(),
                path: String::new(),
            },
        ];
        let list_b = vec![
            SearchResult {
                id: "d2".into(),
                score: 8.0,
                content: String::new(),
                path: String::new(),
            },
            SearchResult {
                id: "d3".into(),
                score: 3.0,
                content: String::new(),
                path: String::new(),
            },
        ];

        let fused = FTS5Search::mini_rrf(&list_a, &list_b);
        // d2 appears in both lists → highest RRF score
        assert_eq!(fused[0].id, "d2");
        // d2 RRF = 1/(60+0+1) + 1/(60+0+1) = 2/61
        let expected_d2 = 1.0 / (RRF_K + 2.0) + 1.0 / (RRF_K + 1.0);
        assert!((fused[0].score - expected_d2).abs() < 1e-10);
    }

    #[test]
    fn empty_query_returns_empty() {
        let conn = setup_db();
        let mut fts = FTS5Search::new("").expect("valid prefix");
        fts.init_tables(&conn).expect("init_tables");

        let results = fts.search(&conn, "", 5).expect("search");
        assert!(results.is_empty());

        let results = fts.search(&conn, "   ", 5).expect("search");
        assert!(results.is_empty());
    }

    #[test]
    fn query_escaping_handles_quotes() {
        let conn = setup_db();
        let mut fts = FTS5Search::new("").expect("valid prefix");
        fts.init_tables(&conn).expect("init_tables");

        fts.upsert(&conn, "doc1", "hello \"world\" test", "/test.md", 1000, "")
            .expect("upsert");

        // Should not crash even with quotes in query
        let results = fts.search(&conn, "hello \"world\"", 5).expect("search");
        // May or may not find results depending on FTS5 query parsing,
        // but should not error
        let _ = results;
    }

    #[test]
    fn upsert_replaces_existing() {
        let conn = setup_db();
        let mut fts = FTS5Search::new("").expect("valid prefix");
        fts.init_tables(&conn).expect("init_tables");

        fts.upsert(&conn, "doc1", "old content", "/test.md", 1000, "")
            .expect("upsert");
        fts.upsert(&conn, "doc1", "new content", "/test.md", 2000, "")
            .expect("upsert again");

        let results = fts.search(&conn, "old", 5).expect("search old");
        assert!(results.is_empty(), "old content should be gone");

        let results = fts.search(&conn, "new", 5).expect("search new");
        assert!(!results.is_empty());
        assert_eq!(results[0].id, "doc1");
    }

    #[test]
    fn tokenizer_fallback_reported() {
        let conn = setup_db();
        let mut fts = FTS5Search::new("").expect("valid prefix");
        fts.init_tables(&conn).expect("init_tables");
        // Tokenizer should be either "trigram" or "unicode61"
        assert!(
            fts.tokenizer() == "trigram" || fts.tokenizer() == "unicode61",
            "unexpected tokenizer: {}",
            fts.tokenizer()
        );
    }
}
