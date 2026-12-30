/// SQLite-based vector storage with pure-Rust cosine similarity search.
///
/// Ported from Python `vector_store.py`. Stores embeddings as little-endian
/// f32 BLOBs in SQLite and performs cosine similarity search in Rust.
use rusqlite::Connection;

use crate::error::{OpenkbError, Result};

/// Compute cosine similarity between two f32 slices.
///
/// Returns 0.0 if either vector is empty or has zero magnitude.
pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f64 {
    if a.is_empty() || b.is_empty() || a.len() != b.len() {
        return 0.0;
    }
    let dot: f64 = a
        .iter()
        .zip(b.iter())
        .map(|(x, y)| (*x as f64) * (*y as f64))
        .sum();
    let norm_a: f64 = a.iter().map(|x| (*x as f64).powi(2)).sum::<f64>().sqrt();
    let norm_b: f64 = b.iter().map(|x| (*x as f64).powi(2)).sum::<f64>().sqrt();
    if norm_a == 0.0 || norm_b == 0.0 {
        return 0.0;
    }
    dot / (norm_a * norm_b)
}

/// Serialize an f32 slice to little-endian bytes.
pub fn serialize_embedding(vec: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(vec.len() * 4);
    for &v in vec {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    bytes
}

/// Deserialize little-endian bytes to an f32 vector.
pub fn deserialize_embedding(blob: &[u8]) -> Vec<f32> {
    blob.chunks_exact(4)
        .map(|chunk| {
            let arr: [u8; 4] = chunk.try_into().expect("chunk is exactly 4 bytes");
            f32::from_le_bytes(arr)
        })
        .collect()
}

/// Content hash for cache validity checking.
pub(crate) fn content_hash(content: &str) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(content.as_bytes());
    format!("{:x}", hash)[..16].to_string()
}

/// SQLite-backed vector storage with pure-Rust cosine similarity search.
///
/// Stores embeddings as little-endian f32 BLOBs. Search is performed
/// by loading all embeddings for the given model and computing cosine
/// similarity in Rust (no sqlite-vec extension required).
pub struct VectorStore {
    model: String,
}

impl VectorStore {
    /// Create a new vector store for the given embedding model.
    pub fn new(model: &str) -> Self {
        Self {
            model: model.to_string(),
        }
    }

    /// Initialize the vec_embeddings table.
    pub fn init_tables(&self, conn: &Connection) -> Result<()> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS vec_embeddings (
                doc_id TEXT NOT NULL,
                model TEXT NOT NULL,
                content_hash TEXT NOT NULL,
                embedding BLOB NOT NULL,
                PRIMARY KEY (doc_id, model)
            );
            CREATE INDEX IF NOT EXISTS idx_vec_model ON vec_embeddings(model);",
        )?;
        Ok(())
    }

    /// Store (upsert) an embedding for a document.
    pub fn store(
        &self,
        conn: &Connection,
        doc_id: &str,
        content: &str,
        embedding: &[f32],
    ) -> Result<()> {
        let hash = content_hash(content);
        let blob = serialize_embedding(embedding);
        conn.execute(
            "INSERT OR REPLACE INTO vec_embeddings (doc_id, model, content_hash, embedding)
             VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![doc_id, self.model, hash, blob],
        )?;
        Ok(())
    }

    /// Store multiple embeddings in a single transaction.
    pub fn store_batch(
        &self,
        conn: &Connection,
        items: &[(String, String, Vec<f32>)],
    ) -> Result<()> {
        if items.is_empty() {
            return Ok(());
        }
        let tx = conn.unchecked_transaction()?;
        for (doc_id, content, embedding) in items {
            let hash = content_hash(content);
            let blob = serialize_embedding(embedding);
            tx.execute(
                "INSERT OR REPLACE INTO vec_embeddings (doc_id, model, content_hash, embedding)
                 VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![doc_id, self.model, hash, blob],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Get the stored content hash for a document, if it exists.
    ///
    /// Returns `Some(hash)` if the document has a cached embedding,
    /// `None` otherwise.
    pub fn get_content_hash(&self, conn: &Connection, doc_id: &str) -> Result<Option<String>> {
        let mut stmt = conn
            .prepare("SELECT content_hash FROM vec_embeddings WHERE doc_id = ?1 AND model = ?2")?;
        let result = stmt.query_row(rusqlite::params![doc_id, self.model], |row| {
            row.get::<_, String>(0)
        });
        match result {
            Ok(hash) => Ok(Some(hash)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(OpenkbError::Database(e)),
        }
    }

    /// Check if the cached embedding is still valid for the given content.
    pub fn is_cache_valid(&self, conn: &Connection, doc_id: &str, content: &str) -> Result<bool> {
        let stored_hash = self.get_content_hash(conn, doc_id)?;
        match stored_hash {
            Some(hash) => Ok(hash == content_hash(content)),
            None => Ok(false),
        }
    }

    /// Get the cached embedding if content hash matches.
    pub fn get_cached(
        &self,
        conn: &Connection,
        doc_id: &str,
        content: &str,
    ) -> Result<Option<Vec<f32>>> {
        let mut stmt = conn.prepare(
            "SELECT content_hash, embedding FROM vec_embeddings WHERE doc_id = ?1 AND model = ?2",
        )?;
        let result = stmt.query_row(rusqlite::params![doc_id, self.model], |row| {
            let hash: String = row.get(0)?;
            let blob: Vec<u8> = row.get(1)?;
            Ok((hash, blob))
        });
        match result {
            Ok((hash, blob)) => {
                if hash == content_hash(content) {
                    Ok(Some(deserialize_embedding(&blob)))
                } else {
                    Ok(None)
                }
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(OpenkbError::Database(e)),
        }
    }

    /// Search for nearest vectors by cosine similarity.
    ///
    /// Returns `(doc_id, similarity_score)` pairs sorted by descending similarity.
    pub fn search(
        &self,
        conn: &Connection,
        query_embedding: &[f32],
        limit: usize,
    ) -> Result<Vec<(String, f64)>> {
        self.search_filtered(conn, query_embedding, limit, None)
    }

    pub fn search_filtered(
        &self,
        conn: &Connection,
        query_embedding: &[f32],
        limit: usize,
        allowed: Option<&std::collections::HashSet<String>>,
    ) -> Result<Vec<(String, f64)>> {
        let mut stmt =
            conn.prepare("SELECT doc_id, embedding FROM vec_embeddings WHERE model = ?1")?;
        let rows = stmt.query_map(rusqlite::params![self.model], |row| {
            let doc_id: String = row.get(0)?;
            let blob: Vec<u8> = row.get(1)?;
            Ok((doc_id, blob))
        })?;

        let mut scored: Vec<(String, f64)> = Vec::new();
        for row in rows {
            let (doc_id, blob) = row?;
            if allowed.is_some_and(|a| !a.contains(&doc_id)) {
                continue;
            }
            let embedding = deserialize_embedding(&blob);
            let sim = cosine_similarity(query_embedding, &embedding);
            scored.push((doc_id, sim));
        }

        scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        scored.truncate(limit);
        Ok(scored)
    }

    /// Remove a cached embedding.
    pub fn remove(&self, conn: &Connection, doc_id: &str) -> Result<()> {
        conn.execute(
            "DELETE FROM vec_embeddings WHERE doc_id = ?1 AND model = ?2",
            rusqlite::params![doc_id, self.model],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup_db() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory db");
        let store = VectorStore::new("test-model");
        store.init_tables(&conn).expect("init_tables");
        conn
    }

    #[test]
    fn cosine_similarity_identical_vectors() {
        let a = vec![1.0_f32, 0.0, 0.0];
        let b = vec![1.0_f32, 0.0, 0.0];
        let sim = cosine_similarity(&a, &b);
        assert!((sim - 1.0).abs() < 1e-10);
    }

    #[test]
    fn cosine_similarity_orthogonal_vectors() {
        let a = vec![1.0_f32, 0.0, 0.0];
        let b = vec![0.0_f32, 1.0, 0.0];
        let sim = cosine_similarity(&a, &b);
        assert!(sim.abs() < 1e-10);
    }

    #[test]
    fn cosine_similarity_opposite_vectors() {
        let a = vec![1.0_f32, 0.0];
        let b = vec![-1.0_f32, 0.0];
        let sim = cosine_similarity(&a, &b);
        assert!((sim - (-1.0)).abs() < 1e-10);
    }

    #[test]
    fn cosine_similarity_empty_vectors() {
        assert_eq!(cosine_similarity(&[], &[]), 0.0);
        assert_eq!(cosine_similarity(&[1.0], &[]), 0.0);
    }

    #[test]
    fn cosine_similarity_zero_vector() {
        let a = vec![0.0_f32, 0.0];
        let b = vec![1.0_f32, 1.0];
        assert_eq!(cosine_similarity(&a, &b), 0.0);
    }

    #[test]
    fn cosine_similarity_mismatched_lengths() {
        let a = vec![1.0_f32, 2.0];
        let b = vec![1.0_f32, 2.0, 3.0];
        assert_eq!(cosine_similarity(&a, &b), 0.0);
    }

    #[test]
    fn serialize_deserialize_roundtrip() {
        let original = vec![1.0_f32, -2.5, 3.125, 0.0];
        let bytes = serialize_embedding(&original);
        let restored = deserialize_embedding(&bytes);
        assert_eq!(original, restored);
    }

    #[test]
    fn store_and_retrieve_embedding() {
        let conn = setup_db();
        let store = VectorStore::new("test-model");

        let embedding = vec![0.1_f32, 0.2, 0.3];
        store
            .store(&conn, "doc1", "hello world", &embedding)
            .expect("store");

        let cached = store
            .get_cached(&conn, "doc1", "hello world")
            .expect("get_cached");
        assert!(cached.is_some());
        let cached = cached.unwrap();
        assert_eq!(cached.len(), 3);
        assert!((cached[0] - 0.1).abs() < 1e-6);
    }

    #[test]
    fn content_hash_cache_check() {
        let conn = setup_db();
        let store = VectorStore::new("test-model");

        let embedding = vec![0.1_f32, 0.2, 0.3];
        store
            .store(&conn, "doc1", "hello world", &embedding)
            .expect("store");

        // Same content → cache valid
        assert!(store
            .is_cache_valid(&conn, "doc1", "hello world")
            .expect("check"));

        // Different content → cache invalid
        assert!(!store
            .is_cache_valid(&conn, "doc1", "changed content")
            .expect("check"));
    }

    #[test]
    fn get_content_hash_missing() {
        let conn = setup_db();
        let store = VectorStore::new("test-model");

        let hash = store
            .get_content_hash(&conn, "nonexistent")
            .expect("get_hash");
        assert!(hash.is_none());
    }

    #[test]
    fn search_returns_nearest_vectors() {
        let conn = setup_db();
        let store = VectorStore::new("test-model");

        // Store three embeddings
        store
            .store(&conn, "doc1", "a", &[1.0, 0.0, 0.0])
            .expect("store");
        store
            .store(&conn, "doc2", "b", &[0.9, 0.1, 0.0])
            .expect("store");
        store
            .store(&conn, "doc3", "c", &[0.0, 1.0, 0.0])
            .expect("store");

        // Query close to doc1 and doc2
        let results = store.search(&conn, &[1.0, 0.0, 0.0], 2).expect("search");
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].0, "doc1"); // exact match
        assert_eq!(results[1].0, "doc2"); // close match
    }

    #[test]
    fn remove_embedding() {
        let conn = setup_db();
        let store = VectorStore::new("test-model");

        store.store(&conn, "doc1", "a", &[1.0, 0.0]).expect("store");
        store.remove(&conn, "doc1").expect("remove");

        let cached = store.get_cached(&conn, "doc1", "a").expect("get");
        assert!(cached.is_none());
    }

    #[test]
    fn store_batch_works() {
        let conn = setup_db();
        let store = VectorStore::new("test-model");

        let items = vec![
            ("d1".to_string(), "content1".to_string(), vec![1.0_f32, 0.0]),
            ("d2".to_string(), "content2".to_string(), vec![0.0_f32, 1.0]),
        ];
        store.store_batch(&conn, &items).expect("batch");

        let results = store.search(&conn, &[1.0, 0.0], 5).expect("search");
        assert_eq!(results.len(), 2);
    }

    #[test]
    fn upsert_replaces_existing() {
        let conn = setup_db();
        let store = VectorStore::new("test-model");

        store
            .store(&conn, "doc1", "old", &[1.0, 0.0])
            .expect("store");
        store
            .store(&conn, "doc1", "new", &[0.0, 1.0])
            .expect("store again");

        // Old content hash should be invalid
        assert!(!store.is_cache_valid(&conn, "doc1", "old").expect("check"));
        // New content hash should be valid
        assert!(store.is_cache_valid(&conn, "doc1", "new").expect("check"));
    }
}
