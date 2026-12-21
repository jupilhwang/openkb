//! Reasoning traces: what an agent tried, with which tools, and how it went.
//!
//! A trace is a normal memory block of type `reasoning-trace` whose content is
//! this struct as JSON. Failures are recorded on purpose: knowing a strategy
//! failed is what stops the agent repeating it. Decay, capacity and protection
//! rules apply as for any block, which is how bad traces get pruned.

use serde::{Deserialize, Serialize};

use crate::error::{OpenkbError, Result};

pub const TRACE_TYPE: &str = "reasoning-trace";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReasoningTrace {
    /// Short description of the task, used to find traces of similar tasks.
    pub task_signature: String,
    /// What was tried.
    pub strategy: String,
    #[serde(default)]
    pub tools: Vec<String>,
    pub success: bool,
    #[serde(default)]
    pub cost_ms: Option<u64>,
    #[serde(default)]
    pub notes: Option<String>,
}

impl ReasoningTrace {
    /// Parse and validate trace content.
    pub fn parse(content: &str) -> Result<Self> {
        let t: Self = serde_json::from_str(content).map_err(|e| {
            OpenkbError::MemoryBlock(format!(
                "reasoning-trace content must be JSON \
                 {{task_signature, strategy, tools?, success, cost_ms?, notes?}}: {e}"
            ))
        })?;
        if t.task_signature.trim().is_empty() || t.strategy.trim().is_empty() {
            return Err(OpenkbError::MemoryBlock(
                "reasoning-trace needs a non-empty task_signature and strategy".into(),
            ));
        }
        Ok(t)
    }

    /// One-line form for recall output.
    pub fn summary(&self) -> String {
        let cost = self
            .cost_ms
            .map(|c| format!(", {c}ms"))
            .unwrap_or_default();
        format!(
            "[{}] {} → {}{}{}",
            if self.success { "ok" } else { "FAILED" },
            self.task_signature,
            self.strategy,
            if self.tools.is_empty() {
                String::new()
            } else {
                format!(" (tools: {})", self.tools.join(", "))
            },
            cost
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_accepts_minimal_and_rejects_bad() {
        let t = ReasoningTrace::parse(
            r#"{"task_signature":"book trip","strategy":"ask budget first","success":false}"#,
        )
        .unwrap();
        assert!(!t.success && t.tools.is_empty());
        assert!(t.summary().starts_with("[FAILED] book trip"));

        assert!(ReasoningTrace::parse("not json").is_err());
        assert!(ReasoningTrace::parse(r#"{"task_signature":" ","strategy":"x","success":true}"#).is_err());
        assert!(ReasoningTrace::parse(r#"{"task_signature":"a","strategy":"b"}"#).is_err());
    }

    use crate::memory_blocks::{MemoryBlock, MemoryBlockStore};

    fn trace_block(label: &str, content: &str) -> MemoryBlock {
        MemoryBlock {
            label: label.into(),
            content: content.into(),
            memory_type: TRACE_TYPE.into(),
            ..Default::default()
        }
    }

    #[test]
    fn set_block_validates_traces_and_recall_returns_them_with_failures() {
        let s = MemoryBlockStore::in_memory().unwrap();
        assert!(s.set_block(&trace_block("Trace_bad", "free text")).is_err());
        assert!(s.get_block("Trace_bad").unwrap().is_none());

        s.set_block(&trace_block(
            "Trace_1",
            r#"{"task_signature":"deploy","strategy":"blind retry","success":false,"cost_ms":900}"#,
        ))
        .unwrap();
        s.set_block(&trace_block(
            "Trace_2",
            r#"{"task_signature":"deploy","strategy":"check logs first","success":true,"tools":["bash"]}"#,
        ))
        .unwrap();

        for trigger in ["before_task", "on_failure"] {
            let pack = s.recall(trigger, None).unwrap();
            assert_eq!(pack["reasoning_traces"].len(), 2, "{trigger}");
        }
        assert!(!s.recall("session_start", None).unwrap().contains_key("reasoning_traces"));
    }

    #[test]
    fn consolidate_flags_alias_duplicates_without_archiving() {
        let s = MemoryBlockStore::in_memory().unwrap();
        for (l, c) in [("Claude-Code", "one"), ("claude_code", "two")] {
            s.set_block(&MemoryBlock {
                label: l.into(),
                content: c.into(),
                importance: 0.9,
                ..Default::default()
            })
            .unwrap();
        }
        let r = s.consolidate(0.1, 0.99, false).unwrap();
        assert_eq!(r.review_flagged, 1);
        assert!(!s.get_block("claude_code").unwrap().unwrap().archived);
        assert_eq!(s.review_queue().unwrap().len(), 1);
    }

    #[test]
    fn consolidate_keeps_failure_and_success_traces_apart() {
        let s = MemoryBlockStore::in_memory().unwrap();
        s.set_block(&trace_block(
            "Trace_2612_a",
            r#"{"task_signature":"deploy","strategy":"blind retry","success":false,"cost_ms":900}"#,
        ))
        .unwrap();
        s.set_block(&trace_block(
            "Trace_2612_b",
            r#"{"task_signature":"deploy","strategy":"blind retry","success":true,"cost_ms":120}"#,
        ))
        .unwrap();
        let r = s.consolidate(0.1, 0.8, true).expect("consolidate must not fail");
        assert_eq!(r.dedup_archived_count, 0);
        assert!(!s.get_block("Trace_2612_a").unwrap().unwrap().archived);
        assert!(!s.get_block("Trace_2612_b").unwrap().unwrap().archived);
    }
}
