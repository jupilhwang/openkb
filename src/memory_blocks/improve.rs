//! Automatic self-improvement: repeated failures become durable rules and
//! repeated successful tasks become draft skills.
//!
//! Inputs are memory blocks written by runtime hooks:
//! - `error-event`: JSON `{fingerprint, tool, target, error, source, at}`
//! - `reasoning-trace`: JSON `{task_signature, strategy, tools, success, ...}`
//!
//! Applying is idempotent: rule blocks are upserted, the managed section in
//! the rules file is replaced in place, and existing SKILL.md files are never
//! overwritten.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use chrono::{Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::memory_blocks::{
    trace::TRACE_TYPE, ListFilters, MemoryBlock, MemoryBlockStore, ReasoningTrace,
};

const ERROR_EVENT_TYPE: &str = "error-event";
const RULES_START: &str = "<!-- openkb:auto-rules:start -->";
const RULES_END: &str = "<!-- openkb:auto-rules:end -->";

#[derive(Debug, Clone)]
pub struct ImproveOptions {
    pub apply: bool,
    pub rules_file: Option<PathBuf>,
    pub skills_dir: Option<PathBuf>,
    pub min_errors: usize,
    pub min_skills: usize,
}

impl Default for ImproveOptions {
    fn default() -> Self {
        Self {
            apply: false,
            rules_file: None,
            skills_dir: None,
            min_errors: 2,
            min_skills: 3,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ErrorRuleCandidate {
    pub fingerprint: String,
    pub count: usize,
    pub tool: String,
    pub target: String,
    pub error: String,
    pub label: String,
    pub rule: String,
    pub content: String,
    pub written: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SkillCandidate {
    pub slug: String,
    pub task_signature: String,
    pub successes: usize,
    pub failures: usize,
    pub path: Option<String>,
    pub created: bool,
    pub description: String,
    pub strategies: Vec<String>,
    pub tools: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImproveReport {
    pub applied: bool,
    pub rules: Vec<ErrorRuleCandidate>,
    pub skills: Vec<SkillCandidate>,
    pub rules_file_updated: bool,
}

#[derive(Debug, Deserialize)]
struct ErrorEvent {
    #[serde(default)]
    fingerprint: String,
    #[serde(default)]
    tool: String,
    #[serde(default)]
    target: String,
    #[serde(default)]
    error: String,
}

struct ErrorGroup {
    fingerprint: String,
    count: usize,
    tool: String,
    target: String,
    error: String,
}

struct TraceGroup {
    task_signature: String,
    successes: usize,
    failures: usize,
    strategies: BTreeSet<String>,
    tools: BTreeSet<String>,
}

fn one_line(text: &str, max_chars: usize) -> String {
    let clean = text
        .replace("<!--", "<!—")
        .replace("-->", "—>")
        .replace('`', "'")
        .replace(['\r', '\n', '\t'], " ");
    let collapsed = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(max_chars).collect()
}

fn sanitize_fingerprint(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect::<String>()
        .to_ascii_lowercase();
    if cleaned.is_empty() {
        fnv1a_hex(raw, 16)
    } else {
        cleaned.chars().take(32).collect()
    }
}

fn normalize_signature(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn fnv1a_hex(input: &str, len: usize) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in input.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let full = format!("{hash:016x}");
    full.chars().take(len).collect()
}

// shortcut: slug from ASCII words only, refine when non-ASCII skills need readable names
fn skill_slug(signature: &str) -> String {
    let mut slug = String::from("auto");
    for word in signature.split_whitespace() {
        let cleaned: String = word
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .collect();
        if cleaned.is_empty() {
            continue;
        }
        if slug.len() + 1 + cleaned.len() > 64 {
            break;
        }
        slug.push('-');
        slug.push_str(&cleaned);
    }
    if slug == "auto" {
        format!("auto-task-{}", fnv1a_hex(signature, 8))
    } else {
        slug
    }
}

fn collect_error_groups(events: &[MemoryBlock]) -> Vec<ErrorGroup> {
    let mut groups: BTreeMap<String, ErrorGroup> = BTreeMap::new();
    for block in events {
        let Ok(event) = serde_json::from_str::<ErrorEvent>(&block.content) else {
            continue;
        };
        if event.fingerprint.trim().is_empty() || event.error.trim().is_empty() {
            continue;
        }
        let fingerprint = sanitize_fingerprint(&event.fingerprint);
        let entry = groups
            .entry(fingerprint.clone())
            .or_insert_with(|| ErrorGroup {
                fingerprint,
                count: 0,
                tool: one_line(&event.tool, 60),
                target: one_line(&event.target, 120),
                error: one_line(&event.error, 240),
            });
        entry.count += 1;
    }
    groups.into_values().collect()
}

fn collect_trace_groups(blocks: &[MemoryBlock]) -> Vec<TraceGroup> {
    let mut groups: BTreeMap<String, TraceGroup> = BTreeMap::new();
    for block in blocks {
        let Ok(trace) = ReasoningTrace::parse(&block.content) else {
            continue;
        };
        let key = normalize_signature(&trace.task_signature);
        if key.is_empty() {
            continue;
        }
        let entry = groups.entry(key).or_insert_with(|| TraceGroup {
            task_signature: one_line(&trace.task_signature, 160),
            successes: 0,
            failures: 0,
            strategies: BTreeSet::new(),
            tools: BTreeSet::new(),
        });
        if trace.success {
            entry.successes += 1;
            let strategy = one_line(&trace.strategy, 300);
            if !strategy.is_empty() {
                entry.strategies.insert(strategy);
            }
            for tool in trace.tools {
                let tool = one_line(&tool, 60);
                if !tool.is_empty() {
                    entry.tools.insert(tool);
                }
            }
        } else {
            entry.failures += 1;
        }
    }
    groups.into_values().collect()
}

fn render_rule_content(group: &ErrorGroup) -> (String, String) {
    let rule = format!(
        "When using '{}' on '{}', avoid: {}; verify the precondition or change approach before retrying.",
        group.tool, group.target, group.error
    );
    let content = format!(
        "Trigger: {} on {}\nMistake: {}\nRule: {}\nEvidence: {} recorded failures ({})",
        group.tool, group.target, group.error, rule, group.count, group.fingerprint
    );
    (rule, content)
}

fn upsert_rules_section(existing: &str, section: &str) -> String {
    let managed = format!("{RULES_START}\n{section}\n{RULES_END}");
    if let (Some(start), Some(end)) = (existing.find(RULES_START), existing.find(RULES_END)) {
        if start < end {
            let tail_start = end + RULES_END.len();
            let mut out = String::new();
            out.push_str(&existing[..start]);
            out.push_str(&managed);
            out.push_str(&existing[tail_start..]);
            return out;
        }
    }
    let mut out = existing.trim_end().to_string();
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(&managed);
    out.push('\n');
    out
}

fn render_skill_md(candidate: &SkillCandidate, draft_notice: bool) -> String {
    let description = serde_json::to_string(&candidate.description)
        .unwrap_or_else(|_| "\"Auto-learned skill\"".to_string());
    let mut body = String::new();
    body.push_str("---\n");
    body.push_str(&format!("name: {}\n", candidate.slug));
    body.push_str(&format!("description: {description}\n"));
    body.push_str("tags: [auto-generated, openkb, learned]\n");
    body.push_str("---\n\n");
    if draft_notice {
        body.push_str(
            "<!-- Auto-drafted by `openkb memory improve`. Review, then edit or delete it. -->\n\n",
        );
    }
    body.push_str(&format!("# {}\n\n", candidate.slug));
    body.push_str("## When to use\n\n");
    body.push_str(&format!(
        "When a task matches: {}\n\n",
        candidate.task_signature
    ));
    body.push_str("## Steps\n\n");
    for (idx, strategy) in candidate.strategies.iter().enumerate() {
        body.push_str(&format!("{}. {}\n", idx + 1, strategy));
    }
    if candidate.tools.is_empty() {
        body.push_str("\n## Tools\n\n- (none recorded)\n");
    } else {
        body.push_str("\n## Tools\n\n");
        for tool in &candidate.tools {
            body.push_str(&format!("- {tool}\n"));
        }
    }
    body.push_str(&format!(
        "\n## Evidence\n\n- {} successful trace(s), {} failed trace(s) in openkb\n",
        candidate.successes, candidate.failures
    ));
    body
}

/// Promote repeated failures and repeated successful tasks from memory.
pub fn improve(store: &MemoryBlockStore, options: &ImproveOptions) -> Result<ImproveReport> {
    let error_blocks = store.list_blocks(&ListFilters {
        scope: Some("all".to_string()),
        memory_type: Some(ERROR_EVENT_TYPE.to_string()),
        include_archived: false,
        ..Default::default()
    })?;
    let trace_blocks = store.list_blocks(&ListFilters {
        scope: Some("all".to_string()),
        memory_type: Some(TRACE_TYPE.to_string()),
        include_archived: false,
        ..Default::default()
    })?;

    let min_errors = options.min_errors.max(1);
    let min_skills = options.min_skills.max(1);

    let mut rules: Vec<ErrorRuleCandidate> = Vec::new();
    for group in collect_error_groups(&error_blocks) {
        if group.count < min_errors {
            continue;
        }
        let label = format!("ErrorPattern_Auto_{}", group.fingerprint);
        let (rule, content) = render_rule_content(&group);
        let mut written = false;
        if options.apply {
            let existing = store.get_block(&label)?;
            let unchanged = existing
                .as_ref()
                .is_some_and(|b| b.content == content && b.durability == "durable");
            if !unchanged {
                store.set_block(&MemoryBlock {
                    label: label.clone(),
                    content: content.clone(),
                    description: format!(
                        "Auto-learned rule from {} repeated failure(s)",
                        group.count
                    ),
                    scope: "global".to_string(),
                    tags: vec!["error-pattern".to_string(), "auto-rule".to_string()],
                    importance: 0.85,
                    memory_type: "error-pattern".to_string(),
                    durability: "durable".to_string(),
                    ..Default::default()
                })?;
                written = true;
            }
        }
        rules.push(ErrorRuleCandidate {
            fingerprint: group.fingerprint,
            count: group.count,
            tool: group.tool,
            target: group.target,
            error: group.error,
            label,
            rule,
            content,
            written,
        });
    }

    let mut skills: Vec<SkillCandidate> = Vec::new();
    for group in collect_trace_groups(&trace_blocks) {
        if group.successes < min_skills {
            continue;
        }
        let slug = skill_slug(&group.task_signature);
        let path = options
            .skills_dir
            .as_ref()
            .map(|dir| dir.join(&slug).join("SKILL.md"));
        let strategies: Vec<String> = group.strategies.into_iter().collect();
        let tools: Vec<String> = group.tools.into_iter().collect();
        let description = one_line(
            &format!("Auto-learned workflow for: {}", group.task_signature),
            200,
        );
        let mut candidate = SkillCandidate {
            slug,
            task_signature: group.task_signature,
            successes: group.successes,
            failures: group.failures,
            path: path.as_ref().map(|p| p.to_string_lossy().to_string()),
            created: false,
            description,
            strategies,
            tools,
        };
        if options.apply {
            if let Some(path) = &path {
                if !path.exists() {
                    if let Some(parent) = path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    std::fs::write(path, render_skill_md(&candidate, false))?;
                    candidate.created = true;
                }
            }
            let draft_label = format!("SkillDraft_{}", candidate.slug);
            if store.get_block(&draft_label)?.is_none() {
                let verify_by = (Utc::now() + Duration::days(14))
                    .format("%Y-%m-%d")
                    .to_string();
                store.set_block(&MemoryBlock {
                    label: draft_label,
                    content: format!(
                        "Auto-drafted skill '{}' from {} successful trace(s) for task: {}.",
                        candidate.slug, candidate.successes, candidate.task_signature
                    ),
                    description: "Verify that an auto-drafted skill is reused".to_string(),
                    scope: "global".to_string(),
                    tags: vec!["skill-draft".to_string(), "auto-generated".to_string()],
                    importance: 0.6,
                    memory_type: "analysis".to_string(),
                    durability: "candidate".to_string(),
                    prediction: Some(format!(
                        "Auto-drafted skill '{}' is reused and reduces repeated work.",
                        candidate.slug
                    )),
                    verify_by: Some(verify_by),
                    outcome: Some("pending".to_string()),
                    ..Default::default()
                })?;
            }
        }
        skills.push(candidate);
    }

    let mut rules_file_updated = false;
    if options.apply && !rules.is_empty() {
        if let Some(rules_file) = &options.rules_file {
            let existing = match std::fs::read_to_string(rules_file) {
                Ok(text) => text,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(err) => return Err(err.into()),
            };
            let mut section = String::from("## Auto-learned rules (openkb)\n\n");
            for rule in &rules {
                section.push_str(&format!(
                    "- {} (evidence: {}× `{}`)\n",
                    rule.rule, rule.count, rule.label
                ));
            }
            let updated = upsert_rules_section(&existing, section.trim_end());
            if updated != existing {
                if let Some(parent) = rules_file.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(rules_file, updated)?;
                rules_file_updated = true;
            }
        }
    }

    Ok(ImproveReport {
        applied: options.apply,
        rules,
        skills,
        rules_file_updated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory_blocks::{trace::TRACE_TYPE, MemoryBlockStore};
    use crate::skills::parse_skill_md;

    fn error_event(label: &str, fingerprint: &str, error: &str) -> MemoryBlock {
        MemoryBlock {
            label: label.to_string(),
            content: serde_json::json!({
                "fingerprint": fingerprint,
                "tool": "run_command",
                "target": "npm run build",
                "error": error,
                "source": "tool-error",
                "at": "2026-12-23T00:00:00Z"
            })
            .to_string(),
            memory_type: "error-event".to_string(),
            ..Default::default()
        }
    }

    fn trace_block(label: &str, signature: &str, strategy: &str, success: bool) -> MemoryBlock {
        MemoryBlock {
            label: label.to_string(),
            content: serde_json::json!({
                "task_signature": signature,
                "strategy": strategy,
                "tools": ["bash", "edit"],
                "success": success,
                "cost_ms": 1200
            })
            .to_string(),
            memory_type: TRACE_TYPE.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn repeated_errors_become_rule_and_repeated_tasks_become_skill() {
        let store = MemoryBlockStore::in_memory().unwrap();
        for i in 0..2 {
            store
                .set_block(&error_event(
                    &format!("ErrorEvent_build_{i}"),
                    "abc123def4567890",
                    "Error: Failed to compile module ./src/index.ts (exit 42)",
                ))
                .unwrap();
        }
        store
            .set_block(&error_event(
                "ErrorEvent_other",
                "otherfingerprint",
                "Error: unrelated once",
            ))
            .unwrap();
        for i in 0..3 {
            store
                .set_block(&trace_block(
                    &format!("Trace_{i}"),
                    if i == 0 { "Fix build" } else { " fix   BUILD " },
                    &format!("Run cargo test then patch module {i}"),
                    true,
                ))
                .unwrap();
        }
        store
            .set_block(&trace_block(
                "Trace_fail",
                "fix build",
                "Blind retry",
                false,
            ))
            .unwrap();

        let dir = tempfile::tempdir().unwrap();
        let rules_file = dir.path().join("AGENTS.md");
        let skills_dir = dir.path().join("skills");
        let options = ImproveOptions {
            apply: true,
            rules_file: Some(rules_file.clone()),
            skills_dir: Some(skills_dir.clone()),
            ..Default::default()
        };

        let report = improve(&store, &options).unwrap();
        assert_eq!(report.rules.len(), 1);
        assert_eq!(report.rules[0].count, 2);
        assert!(report.rules[0].written);
        assert_eq!(report.rules[0].label, "ErrorPattern_Auto_abc123def4567890");
        assert_eq!(report.skills.len(), 1);
        assert!(report.skills[0].created);
        assert_eq!(report.skills[0].successes, 3);
        assert_eq!(report.skills[0].failures, 1);
        assert!(report.rules_file_updated);

        // Rule block is durable error-pattern readable by recall.
        let rule = store
            .get_block("ErrorPattern_Auto_abc123def4567890")
            .unwrap()
            .unwrap();
        assert_eq!(rule.memory_type, "error-pattern");
        assert_eq!(rule.durability, "durable");
        assert!(rule.content.contains("Failed to compile module"));
        assert!(store
            .get_block("ErrorPattern_Auto_otherfingerprint")
            .unwrap()
            .is_none());

        // Rules file is a managed section; existing content is preserved.
        let rules_text = std::fs::read_to_string(&rules_file).unwrap();
        assert!(rules_text.contains(RULES_START));
        assert!(rules_text.contains("ErrorPattern_Auto_abc123def4567890"));
        assert!(rules_text.contains(RULES_END));

        // Skill is valid and a draft verification block exists.
        let skill_path = skills_dir.join(&report.skills[0].slug).join("SKILL.md");
        let skill_md = std::fs::read_to_string(&skill_path).unwrap();
        let skill = parse_skill_md(&skill_md, &skill_path.to_string_lossy()).unwrap();
        assert!(skill.name.starts_with("auto-"));
        assert!(skill.content.contains("Run cargo test"));
        let draft = store
            .get_block(&format!("SkillDraft_{}", report.skills[0].slug))
            .unwrap()
            .unwrap();
        assert_eq!(draft.memory_type, "analysis");
        assert_eq!(draft.outcome.as_deref(), Some("pending"));
        assert!(draft.verify_by.is_some());

        // Re-run is idempotent: no rewrite, no overwrite, no duplicate draft block.
        let second = improve(&store, &options).unwrap();
        assert!(second.rules[0].written == false);
        assert!(second.skills[0].created == false);
        assert!(second.rules_file_updated == false);
        assert!(!second.skills[0].strategies.is_empty());
        let drafts = store
            .list_blocks(&ListFilters {
                scope: Some("all".to_string()),
                memory_type: Some("analysis".to_string()),
                include_archived: false,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(drafts.len(), 1);
    }

    #[test]
    fn preserves_existing_rules_file_and_inserts_once() {
        let existing = "# Rules\n\nKeep this.\n";
        let first = upsert_rules_section(existing, "## Auto-learned rules (openkb)\n\n- one");
        assert!(first.starts_with("# Rules\n\nKeep this."));
        assert!(first.contains("- one"));
        let second = upsert_rules_section(&first, "## Auto-learned rules (openkb)\n\n- two");
        assert!(second.contains("- two"));
        assert!(!second.contains("- one"));
        assert_eq!(second.matches(RULES_START).count(), 1);
    }

    #[test]
    fn dry_run_reports_candidates_without_writing() {
        let store = MemoryBlockStore::in_memory().unwrap();
        for i in 0..2 {
            store
                .set_block(&error_event(&format!("e{i}"), "fp", "Error: boom"))
                .unwrap();
        }
        for i in 0..3 {
            store
                .set_block(&trace_block(&format!("t{i}"), "do task", "do it", true))
                .unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let rules_file = dir.path().join("AGENTS.md");
        let skills_dir = dir.path().join("skills");
        let report = improve(
            &store,
            &ImproveOptions {
                rules_file: Some(rules_file.clone()),
                skills_dir: Some(skills_dir.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(report.rules.len(), 1);
        assert_eq!(report.skills.len(), 1);
        assert!(!report.applied);
        assert!(!report.rules[0].written);
        assert!(!report.skills[0].created);
        assert!(!rules_file.exists());
        assert!(!skills_dir.exists());
        assert!(store.get_block("ErrorPattern_Auto_fp").unwrap().is_none());
    }
}
