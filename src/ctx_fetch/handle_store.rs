//! Pluggable handle-store abstraction for `ctx_fetch` and `ctx_execute`.
//!
//! Phase 5a introduced a read-only resolver. Phase 5b (`ctx_execute`) needs to
//! persist freshly-computed payloads so their `sha256:<hex>` handles can be
//! resolved by a later `ctx_fetch` call; the trait grew a symmetric
//! [`HandleStore::write`] method for that purpose. Splitting the trait from
//! concrete backends keeps both handlers storage-agnostic (DIP), and keeps
//! later (file-backed, networked) replacements non-breaking for call sites.

use std::collections::HashMap;
use std::sync::RwLock;

use sha2::{Digest, Sha256};

use super::types::HandleStoreError;

/// Pluggable handle resolver for the `ctx_*` family of handlers.
///
/// Implementations must be cheap to clone-by-reference and safe to share
/// across threads (`Send + Sync`). Callers consume the store behind
/// `&dyn HandleStore` so in-memory fixtures, file-backed stores, or future
/// networked backends are swappable without changing handler code.
pub trait HandleStore: Send + Sync {
    /// Resolve a handle to its stored JSON value.
    ///
    /// * `Ok(Some(value))` — handle found, value returned.
    /// * `Ok(None)` — handle well-formed but not present in the store.
    /// * `Err(..)` — backend failure (I/O, corruption). Shape/validation of
    ///   `doc_id` is the handler's job, not the store's.
    fn fetch(&self, doc_id: &str) -> Result<Option<serde_json::Value>, HandleStoreError>;

    /// Persist `value` and return a `sha256:<hex>` handle addressing it.
    ///
    /// The returned handle **must** match the one
    /// [`crate::envelope::wrap_res`] would produce for the same value — both
    /// sides hash the bytes emitted by `serde_json::to_vec(value)`. Any
    /// implementation that diverges (e.g., canonicalises first) would break
    /// the `wrap_res` ⇒ `HandleStore::fetch` roundtrip and is non-conforming.
    fn write(&self, value: &serde_json::Value) -> Result<String, HandleStoreError>;
}

/// In-memory `HandleStore` fixture used by unit tests and by Phase 5a callers
/// that only need ephemeral storage.
///
/// Uses `RwLock<HashMap>` so readers never block each other and the
/// `HandleStore: Sync` bound is satisfied without leaking the lock into the
/// public API. Phase 5b will replace this with a persistent, content-addressed
/// on-disk store.
#[derive(Debug, Default)]
pub struct InMemoryHandleStore {
    inner: RwLock<HashMap<String, serde_json::Value>>,
}

impl InMemoryHandleStore {
    /// Construct an empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert or overwrite a handle. Test/seed helper only — not part of the
    /// `HandleStore` trait because the MVP handler is read-only.
    ///
    /// Returns `Err(HandleStoreError::Poisoned)` if another thread panicked
    /// while holding the write lock. Never panics on lock poisoning.
    pub fn insert(
        &self,
        doc_id: impl Into<String>,
        value: serde_json::Value,
    ) -> Result<(), HandleStoreError> {
        let mut guard = self
            .inner
            .write()
            .map_err(|e| HandleStoreError::Poisoned(e.to_string()))?;
        guard.insert(doc_id.into(), value);
        Ok(())
    }
}

impl HandleStore for InMemoryHandleStore {
    fn fetch(&self, doc_id: &str) -> Result<Option<serde_json::Value>, HandleStoreError> {
        let guard = self
            .inner
            .read()
            .map_err(|e| HandleStoreError::Poisoned(e.to_string()))?;
        Ok(guard.get(doc_id).cloned())
    }

    fn write(&self, value: &serde_json::Value) -> Result<String, HandleStoreError> {
        let bytes = serde_json::to_vec(value)
            .map_err(|e| HandleStoreError::Backend(format!("serialize: {e}")))?;
        let doc_id = format!("sha256:{}", hex_sha256(&bytes));
        let mut guard = self
            .inner
            .write()
            .map_err(|e| HandleStoreError::Poisoned(e.to_string()))?;
        guard.insert(doc_id.clone(), value.clone());
        Ok(doc_id)
    }
}

/// Lowercase hex encoding of `sha256(bytes)`.
///
/// Duplicated (intentionally) from `envelope::wrap::hex_sha256`, which is
/// private to that module. Kept in sync by the invariant documented on
/// [`HandleStore::write`]: both sides hash `serde_json::to_vec(value)`.
fn hex_sha256(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    const LUT: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        out.push(LUT[(b >> 4) as usize] as char);
        out.push(LUT[(b & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod poison_tests {
    //! Lock-poisoning tests — live alongside the implementation because
    //! `InMemoryHandleStore::inner` is private. Exercising poisoning from
    //! outside the module would require leaking `inner` just for tests,
    //! which is worse than co-locating these cases here.

    use super::*;
    use std::sync::Arc;

    const POISON_DOC_ID: &str =
        "sha256:0000000000000000000000000000000000000000000000000000000000000000";

    fn poison_lock(store: &Arc<InMemoryHandleStore>) {
        let store_clone = Arc::clone(store);
        let handle = std::thread::spawn(move || {
            let _guard = store_clone
                .inner
                .write()
                .expect("fresh lock must acquire cleanly");
            panic!("intentional panic to poison the lock");
        });
        // Join returns Err because the thread panicked; the lock is now poisoned.
        let join_result = handle.join();
        assert!(join_result.is_err(), "poisoning thread must have panicked");
    }

    #[test]
    fn test_in_memory_handle_store_poison_returns_error() {
        let store = Arc::new(InMemoryHandleStore::new());
        poison_lock(&store);

        match store.fetch(POISON_DOC_ID) {
            Err(HandleStoreError::Poisoned(_)) => {}
            other => panic!("fetch on poisoned lock must return Poisoned, got {other:?}"),
        }

        match store.insert(POISON_DOC_ID, serde_json::json!("x")) {
            Err(HandleStoreError::Poisoned(_)) => {}
            other => panic!("insert on poisoned lock must return Poisoned, got {other:?}"),
        }
    }
}
