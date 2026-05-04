//! `ctx_execute` — think-in-code sandbox MVP (Phase 5b).
//!
//! Public surface:
//! * [`ctx_execute`] — handler entry point.
//! * [`ExecuteRequest`] / [`ExecuteResponse`] / [`ExecuteError`] — request /
//!   response / error types.
//! * [`ExecutePayload`] / [`ScriptLang`] — payload shape + language dispatch.

pub mod handler;
pub mod sandbox;
pub mod types;

#[cfg(test)]
mod tests;

pub use handler::ctx_execute;
pub use types::{
    ExecuteError, ExecutePayload, ExecuteRequest, ExecuteResponse, ScriptLang, DEFAULT_TIMEOUT_MS,
};
