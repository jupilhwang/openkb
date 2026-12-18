//! `openkb hook` — single entrypoint for Claude Code hooks.
//!
//! Reads the hook JSON on stdin and dispatches on `hook_event_name`:
//! - `SessionStart`: print the project recall pack.
//! - `UserPromptSubmit`: print openkb hits for the prompt.
//! - `SubagentStart`: inject openkb hits for the subagent task.
//! - `PostCompact` / `SessionEnd` / `Stop`: save a per-session snapshot block
//!   (`SessionEnd` also consolidates memory).
//!
//! A hook must never break the agent, so every failure is silent.

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use clap::Args;
use regex::Regex;
use serde_json::{json, Value};

use crate::cli::common;
use crate::memory_blocks::MemoryBlock;
use crate::types::{CONSOLIDATION_DECAY_THRESHOLD, CONSOLIDATION_SIMILARITY_THRESHOLD};

const RECALL_MIN_CHARS: usize = 12;
const RECALL_TOP_K: usize = 3;
const RECALL_TIMEOUT_SECS: u64 = 5;
const PROMPT_CHARS: usize = 200;
const PROMPTS_KEPT: usize = 15;
const SUMMARY_CHARS: usize = 2500;
const REPLY_CHARS: usize = 800;

#[derive(Args, Debug, Clone)]
pub struct HookArgs {
    /// Agent name recorded on session snapshots.
    #[arg(long, default_value = "claude")]
    pub agent: String,
}

pub async fn execute(args: &HookArgs) -> anyhow::Result<()> {
    let mut raw = String::new();
    let _ = std::io::stdin().read_to_string(&mut raw);
    let input: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    if let Some(out) = dispatch(&input, &args.agent).await {
        println!("{out}");
    }
    Ok(())
}

async fn dispatch(input: &Value, agent: &str) -> Option<String> {
    let event = input["hook_event_name"].as_str()?;
    let project = project_name(Path::new(input["cwd"].as_str().unwrap_or(".")));
    match event {
        "SessionStart" => {
            let store = common::init_memory_store().ok()?;
            let _ = crate::cli::memory_cmd::actions::handle_recall(
                &store,
                "session_start",
                Some(&project),
                false,
            );
            None
        }
        "UserPromptSubmit" => recall(input["prompt"].as_str()?).await,
        "SubagentStart" => {
            let transcript = std::fs::read_to_string(input["transcript_path"].as_str()?).ok()?;
            let agent_type = input["agent_type"].as_str().unwrap_or("general-purpose");
            let hits = recall(&subagent_task(&transcript, agent_type)?).await?;
            Some(
                json!({"hookSpecificOutput": {
                    "hookEventName": "SubagentStart",
                    "additionalContext": hits,
                }})
                .to_string(),
            )
        }
        "PostCompact" | "SessionEnd" | "Stop" => {
            save_snapshot(input, event, &project, agent);
            None
        }
        _ => None,
    }
}

/// Git top-level directory name, else the cwd name.
fn project_name(cwd: &Path) -> String {
    let root = cwd
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(cwd);
    root.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "global".to_string())
}

async fn recall(query: &str) -> Option<String> {
    if std::env::var("OPENKB_RECALL").as_deref() == Ok("0") {
        return None;
    }
    let query = query.trim();
    if query.chars().count() < RECALL_MIN_CHARS || query.starts_with('/') || query.starts_with('<')
    {
        return None;
    }
    let query: String = query.chars().take(2000).collect();
    let port = std::env::var("OPENKB_HTTP_PORT").unwrap_or_else(|_| "7777".to_string());
    let body: Value = reqwest::Client::new()
        .post(format!("http://127.0.0.1:{port}/openkb/query"))
        .timeout(Duration::from_secs(RECALL_TIMEOUT_SECS))
        .json(&json!({"query": query, "top_k": RECALL_TOP_K, "expand": false}))
        .send()
        .await
        .ok()?
        .json()
        .await
        .ok()?;
    format_hits(&body)
}

fn format_hits(body: &Value) -> Option<String> {
    let lines: Vec<String> = body["results"]
        .as_array()?
        .iter()
        .map(|hit| {
            let snippet = clip(
                &hit["snippet"]
                    .as_str()
                    .unwrap_or("")
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
                70,
            );
            let target = hit["path"].as_str().or(hit["uri"].as_str()).unwrap_or("");
            format!(
                "- [{:.2}] {snippet} -- {target}",
                hit["score"].as_f64().unwrap_or(0.0)
            )
        })
        .collect();
    if lines.is_empty() {
        return None;
    }
    Some(format!(
        "<openkb-recall hint=\"Possibly-relevant openkb notes and memory. Read with openkb_get for full text; ignore if off-topic.\">\n{}\n</openkb-recall>",
        lines.join("\n")
    ))
}

/// The prompt of the latest Agent/Task tool call for this subagent type.
/// SubagentStart input carries no prompt, so read it from the parent transcript.
// ponytail: parallel subagents of the same type all match the last call.
fn subagent_task(transcript: &str, agent_type: &str) -> Option<String> {
    transcript.lines().rev().find_map(|line| {
        let entry: Value = serde_json::from_str(line).ok()?;
        entry["message"]["content"]
            .as_array()?
            .iter()
            .rev()
            .find_map(|item| {
                let name = item["name"].as_str()?;
                if item["type"] != "tool_use" || !matches!(name, "Agent" | "Task") {
                    return None;
                }
                let input = &item["input"];
                let kind = input["subagent_type"].as_str().unwrap_or("general-purpose");
                (kind == agent_type).then(|| input["prompt"].as_str().map(String::from))?
            })
    })
}

#[derive(Default, Debug)]
struct Digest {
    title: String,
    started: String,
    branch: String,
    summary: Option<String>,
    prompts: Vec<String>,
    last_reply: String,
}

/// Main-thread facts from a Claude transcript (JSONL). Prompts reset at each
/// compaction because the compact summary already covers them.
fn digest_transcript(jsonl: &str) -> Digest {
    let mut d = Digest::default();
    for line in jsonl.lines() {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if d.started.is_empty() {
            if let Some(ts) = entry["timestamp"].as_str() {
                d.started = ts.to_string();
            }
        }
        if let Some(branch) = entry["gitBranch"].as_str() {
            d.branch = branch.to_string();
        }
        if entry["isSidechain"] == true || entry["isMeta"] == true {
            continue;
        }
        let text = text_of(&entry["message"]["content"]);
        match entry["type"].as_str() {
            Some("ai-title") => d.title = redact(entry["aiTitle"].as_str().unwrap_or("")),
            Some("user") if entry["isCompactSummary"] == true => {
                d.summary = text;
                d.prompts.clear();
            }
            Some("user") => {
                if let Some(t) = text.filter(|t| !t.starts_with('<')) {
                    d.prompts.push(t);
                }
            }
            Some("assistant") => {
                if let Some(t) = text {
                    d.last_reply = t;
                }
            }
            _ => {}
        }
    }
    d
}

fn text_of(content: &Value) -> Option<String> {
    let text = match content {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .filter(|i| i["type"] == "text")
            .filter_map(|i| i["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => return None,
    };
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn clip(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

/// Mask credentials and long digit runs (account, card, phone numbers).
fn redact(text: &str) -> String {
    let rules = [
        (
            r"(?i)\b(api[_-]?key|secret|token|password|passwd|pwd)(\s*[:=]\s*)\S+",
            "$1$2[REDACTED]",
        ),
        (
            r"\b(sk-[A-Za-z0-9_-]{16,}|ghp_[A-Za-z0-9]{20,}|xox[abp]-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{16})",
            "[REDACTED]",
        ),
        (r"\d(?:[ -]?\d){9,}", "[REDACTED-NUM]"),
    ];
    rules.iter().fold(text.to_string(), |acc, (pattern, rep)| {
        Regex::new(pattern)
            .expect("static regex")
            .replace_all(&acc, *rep)
            .into_owned()
    })
}

fn render_snapshot(d: &Digest, meta: &str) -> String {
    let mut out = format!(
        "# {}\n{meta}\n",
        if d.title.is_empty() {
            "(untitled session)"
        } else {
            &d.title
        }
    );
    if let Some(summary) = &d.summary {
        // Claude prefixes compact summaries with a continuation preamble.
        let body = summary
            .split_once("\nSummary:\n")
            .map_or(summary.as_str(), |(_, b)| b);
        out += &format!(
            "\n## Summary\n{}\n",
            clip(&redact(body.trim()), SUMMARY_CHARS)
        );
    }
    if !d.prompts.is_empty() {
        out += "\n## Prompts\n";
        let skip = d.prompts.len().saturating_sub(PROMPTS_KEPT);
        for p in &d.prompts[skip..] {
            out += &format!("- {}\n", clip(&redact(&p.replace('\n', " ")), PROMPT_CHARS));
        }
    }
    if !d.last_reply.is_empty() {
        out += &format!(
            "\n## Last reply\n{}\n",
            clip(&redact(&d.last_reply), REPLY_CHARS)
        );
    }
    out
}

fn save_snapshot(input: &Value, event: &str, project: &str, agent: &str) -> Option<()> {
    let session = input["session_id"].as_str()?;
    let transcript = input["transcript_path"]
        .as_str()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    let mut digest = digest_transcript(&transcript);
    if let Some(summary) = input["compact_summary"].as_str() {
        digest.summary = Some(summary.to_string());
        digest.prompts.clear();
    }
    if digest.summary.is_none() && digest.prompts.is_empty() {
        return None;
    }
    let short: String = session.chars().take(8).collect();
    let meta = format!(
        "agent: {agent} | project: {project} | branch: {} | session: {session} | started: {} | saved: {} ({event})",
        digest.branch,
        digest.started,
        chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ"),
    );
    let block = MemoryBlock {
        label: format!("Session_{project}_{short}"),
        content: render_snapshot(&digest, &meta),
        description: clip(&digest.title, 120),
        scope: "project".to_string(),
        project: Some(project.to_string()),
        tags: vec![
            "session-snapshot".to_string(),
            format!("agent:{agent}"),
            format!("project:{project}"),
        ],
        importance: 0.6,
        memory_type: "session-snapshot".to_string(),
        ..MemoryBlock::default()
    };
    let store = common::init_memory_store().ok()?;
    store.set_block(&block).ok()?;
    if event == "SessionEnd" {
        let _ = store.consolidate(
            CONSOLIDATION_DECAY_THRESHOLD,
            CONSOLIDATION_SIMILARITY_THRESHOLD,
            true,
        );
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(v: Value) -> String {
        v.to_string()
    }

    fn transcript() -> String {
        [
            line(json!({"type":"user","timestamp":"2026-12-18T01:00:00Z","gitBranch":"main","message":{"content":"first question about deploys"}})),
            line(json!({"type":"ai-title","aiTitle":"Deploy work"})),
            line(json!({"type":"ai-title","aiTitle":"Deploy work 0101234567890"})),
            line(json!({"type":"ai-title","aiTitle":"Deploy work"})),
            line(json!({"type":"user","isCompactSummary":true,"message":{"content":"This session is being continued.\n<system-reminder>x</system-reminder>\nSummary:\nSummary of earlier work"}})),
            line(json!({"type":"user","message":{"content":"<command-name>/clear</command-name>"}})),
            line(json!({"type":"user","isMeta":true,"message":{"content":"meta text"}})),
            line(json!({"type":"user","message":{"content":[{"type":"tool_result","content":"x"}]}})),
            line(json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":"Agent","input":{"subagent_type":"Explore","prompt":"find the deploy script"}}]}})),
            line(json!({"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"sidechain reply"}]}})),
            line(json!({"type":"user","message":{"content":"my account is 110-123-456789, fix it"}})),
            line(json!({"type":"assistant","message":{"content":[{"type":"thinking"},{"type":"text","text":"Done."}]}})),
        ]
        .join("\n")
    }

    #[test]
    fn digest_keeps_main_thread_prompts_after_last_compaction() {
        let d = digest_transcript(&transcript());
        assert_eq!(d.title, "Deploy work");
        assert_eq!(d.started, "2026-12-18T01:00:00Z");
        assert_eq!(d.branch, "main");
        assert!(d
            .summary
            .as_deref()
            .unwrap()
            .ends_with("Summary of earlier work"));
        assert_eq!(d.prompts, vec!["my account is 110-123-456789, fix it"]);
        assert_eq!(d.last_reply, "Done.");
    }

    #[test]
    fn digest_redacts_title() {
        let t = line(json!({"type":"ai-title","aiTitle":"Call 0101234567890"}));
        assert_eq!(digest_transcript(&t).title, "Call [REDACTED-NUM]");
    }

    #[test]
    fn snapshot_redacts_numbers_and_secrets() {
        let mut d = digest_transcript(&transcript());
        d.prompts
            .push("token=abc123 and sk-abcdefghijklmnopqrstu on 2026-12-18".to_string());
        let out = render_snapshot(&d, "meta");
        assert!(!out.contains("456789"), "{out}");
        assert!(!out.contains("abc123"), "{out}");
        assert!(!out.contains("sk-abcdefghijklmnopqrstu"), "{out}");
        assert!(out.contains("2026-12-18"), "dates stay readable: {out}");
        assert!(
            out.starts_with("# Deploy work\nmeta\n\n## Summary\nSummary of earlier work\n"),
            "{out}"
        );
    }

    #[test]
    fn subagent_task_matches_agent_type() {
        let t = transcript();
        assert_eq!(
            subagent_task(&t, "Explore").as_deref(),
            Some("find the deploy script")
        );
        assert_eq!(subagent_task(&t, "Plan"), None);
    }

    #[test]
    fn format_hits_uses_uri_when_path_missing() {
        let body = json!({"results":[
            {"score":0.91,"snippet":"line one\n  line two","path":"/a/b.md"},
            {"score":0.4,"snippet":"memo","path":null,"uri":"memory://x"}
        ]});
        let out = format_hits(&body).unwrap();
        assert!(out.contains("- [0.91] line one line two -- /a/b.md"));
        assert!(out.contains("- [0.40] memo -- memory://x"));
        assert_eq!(format_hits(&json!({"results":[]})), None);
    }

    #[test]
    fn project_name_uses_git_root() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("myrepo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("src/deep")).unwrap();
        assert_eq!(project_name(&repo.join("src/deep")), "myrepo");
        assert_eq!(
            project_name(dir.path()),
            dir.path().file_name().unwrap().to_string_lossy()
        );
    }
}
