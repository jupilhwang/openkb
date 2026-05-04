//! Phase 2: Event log — captures session events with FTS5 indexing.
//!
//! Events (`session_start`, `before_tool`, `after_tool`, `compact`, `error`,
//! `decision`) are persisted in a dedicated SQLite table and indexed by an
//! FTS5 virtual table so recall can BM25-rank matches over `summary + tags`.
//!
//! Events are **only indexed** — they are NOT replayed back into the LLM
//! context on compaction. This module is deliberately isolated from
//! `memory_blocks` (zero behavioral change there).
//!
//! Module structure:
//! * `types` — `EventKind`, `Event`, `EventHit`, `EventLogError`.
//! * `schema` — DDL for the event_log table + FTS5 virtual table + triggers.
//! * `store` — `EventStore` CRUD + BM25 search.

pub mod schema;
pub mod store;
pub mod types;

#[cfg(test)]
mod tests;

pub use store::EventStore;
pub use types::{Event, EventHit, EventKind, EventLogError, Result};
