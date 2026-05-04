//! Envelope v1 data types.
//!
//! The `Envelope` struct is the stable ABI between tool clients, the context
//! router, the memory store, and the response compressor. Every field maps
//! 1:1 to `schemas/envelope.v1.json`. See Phase 0 task spec for invariants.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Envelope kind: request, response, or fire-and-forget event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EnvelopeKind {
    Req,
    Res,
    Evt,
}

/// How the payload data is carried.
///
/// * `Inline` — `data` is embedded in the envelope (small payloads).
/// * `Handle` — only a `doc_id` reference is carried; the bytes live in a
///   separate content-addressable store (large payloads).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PayloadMode {
    Inline,
    Handle,
}

/// Time-to-live hint for the context router.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Ttl {
    Session,
    Project,
    Durable,
}

/// Router routing hint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Route {
    Inline,
    Sandbox,
    FetchOnDemand,
}

/// Who produced this envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Origin {
    pub tool: String,
    pub agent: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub project: Option<String>,
}

/// Typed reference to another envelope or document.
///
/// Kept as a transparent newtype around a ULID / doc id string so that future
/// enrichment (kind, range, etc.) can extend the type without breaking the ABI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Ref(pub String);

/// Router hint block — all fields optional.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct CtxHint {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub importance: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub ttl: Option<Ttl>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub compress_as_event: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub route: Option<Route>,
}

/// Error payload carried on `kind = res` envelopes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ErrorInfo {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub message: Option<String>,
}

/// Payload body: either `data` (inline) or `doc_id` (handle), never both.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Payload {
    pub mode: PayloadMode,
    pub summary: String,
    /// Custom deserializer: preserves JSON `null` as `Some(Value::Null)` so
    /// the XOR validator sees a present payload. Without this, serde's
    /// default `Option<T>` impl collapses JSON `null` into `None`, which the
    /// TS plugin (F1) normalizes as "inline + data present (null)" on the
    /// wire — the two sides would disagree. `#[serde(default)]` still yields
    /// `None` when the field is absent entirely (serde only invokes
    /// `deserialize_with` on present fields). Serialization is unchanged:
    /// `Some(Value::Null)` → `"data": null`, `None` skipped.
    #[serde(
        default,
        deserialize_with = "deserialize_present_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub data: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub doc_id: Option<String>,
    pub size_bytes: u64,
    #[serde(default)]
    pub truncated: bool,
}

/// Serde helper: deserialize a present field (including JSON `null`) as
/// `Some(Value)`. Only called when the JSON key is present; absent keys
/// default to `None` via `#[serde(default)]`.
fn deserialize_present_value<'de, D>(deserializer: D) -> Result<Option<serde_json::Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(serde_json::Value::deserialize(deserializer)?))
}

/// The v1 envelope — stable ABI.
///
/// Serialization matches `schemas/envelope.v1.json` (enforced by
/// `test_rust_envelope_matches_json_schema`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    pub v: String,
    pub kind: EnvelopeKind,
    pub id: String,
    pub session: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub parent_id: Option<String>,
    pub ts: DateTime<Utc>,
    pub origin: Origin,
    pub intent: String,
    pub payload: Payload,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub error: Option<ErrorInfo>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub ctx_hint: Option<CtxHint>,
}

/// Errors surfaced by `wrap_*` / `unwrap_data` when the caller passes bad input.
#[derive(Debug, Error)]
pub enum EnvelopeError {
    #[error("failed to serialize payload: {0}")]
    Serialize(#[from] serde_json::Error),

    #[error("envelope failed validation: {0:?}")]
    Invalid(Vec<ValidationError>),
}

/// Fine-grained validation failures returned by [`crate::envelope::validate`].
///
/// The validator returns `Vec<ValidationError>` rather than stopping at the
/// first failure, so callers can surface every violation in one pass.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ValidationError {
    #[error("envelope version must be \"1\", got {got}")]
    WrongVersion { got: String },

    #[error("payload.summary must be non-empty")]
    SummaryEmpty,

    #[error("payload.summary length {len} exceeds 120")]
    SummaryTooLong { len: usize },

    #[error("payload: both data and doc_id are set; exactly one must be present")]
    PayloadBoth,

    #[error("payload: neither data nor doc_id is set; exactly one must be present")]
    PayloadNeither,

    #[error("payload.mode = {mode:?} is inconsistent with the data / doc_id shape")]
    ModeShapeMismatch { mode: PayloadMode },

    #[error("invalid ULID in field `{field}`: {got}")]
    InvalidUlid { field: &'static str, got: String },

    #[error("intent must be non-empty")]
    IntentEmpty,

    #[error("origin.tool must be non-empty")]
    OriginToolEmpty,

    #[error("origin.agent must be non-empty")]
    OriginAgentEmpty,
}
