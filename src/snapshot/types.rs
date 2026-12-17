//! Phase 1: `SnapshotV1` — canonical session snapshot shape.
//!
//! A session snapshot captures the minimal state required to resume work in
//! a new session: which task is in flight, which branch/worktree to use,
//! where the PDCA cycle is paused, and what comes next. Phase 1 standardises
//! this shape so recall output can be delivered as a validated `Envelope`
//! instead of a free-form string.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::envelope::{
    self, wrap_evt, CtxHint, Envelope, EnvelopeError, Origin, Route, Ttl, DEFAULT_INLINE_THRESHOLD,
};

/// Intent string carried on every `SessionSnapshot_*` envelope.
pub const SNAPSHOT_INTENT: &str = "session_snapshot";

/// Default label under which the latest snapshot is stored.
pub const SNAPSHOT_LATEST_LABEL: &str = "SessionSnapshot_latest";

/// Caveman-style summary cap (matches envelope validator).
const SUMMARY_MAX_CHARS: usize = 120;

/// Canonical session-snapshot payload (v1).
///
/// All scalar fields are plain strings. `carryover` is a free-form list of
/// open loops the caller wants the next session to pick up. Fields are
/// intentionally forgiving of empty strings so that partially-populated
/// snapshots still round-trip through the envelope layer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotV1 {
    pub task: String,
    pub branch: String,
    pub worktree: String,
    pub pdca_phase: String,
    pub progress: String,
    pub next_action: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub carryover: Vec<String>,
}

/// Errors surfaced when parsing or wrapping a snapshot.
#[derive(Debug, Error)]
pub enum SnapshotError {
    #[error("envelope error: {0}")]
    Envelope(#[from] EnvelopeError),

    #[error("memory store error: {0}")]
    Store(#[from] crate::error::OpenkbError),

    #[error("snapshot parse error: {0}")]
    Parse(#[from] SnapshotParseError),
}

/// Reasons [`SnapshotV1::from_content`] rejects input.
///
/// The lenient parser still tolerates empty `carryover` / missing
/// `pdca_phase` / `progress` / `next_action` — those are optional per the
/// frozen schema. `task` and `branch` are the minimal required fields that
/// carry the "which work, which branch" semantics a resume actually needs;
/// a snapshot missing either is unusable and must be rejected at the
/// boundary rather than silently accepted.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum SnapshotParseError {
    /// Input contained no non-whitespace characters.
    #[error("snapshot content is empty (no non-whitespace characters)")]
    EmptyContent,

    /// A required field (`task` or `branch`) was absent or had an empty value.
    #[error("snapshot missing required field: {0}")]
    MissingRequiredField(String),
}

impl SnapshotV1 {
    /// Wrap `self` into a validated `Evt`-kind envelope with the canonical
    /// `session_snapshot` intent and router hints (importance=1.0, ttl=Session,
    /// route=Inline). The snapshot payload is always inline (the struct is
    /// small by construction, well below the 4 KiB threshold).
    pub fn to_envelope(&self, origin: Origin) -> Result<Envelope, SnapshotError> {
        let summary = build_summary(&self.task);
        let mut env = wrap_evt(
            origin,
            SNAPSHOT_INTENT,
            self,
            summary,
            DEFAULT_INLINE_THRESHOLD,
        )?;
        env.ctx_hint = Some(CtxHint {
            importance: Some(1.0),
            ttl: Some(Ttl::Session),
            compress_as_event: None,
            route: Some(Route::Inline),
        });
        // Re-validate defensively: ctx_hint mutation doesn't affect validator
        // invariants today, but this preserves the "every envelope we hand
        // out is validated" contract if that ever changes.
        envelope::validate(&env)
            .map_err(|errors| SnapshotError::Envelope(EnvelopeError::Invalid(errors)))?;
        Ok(env)
    }

    /// Lenient parser for the human-authored `key: value` snapshot format.
    ///
    /// Recognised keys: `task`, `branch`, `worktree`, `pdca_phase`, `progress`,
    /// `next_action`. Lines under a `carryover:` heading that start with `- `
    /// are collected into `carryover`. Unknown keys are ignored so legacy
    /// snapshots upgrade cleanly.
    ///
    /// Returns [`SnapshotParseError::EmptyContent`] when the input is blank
    /// (no non-whitespace characters) and
    /// [`SnapshotParseError::MissingRequiredField`] when `task` or `branch`
    /// is absent or empty — these two fields are the minimum needed to
    /// resume work; everything else defaults to empty.
    pub fn from_content(content: &str) -> Result<Self, SnapshotParseError> {
        if content.trim().is_empty() {
            return Err(SnapshotParseError::EmptyContent);
        }

        let mut snap = SnapshotV1::default();
        let mut in_carryover = false;
        for raw in content.lines() {
            let line = raw.trim_end();
            if in_carryover {
                if let Some(item) = line.strip_prefix("- ") {
                    snap.carryover.push(item.trim().to_string());
                    continue;
                }
                if line.is_empty() {
                    in_carryover = false;
                    continue;
                }
            }
            match line.split_once(':') {
                Some((key, value)) => {
                    let k = key.trim();
                    let v = value.trim().to_string();
                    match k {
                        "task" => snap.task = v,
                        "branch" => snap.branch = v,
                        "worktree" => snap.worktree = v,
                        "pdca_phase" => snap.pdca_phase = v,
                        "progress" => snap.progress = v,
                        "next_action" => snap.next_action = v,
                        "carryover" => {
                            in_carryover = true;
                            continue;
                        }
                        _ => {}
                    }
                    in_carryover = false;
                }
                None => {
                    if line.is_empty() {
                        in_carryover = false;
                    }
                }
            }
        }

        if snap.task.is_empty() {
            return Err(SnapshotParseError::MissingRequiredField("task".into()));
        }
        if snap.branch.is_empty() {
            return Err(SnapshotParseError::MissingRequiredField("branch".into()));
        }

        Ok(snap)
    }
}

/// Build a summary of the form `snapshot: <task>`, truncated to 120 chars.
///
/// Guarantees: non-empty (envelope validator rejects empty summaries) and
/// `.chars().count() <= 120` (envelope validator rejects longer).
fn build_summary(task: &str) -> String {
    let base = if task.is_empty() {
        "snapshot".to_string()
    } else {
        format!("snapshot: {task}")
    };
    base.chars().take(SUMMARY_MAX_CHARS).collect()
}
