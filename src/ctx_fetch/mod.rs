//! `ctx_fetch` — fetch-on-demand MVP (Phase 5a).
//!
//! Public surface:
//! * [`ctx_fetch`] — handler entry point.
//! * [`FetchRequest`] / [`FetchResponse`] / [`FetchError`] — request/response/error types.
//! * [`HandleStore`] — trait boundary for pluggable storage backends.
//! * [`InMemoryHandleStore`] — in-process fixture used by tests and MVP callers.

pub mod handle_store;
pub mod handler;
pub mod types;

#[cfg(test)]
mod tests;

pub use handle_store::{HandleStore, InMemoryHandleStore};
pub use handler::ctx_fetch;
pub use types::{FetchError, FetchRequest, FetchResponse, HandleStoreError};
