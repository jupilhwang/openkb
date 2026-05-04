//! Payload extractor for the inline/handle envelope ABI.

use serde::de::DeserializeOwned;

use super::types::{Envelope, EnvelopeError, PayloadMode};

/// Deserialize the inline payload into `T`.
///
/// * `mode == inline` → returns `Ok(Some(T))` by cloning and deserializing
///   `payload.data`.
/// * `mode == handle` → returns `Ok(None)`. The caller must resolve the
///   `doc_id` through the handle store (Phase 5a) before deserializing.
///
/// Returns `Err(EnvelopeError::Serialize)` if the inline value fails to
/// deserialize into `T`.
pub fn unwrap_data<T: DeserializeOwned>(env: &Envelope) -> Result<Option<T>, EnvelopeError> {
    match env.payload.mode {
        PayloadMode::Handle => Ok(None),
        PayloadMode::Inline => match &env.payload.data {
            Some(value) => {
                let decoded = serde_json::from_value(value.clone())?;
                Ok(Some(decoded))
            }
            // Defensive: validator rejects this combination, but return None
            // rather than panic if a caller constructs an inconsistent envelope
            // by hand and bypasses `validate`.
            None => Ok(None),
        },
    }
}
