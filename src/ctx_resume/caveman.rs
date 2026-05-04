//! Caveman-summary builder for `ctx_resume`.
//!
//! Produces the single-line digest that becomes both
//! `envelope.payload.summary` and `ResumePayload.caveman_summary`. The
//! builder guarantees `.chars().count() <= 120` so the output satisfies the
//! envelope ABI without a second truncation upstream.

use super::types::{EventDigest, SnapshotRef};

/// Upper bound on the returned summary, matching the envelope ABI.
const SUMMARY_MAX_CHARS: usize = 120;

/// Build the one-line caveman summary for a resume envelope.
///
/// Patterns:
/// * `"resume: {task} @ {pdca_phase} · {N} evts · next: {next_action}"`
///   when a snapshot is available.
/// * `"resume: no snapshot · {N} evts · latest: {first event summary}"`
///   when no snapshot exists (falls back to the first event's own summary,
///   or `"none"` when the event list is also empty).
///
/// Guarantees:
/// * `.chars().count() <= 120` — multibyte-safe truncation.
/// * Non-empty — matches the envelope validator's `SummaryEmpty` rule.
pub fn build_caveman_summary(snapshot: Option<&SnapshotRef>, events: &[EventDigest]) -> String {
    let raw = match snapshot {
        Some(s) => format!(
            "resume: {task} @ {phase} · {n} evts · next: {next}",
            task = s.task,
            phase = s.pdca_phase,
            n = events.len(),
            next = s.next_action,
        ),
        None => {
            let latest = events.first().map(|e| e.summary.as_str()).unwrap_or("none");
            format!(
                "resume: no snapshot · {n} evts · latest: {latest}",
                n = events.len(),
            )
        }
    };
    truncate_chars(&raw, SUMMARY_MAX_CHARS)
}

/// Take the first `max` Unicode scalar values of `s`. Safe for multibyte
/// input — never slices inside a grapheme.
fn truncate_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}
