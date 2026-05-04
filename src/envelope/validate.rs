//! Envelope validation (Phase 0).
//!
//! Enforces the v1 invariants in Rust without pulling in a JSON-schema
//! runtime: the schema file is still the source of truth for the ABI, and
//! `tests::test_rust_envelope_matches_json_schema` pins them together.
//!
//! Returns `Vec<ValidationError>` so callers see every violation at once.

use super::types::{Envelope, PayloadMode, ValidationError};

/// Expected ULID length (Crockford base32, 128-bit).
const ULID_LEN: usize = 26;
/// Crockford base32 alphabet, **uppercase-only** to match the schema regex
/// `^[0-9A-HJKMNP-TV-Z]{26}$`. Excludes `I`, `L`, `O`, `U`.
///
/// The Rust validator is deliberately as strict as the schema ABI: lowercase
/// ULIDs are rejected even though `ulid` crates often accept them. Canonical
/// form is uppercase.
const CROCKFORD_ALPHABET_UPPER: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

fn is_valid_ulid(s: &str) -> bool {
    if s.len() != ULID_LEN {
        return false;
    }
    s.bytes().all(|b| CROCKFORD_ALPHABET_UPPER.contains(&b))
}

/// Validate an envelope against the v1 invariants.
///
/// Returns `Ok(())` when the envelope is well-formed; otherwise returns the
/// full list of violations so a caller can display them all.
pub fn validate(env: &Envelope) -> Result<(), Vec<ValidationError>> {
    let mut errors = Vec::new();

    if env.v != "1" {
        errors.push(ValidationError::WrongVersion { got: env.v.clone() });
    }

    validate_summary(&env.payload.summary, &mut errors);
    validate_payload_xor(env, &mut errors);
    validate_ulid_field("id", &env.id, &mut errors);
    validate_ulid_field("session", &env.session, &mut errors);
    if let Some(pid) = &env.parent_id {
        validate_ulid_field("parent_id", pid, &mut errors);
    }

    if env.intent.is_empty() {
        errors.push(ValidationError::IntentEmpty);
    }
    if env.origin.tool.is_empty() {
        errors.push(ValidationError::OriginToolEmpty);
    }
    if env.origin.agent.is_empty() {
        errors.push(ValidationError::OriginAgentEmpty);
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn validate_summary(summary: &str, errors: &mut Vec<ValidationError>) {
    if summary.is_empty() {
        errors.push(ValidationError::SummaryEmpty);
    } else if summary.chars().count() > 120 {
        errors.push(ValidationError::SummaryTooLong {
            len: summary.chars().count(),
        });
    }
}

fn validate_payload_xor(env: &Envelope, errors: &mut Vec<ValidationError>) {
    let has_data = env.payload.data.is_some();
    let has_doc_id = env.payload.doc_id.is_some();

    match (has_data, has_doc_id) {
        (true, true) => errors.push(ValidationError::PayloadBoth),
        (false, false) => errors.push(ValidationError::PayloadNeither),
        (true, false) if env.payload.mode != PayloadMode::Inline => {
            errors.push(ValidationError::ModeShapeMismatch {
                mode: env.payload.mode,
            });
        }
        (false, true) if env.payload.mode != PayloadMode::Handle => {
            errors.push(ValidationError::ModeShapeMismatch {
                mode: env.payload.mode,
            });
        }
        _ => {}
    }
}

fn validate_ulid_field(field: &'static str, value: &str, errors: &mut Vec<ValidationError>) {
    if !is_valid_ulid(value) {
        errors.push(ValidationError::InvalidUlid {
            field,
            got: value.to_string(),
        });
    }
}
