//! `ctx_doctor` — Phase 6 health probe across memory_blocks, event_log, snapshot.
//!
//! Returns `Green`/`Yellow`/`Red` plus an itemized issues list. Store-level
//! failures are surfaced as `Red` issues inside the payload rather than
//! propagated as errors, so the handler always produces a diagnostic
//! envelope — a doctor is useless if it refuses to speak when sick.

use chrono::{Duration, Utc};

use super::types::{DoctorError, DoctorHealth, DoctorIssue, DoctorPayload};
use crate::envelope::{wrap_res, Envelope, Origin, DEFAULT_INLINE_THRESHOLD};
use crate::event_log::EventStore;
use crate::memory_blocks::MemoryBlockStore;
use crate::snapshot::SNAPSHOT_LATEST_LABEL;

const INTENT: &str = "ctx_doctor";
const SUMMARY_MAX_CHARS: usize = 120;
/// Event-log size above which an idle log downgrades to Yellow.
const IDLE_LOG_THRESHOLD: u64 = 500;
/// Window used to decide whether a large log is "still active" (hours).
const RECENT_ACTIVITY_HOURS: i64 = 24;

/// Severity tags used by [`DoctorIssue`]. Plain strings so the doctor can
/// evolve without breaking consumers.
const SEV_CRITICAL: &str = "critical";
const SEV_WARNING: &str = "warning";

fn issue(severity: &str, message: impl Into<String>) -> DoctorIssue {
    DoctorIssue {
        severity: severity.to_string(),
        message: message.into(),
    }
}

/// Run the health probe and return a wrapped response envelope.
///
/// Fail-soft: every store query is caught and translated into a `Red` issue
/// rather than propagated, so a corrupted store never silences the doctor.
pub fn ctx_doctor(
    memory_store: &MemoryBlockStore,
    event_store: &EventStore,
    origin: Origin,
) -> Result<Envelope, DoctorError> {
    let mut issues: Vec<DoctorIssue> = Vec::new();
    let memory_block_rows = probe_blocks(memory_store, &mut issues);
    let event_log_rows = probe_events(event_store, &mut issues);
    let snapshot_present = probe_snapshot(memory_store, &mut issues);
    probe_idle_log(event_store, event_log_rows, &mut issues);
    probe_fts_integrity(event_store, &mut issues);

    let health = classify_health(&issues, snapshot_present);
    let payload = DoctorPayload {
        health,
        issues,
        event_log_rows,
        memory_block_rows,
        snapshot_present,
    };
    let env_summary = build_env_summary(&payload);
    let envelope = wrap_res(
        origin,
        INTENT,
        &payload,
        env_summary,
        DEFAULT_INLINE_THRESHOLD,
    )?;
    Ok(envelope)
}

fn probe_blocks(store: &MemoryBlockStore, issues: &mut Vec<DoctorIssue>) -> u64 {
    match store.get_stats() {
        Ok(s) => s.total as u64,
        Err(e) => {
            issues.push(issue(
                SEV_CRITICAL,
                format!("memory_store unreachable: {e}"),
            ));
            0
        }
    }
}

fn probe_events(store: &EventStore, issues: &mut Vec<DoctorIssue>) -> u64 {
    match store.count_by_kind() {
        Ok(counts) => counts.values().sum::<u64>(),
        Err(e) => {
            issues.push(issue(SEV_CRITICAL, format!("event_log unreachable: {e}")));
            0
        }
    }
}

fn probe_snapshot(store: &MemoryBlockStore, issues: &mut Vec<DoctorIssue>) -> bool {
    match store.get_block(SNAPSHOT_LATEST_LABEL) {
        Ok(Some(_)) => true,
        Ok(None) => {
            issues.push(issue(
                SEV_WARNING,
                "snapshot absent: no SessionSnapshot_latest block found",
            ));
            false
        }
        Err(e) => {
            issues.push(issue(SEV_CRITICAL, format!("snapshot unreachable: {e}")));
            false
        }
    }
}

fn probe_idle_log(store: &EventStore, total_rows: u64, issues: &mut Vec<DoctorIssue>) {
    if total_rows < IDLE_LOG_THRESHOLD {
        return;
    }
    let since = Utc::now() - Duration::hours(RECENT_ACTIVITY_HOURS);
    match store.recent(1, Some(since)) {
        Ok(recent) if recent.is_empty() => issues.push(issue(
            SEV_WARNING,
            format!("event_log has {total_rows} rows but no activity in {RECENT_ACTIVITY_HOURS}h"),
        )),
        Ok(_) => {}
        Err(e) => issues.push(issue(
            SEV_CRITICAL,
            format!("event_log recency probe failed: {e}"),
        )),
    }
}

fn probe_fts_integrity(store: &EventStore, issues: &mut Vec<DoctorIssue>) {
    if let Err(e) = store.check_fts_integrity() {
        issues.push(issue(
            SEV_CRITICAL,
            format!("FTS5 index integrity check failed: {e}"),
        ));
    }
}

/// `Red` if any critical issue; else `Yellow` if any issue or missing
/// snapshot; else `Green`.
fn classify_health(issues: &[DoctorIssue], snapshot_present: bool) -> DoctorHealth {
    if issues.iter().any(|i| i.severity == SEV_CRITICAL) {
        return DoctorHealth::Red;
    }
    if !issues.is_empty() || !snapshot_present {
        return DoctorHealth::Yellow;
    }
    DoctorHealth::Green
}

/// Envelope-level summary (≤120 chars, Unicode-safe).
fn build_env_summary(p: &DoctorPayload) -> String {
    let health_str = match p.health {
        DoctorHealth::Green => "green",
        DoctorHealth::Yellow => "yellow",
        DoctorHealth::Red => "red",
    };
    let raw = format!(
        "ctx_doctor: health={} issues={} events={} blocks={} snap={}",
        health_str,
        p.issues.len(),
        p.event_log_rows,
        p.memory_block_rows,
        p.snapshot_present,
    );
    raw.chars().take(SUMMARY_MAX_CHARS).collect()
}
