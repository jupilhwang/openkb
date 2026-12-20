//! openkb — Memory and knowledge engine for AI coding assistants.
//!
//! This crate provides document indexing, memory block management,
//! hybrid search (BM25 + FTS5 + semantic), and an MCP server interface.

pub mod chunker;
pub mod common;
pub mod config;
pub mod config_file;
pub mod error;
pub mod tokenizer;
pub mod types;

// G2: Search engine modules
pub mod bm25;
pub mod fts5;
pub mod fuzzy;
pub mod vector_store;
pub mod semantic;

// G3: Core system modules
pub mod memory_blocks;
pub mod hybrid;
pub mod indexer;
pub mod watcher;
pub mod reranker;
pub mod onboarding;

// G4: Server module
pub mod server;

// G4: CLI module
pub mod cli;

// Envelope v1 — stable ABI (Phase 0 of context-mode migration).
pub mod envelope;

// Phase 1: Session snapshot standardization (envelope-wrapped).
pub mod snapshot;

// Phase 2: Event log with FTS5 indexing.
pub mod event_log;

// Phase 5a: ctx_fetch MVP — fetch-on-demand handle retrieval.
pub mod ctx_fetch;

// Phase 3: ctx_resume — combines latest snapshot + recent events into a resume envelope.
pub mod ctx_resume;

// Phase 5b: ctx_execute MVP — think-in-code sandbox (process primitive + handle persistence).
pub mod ctx_execute;

// Phase 6: ctx_meta — compress, doctor, stats (observational/metadata tools).
pub mod ctx_meta;

// G2: Virtual filesystem, resources, skills, and peers.
pub mod vfs;
pub mod resources;
pub mod connectors;
pub mod skills;
pub mod peers;
pub mod memory_search;
pub mod query_expansion;
pub mod context_tree;

pub use envelope::{Envelope, EnvelopeKind, Origin, Payload};
