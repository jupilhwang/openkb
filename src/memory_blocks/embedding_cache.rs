//! Persistent embeddings for memory blocks, so write-time dedup embeds only
//! the new block plus any candidate it has not seen before.
//!
//! An entry is valid while the model and the content hash both match; an edited
//! block is simply re-embedded on the next write that needs it.

use std::collections::HashMap;

use rusqlite::params;

use crate::error::Result;
use crate::vector_store::{content_hash, deserialize_embedding, serialize_embedding};

use super::types::MemoryBlock;
use super::MemoryBlockStore;

pub(crate) const CACHE_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS memory_embeddings (
    label TEXT PRIMARY KEY,
    model TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    embedding BLOB NOT NULL
);
"#;

impl MemoryBlockStore {
    /// Cached embeddings for `blocks` that are still valid (same model, same content).
    pub fn cached_embeddings(&self, model: &str, blocks: &[MemoryBlock]) -> HashMap<String, Vec<f32>> {
        let mut found = HashMap::new();
        let Ok(mut stmt) = self.conn.prepare(
            "SELECT content_hash, embedding FROM memory_embeddings WHERE label = ?1 AND model = ?2",
        ) else {
            return found;
        };
        for b in blocks {
            let row = stmt.query_row(params![b.label, model], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
            });
            if let Ok((hash, blob)) = row {
                if hash == content_hash(&b.content) {
                    found.insert(b.label.clone(), deserialize_embedding(&blob));
                }
            }
        }
        found
    }

    /// Store `(label, content, embedding)` triples.
    pub fn cache_embeddings(&self, model: &str, items: &[(String, String, Vec<f32>)]) -> Result<()> {
        for (label, content, vec) in items {
            self.conn.execute(
                "INSERT OR REPLACE INTO memory_embeddings (label, model, content_hash, embedding) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![label, model, content_hash(content), serialize_embedding(vec)],
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_hits_only_for_same_model_and_content_and_is_forgotten_on_delete() {
        let s = MemoryBlockStore::in_memory().unwrap();
        let mut b = MemoryBlock { label: "a_block".into(), content: "hello".into(), ..Default::default() };
        s.set_block(&b).unwrap();
        s.cache_embeddings("m1", &[("a_block".into(), "hello".into(), vec![0.5, 0.25])]).unwrap();

        assert_eq!(s.cached_embeddings("m1", &[b.clone()])["a_block"], vec![0.5, 0.25]);
        assert!(s.cached_embeddings("m2", &[b.clone()]).is_empty());
        b.content = "edited".into();
        assert!(s.cached_embeddings("m1", &[b.clone()]).is_empty());

        s.delete_block("a_block").unwrap();
        b.content = "hello".into();
        assert!(s.cached_embeddings("m1", &[b]).is_empty());
    }
}
