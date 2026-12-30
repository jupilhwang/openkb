//! `openkb install` — install MCP config, skill, instructions, and hooks for agent clients.

use std::path::{Path, PathBuf};

use clap::Args;
use serde_json::{json, Value};

use crate::cli::daemon_cmd::install_launchd_agent;
use crate::config::Config;

const CLAUDE_SKILL_MD: &str = include_str!("../../integrations/claude/skills/openkb/SKILL.md");
const CODEX_SKILL_MD: &str = include_str!("../../integrations/codex/skills/openkb/SKILL.md");
const GEMINI_SKILL_MD: &str = include_str!("../../integrations/gemini/skills/openkb/SKILL.md");
const OPENCODE_SKILL_MD: &str = include_str!("../../integrations/opencode/skills/openkb/SKILL.md");
const CLAUDE_MCP_SETUP_MD: &str =
    include_str!("../../integrations/claude/skills/openkb/mcp-setup.md");
const OPENCODE_MCP_SETUP_MD: &str =
    include_str!("../../integrations/opencode/skills/openkb/mcp-setup.md");
const CLAUDE_INSTRUCTIONS: &str = include_str!("../../integrations/claude/instructions/openkb.md");
const CLAUDE_PLUGIN_JSON: &str =
    include_str!("../../integrations/claude/.claude-plugin/plugin.json");
const CLAUDE_CMD_SEARCH: &str = include_str!("../../integrations/claude/commands/openkb-search.md");
const CLAUDE_CMD_RECALL: &str = include_str!("../../integrations/claude/commands/openkb-recall.md");
const CLAUDE_CMD_SAVE: &str = include_str!("../../integrations/claude/commands/openkb-save.md");
/// Claude Code hook events routed to `openkb hook`, with timeouts in seconds.
const CLAUDE_HOOK_EVENTS: [(&str, u32); 5] = [
    ("SessionStart", 10),
    ("UserPromptSubmit", 10),
    ("SubagentStart", 10),
    ("PostCompact", 10),
    ("SessionEnd", 10),
];
const OPENCODE_PLUGIN_JS: &str = include_str!("../../integrations/opencode/plugins/openkb.js");
const CODEX_AGENTS_MD: &str = include_str!("../../integrations/codex/AGENTS.md");
const GEMINI_MD: &str = include_str!("../../integrations/gemini/GEMINI.md");
const GEMINI_EXT_JSON: &str = include_str!("../../integrations/gemini/gemini-extension.json");
const GEMINI_CMD_SEARCH: &str =
    include_str!("../../integrations/gemini/commands/openkb-search.toml");
const GEMINI_CMD_RECALL: &str =
    include_str!("../../integrations/gemini/commands/openkb-recall.toml");

#[derive(Args, Debug)]
#[command(
    long_about = "Install openkb MCP configuration, skill files, instruction snippets, and (for Claude) hooks into AI coding agent config directories. Existing files are backed up and updates are idempotent. Supports --dry-run.",
    after_help = "EXAMPLES:\n  openkb install --dry-run\n  openkb install --agent claude,codex,gemini,opencode\n  openkb install --agent claude --openkb-bin /usr/local/bin/openkb\n  openkb install --agent opencode"
)]
pub struct InstallArgs {
    /// Comma-separated agents: claude, codex, gemini, opencode (or all).
    #[arg(long, default_value = "claude,codex,gemini,opencode")]
    pub agent: String,
    /// Show planned actions without writing anything.
    #[arg(long)]
    pub dry_run: bool,
    /// Path to the openkb binary to reference in client configs.
    #[arg(long)]
    pub openkb_bin: Option<String>,
    /// URL advertised to clients for the HTTP MCP daemon.
    #[arg(long, default_value = "http://127.0.0.1:7777/mcp")]
    pub mcp_url: String,
    /// HTTP port for the launchd daemon plist.
    #[arg(long, default_value_t = 7777)]
    pub daemon_port: u16,
    /// Do not install the launchd HTTP daemon.
    #[arg(long)]
    pub no_daemon: bool,
    /// Override home directory (testing).
    #[arg(long, hide = true)]
    pub home: Option<PathBuf>,
}

struct Installer {
    home: PathBuf,
    bin: String,
    mcp_url: String,
    dry_run: bool,
    actions: Vec<String>,
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&paths) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn backup_path(path: &Path) -> PathBuf {
    let ts = chrono::Utc::now().timestamp();
    PathBuf::from(format!("{}.bak-openkb-{ts}", path.display()))
}

impl Installer {
    fn write_file(&mut self, path: &Path, content: &str, executable: bool) -> anyhow::Result<()> {
        if let Ok(existing) = std::fs::read_to_string(path) {
            if existing == content {
                self.actions.push(format!("unchanged {}", path.display()));
                return Ok(());
            }
        }
        if self.dry_run {
            self.actions.push(format!("would write {}", path.display()));
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if path.exists() {
            let backup = backup_path(path);
            std::fs::copy(path, &backup)?;
            self.actions.push(format!("backup {}", backup.display()));
        }
        std::fs::write(path, content)?;
        #[cfg(unix)]
        if executable {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(path)?.permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(path, perms)?;
        }
        let _ = executable;
        self.actions.push(format!("wrote {}", path.display()));
        Ok(())
    }

    fn append_marked(&mut self, path: &Path, snippet: &str) -> anyhow::Result<()> {
        let existing = std::fs::read_to_string(path).unwrap_or_default();
        if existing.contains("<!-- openkb:start -->") {
            self.actions.push(format!("unchanged {}", path.display()));
            return Ok(());
        }
        let mut content = existing;
        if !content.is_empty() && !content.ends_with('\n') {
            content.push('\n');
        }
        if !content.is_empty() {
            content.push('\n');
        }
        content.push_str(snippet.trim_end());
        content.push('\n');
        self.write_file(path, &content, false)
    }

    fn merge_mcp_server_json(&mut self, path: &Path, entry: Value) -> anyhow::Result<()> {
        let existing = std::fs::read_to_string(path).unwrap_or_default();
        let mut value: Value = if existing.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(&existing).unwrap_or_else(|_| json!({}))
        };
        if !value.is_object() {
            value = json!({});
        }
        let obj = value.as_object_mut().expect("object");
        let servers = obj
            .entry("mcpServers".to_string())
            .or_insert_with(|| json!({}));
        if !servers.is_object() {
            *servers = json!({});
        }
        if servers.get("openkb") == Some(&entry) {
            self.actions.push(format!("unchanged {}", path.display()));
            return Ok(());
        }
        servers
            .as_object_mut()
            .expect("object")
            .insert("openkb".to_string(), entry);
        let mut text = serde_json::to_string_pretty(&value)?;
        text.push('\n');
        self.write_file(path, &text, false)
    }

    /// Route every openkb hook event to `<bin> hook` in Claude settings.json.
    /// Earlier openkb hook commands are replaced; other hooks are kept.
    fn merge_claude_hooks(&mut self, path: &Path) -> anyhow::Result<()> {
        let existing = std::fs::read_to_string(path).unwrap_or_default();
        let mut value: Value = serde_json::from_str(&existing).unwrap_or_else(|_| json!({}));
        if !value.is_object() {
            value = json!({});
        }
        let before = value.clone();
        let command = format!("{} hook", self.bin);
        let hooks = value
            .as_object_mut()
            .expect("object")
            .entry("hooks".to_string())
            .or_insert_with(|| json!({}));
        if !hooks.is_object() {
            *hooks = json!({});
        }
        let hooks = hooks.as_object_mut().expect("object");
        for (event, timeout) in CLAUDE_HOOK_EVENTS {
            let groups = hooks.entry(event.to_string()).or_insert_with(|| json!([]));
            if !groups.is_array() {
                *groups = json!([]);
            }
            let groups = groups.as_array_mut().expect("array");
            for group in groups.iter_mut() {
                if let Some(list) = group["hooks"].as_array_mut() {
                    list.retain(|h| !h["command"].as_str().unwrap_or("").contains("openkb"));
                }
            }
            groups.retain(|g| g["hooks"].as_array().map(|l| !l.is_empty()).unwrap_or(true));
            groups.push(
                json!({"hooks": [{"type": "command", "command": command, "timeout": timeout}]}),
            );
        }
        if value == before {
            self.actions.push(format!("unchanged {}", path.display()));
            return Ok(());
        }
        let mut text = serde_json::to_string_pretty(&value)?;
        text.push('\n');
        self.write_file(path, &text, false)
    }

    fn upsert_opencode_remote(&mut self, path: &Path) -> anyhow::Result<()> {
        let existing = std::fs::read_to_string(path).unwrap_or_default();
        let escaped_url = self.mcp_url.replace('\\', "\\\\").replace('"', "\\\"");
        let object = format!(
            "{{\n      \"type\": \"remote\",\n      \"url\": \"{escaped_url}\",\n      \"enabled\": true,\n      \"timeout\": 30000\n    }}"
        );
        let content = if existing.trim().is_empty() {
            format!("{{\n  \"mcp\": {{\n    \"openkb\": {object}\n  }}\n}}\n")
        } else if let Some((start, end)) = find_opencode_openkb_span(&existing) {
            let mut out = String::with_capacity(existing.len() + object.len());
            out.push_str(&existing[..start]);
            out.push_str(&object);
            out.push_str(&existing[end..]);
            out
        } else if let Some(idx) = existing.find("\"mcp\"") {
            let rest = &existing[idx..];
            let brace = rest
                .find('{')
                .ok_or_else(|| anyhow::anyhow!("opencode.json has malformed mcp section"))?
                + idx
                + 1;
            let entry = format!("\n    \"openkb\": {object},");
            let mut out = String::with_capacity(existing.len() + entry.len());
            out.push_str(&existing[..brace]);
            out.push_str(&entry);
            out.push_str(&existing[brace..]);
            out
        } else {
            let trimmed = existing.trim_end();
            let without_brace = trimmed.strip_suffix('}').unwrap_or(trimmed);
            format!("{without_brace},\n  \"mcp\": {{\n    \"openkb\": {object}\n  }}\n}}\n")
        };
        self.write_file(path, &content, false)
    }

    fn upsert_codex_http(&mut self, path: &Path) -> anyhow::Result<()> {
        let existing = std::fs::read_to_string(path).unwrap_or_default();
        let url = self.mcp_url.replace('\\', "\\\\").replace('"', "\\\"");
        let block = format!("[mcp_servers.openkb]\nurl = \"{url}\"");
        let mut kept: Vec<&str> = Vec::new();
        let mut skipping = false;
        for line in existing.lines() {
            let trimmed = line.trim();
            if trimmed == "[mcp_servers.openkb]" {
                skipping = true;
                continue;
            }
            if skipping {
                if trimmed.starts_with('[') && trimmed.ends_with(']') {
                    skipping = false;
                } else {
                    continue;
                }
            }
            kept.push(line);
        }
        while kept.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
            kept.pop();
        }
        let mut content = kept.join("\n");
        if !content.is_empty() {
            content.push_str("\n\n");
        }
        content.push_str(&block);
        content.push('\n');
        self.write_file(path, &content, false)
    }

    fn install_claude(&mut self) -> anyhow::Result<()> {
        let base = self.home.join(".claude");
        let entry = json!({"type": "http", "url": self.mcp_url});
        self.merge_mcp_server_json(&base.join("settings.json"), entry.clone())?;
        let legacy_claude_json = self.home.join(".claude.json");
        if legacy_claude_json.exists() {
            self.merge_mcp_server_json(&legacy_claude_json, entry.clone())?;
        }
        self.append_marked(&base.join("CLAUDE.md"), CLAUDE_INSTRUCTIONS)?;
        self.write_file(&base.join("skills/openkb/SKILL.md"), CLAUDE_SKILL_MD, false)?;
        self.write_file(
            &base.join("skills/openkb/references/mcp-setup.md"),
            CLAUDE_MCP_SETUP_MD,
            false,
        )?;
        let plugin = base.join("plugins/openkb");
        self.write_file(
            &plugin.join(".claude-plugin/plugin.json"),
            CLAUDE_PLUGIN_JSON,
            false,
        )?;
        let mcp_json = serde_json::to_string_pretty(&json!({
            "mcpServers": {"openkb": {"type": "http", "url": self.mcp_url}}
        }))? + "\n";
        self.write_file(&plugin.join(".mcp.json"), &mcp_json, false)?;
        self.write_file(
            &plugin.join("skills/openkb/SKILL.md"),
            CLAUDE_SKILL_MD,
            false,
        )?;
        self.write_file(
            &plugin.join("commands/openkb-search.md"),
            CLAUDE_CMD_SEARCH,
            false,
        )?;
        self.write_file(
            &plugin.join("commands/openkb-recall.md"),
            CLAUDE_CMD_RECALL,
            false,
        )?;
        self.write_file(
            &plugin.join("commands/openkb-save.md"),
            CLAUDE_CMD_SAVE,
            false,
        )?;
        self.merge_claude_hooks(&base.join("settings.json"))
    }

    fn install_codex(&mut self) -> anyhow::Result<()> {
        let base = self.home.join(".codex");
        self.upsert_codex_http(&base.join("config.toml"))?;
        self.append_marked(&base.join("AGENTS.md"), CODEX_AGENTS_MD)?;
        self.write_file(&base.join("skills/openkb/SKILL.md"), CODEX_SKILL_MD, false)?;
        Ok(())
    }

    fn install_gemini(&mut self) -> anyhow::Result<()> {
        let base = self.home.join(".gemini");
        let entry = json!({"httpUrl": self.mcp_url});
        self.merge_mcp_server_json(&base.join("settings.json"), entry.clone())?;
        self.merge_mcp_server_json(&base.join("config/mcp_config.json"), entry)?;
        self.append_marked(&base.join("GEMINI.md"), GEMINI_MD)?;
        self.write_file(&base.join("skills/openkb/SKILL.md"), GEMINI_SKILL_MD, false)?;
        let ext = base.join("extensions/openkb");
        let ext_json = serde_json::to_string_pretty(&json!({
            "name": "openkb",
            "version": "0.1.0",
            "description": "Local knowledge and memory engine MCP server + skill for Gemini CLI",
            "contextFileName": "GEMINI.md",
            "mcpServers": {"openkb": {"httpUrl": self.mcp_url}}
        }))? + "\n";
        let _ = GEMINI_EXT_JSON;
        self.write_file(&ext.join("gemini-extension.json"), &ext_json, false)?;
        self.write_file(&ext.join("GEMINI.md"), GEMINI_MD, false)?;
        self.write_file(
            &ext.join("commands/openkb-search.toml"),
            GEMINI_CMD_SEARCH,
            false,
        )?;
        self.write_file(
            &ext.join("commands/openkb-recall.toml"),
            GEMINI_CMD_RECALL,
            false,
        )?;
        self.write_file(&ext.join("skills/openkb/SKILL.md"), GEMINI_SKILL_MD, false)?;
        Ok(())
    }

    fn install_opencode(&mut self) -> anyhow::Result<()> {
        let base = self.home.join(".config/opencode");
        // OpenCode loads both files and writes to opencode.jsonc when it exists.
        let config = if base.join("opencode.jsonc").exists() {
            base.join("opencode.jsonc")
        } else {
            base.join("opencode.json")
        };
        self.upsert_opencode_remote(&config)?;
        let plugin = OPENCODE_PLUGIN_JS.replace(
            "__OPENKB_BIN__",
            &self.bin.replace('\\', "\\\\").replace('"', "\\\""),
        );
        self.write_file(&base.join("plugins/openkb.js"), &plugin, false)?;
        self.write_file(
            &base.join("skills/openkb/SKILL.md"),
            OPENCODE_SKILL_MD,
            false,
        )?;
        self.write_file(
            &base.join("skills/openkb/references/mcp-setup.md"),
            OPENCODE_MCP_SETUP_MD,
            false,
        )?;
        Ok(())
    }
}

fn find_matching_brace(text: &str, open: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut i = open;
    let mut in_str = false;
    let mut esc = false;
    while i < bytes.len() {
        let c = bytes[i];
        if in_str {
            if esc {
                esc = false;
            } else if c == b'\\' {
                esc = true;
            } else if c == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match c {
            b'"' => in_str = true,
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i += 2;
                continue;
            }
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn find_opencode_openkb_span(text: &str) -> Option<(usize, usize)> {
    let key = "\"openkb\"";
    let mut search_from = 0usize;
    while let Some(rel) = text[search_from..].find(key) {
        let key_start = search_from + rel;
        let mut i = key_start + key.len();
        let bytes = text.as_bytes();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b':' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'{' {
                let close = find_matching_brace(text, i)?;
                return Some((i, close + 1));
            }
        }
        search_from = key_start + key.len();
    }
    None
}

pub fn execute(args: &InstallArgs) -> anyhow::Result<()> {
    let home = match &args.home {
        Some(h) => h.clone(),
        None => dirs::home_dir().ok_or_else(|| anyhow::anyhow!("cannot determine home dir"))?,
    };
    let bin = args
        .openkb_bin
        .clone()
        .or_else(|| find_in_path("openkb").map(|p| p.to_string_lossy().into_owned()))
        .or_else(|| {
            let candidate = home.join(".cargo/bin/openkb");
            candidate
                .is_file()
                .then(|| candidate.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "openkb".to_string());

    let agents: Vec<String> = args
        .agent
        .split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .flat_map(|s| {
            if s == "all" {
                vec![
                    "claude".to_string(),
                    "codex".to_string(),
                    "gemini".to_string(),
                    "opencode".to_string(),
                ]
            } else {
                vec![s]
            }
        })
        .collect();
    for a in &agents {
        if !matches!(a.as_str(), "claude" | "codex" | "gemini" | "opencode") {
            anyhow::bail!("unknown agent '{a}': use claude, codex, gemini, opencode, or all");
        }
    }

    let cache_dir = Config::from_env().cache_dir;
    let mut installer = Installer {
        home: home.clone(),
        bin: bin.clone(),
        mcp_url: args.mcp_url.clone(),
        dry_run: args.dry_run,
        actions: Vec::new(),
    };
    for agent in &agents {
        match agent.as_str() {
            "claude" => installer.install_claude()?,
            "codex" => installer.install_codex()?,
            "gemini" => installer.install_gemini()?,
            "opencode" => installer.install_opencode()?,
            _ => {}
        }
    }
    let mut all_actions = installer.actions.clone();
    if !args.no_daemon {
        let register = args.home.is_none() && cfg!(target_os = "macos");
        let daemon_actions = install_launchd_agent(
            &home,
            &bin,
            args.daemon_port,
            &cache_dir,
            args.dry_run,
            register,
        )?;
        all_actions.extend(daemon_actions);
    }
    let prefix = if args.dry_run { "[dry-run] " } else { "" };
    for action in &all_actions {
        println!("{prefix}{action}");
    }
    println!(
        "{}openkb install complete for: {}",
        prefix,
        agents.join(", ")
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(home: &Path, agents: &str, dry_run: bool) -> InstallArgs {
        InstallArgs {
            agent: agents.to_string(),
            dry_run,
            openkb_bin: Some("/opt/test/bin/openkb".to_string()),
            home: Some(home.to_path_buf()),
            mcp_url: "http://127.0.0.1:7777/mcp".to_string(),
            daemon_port: 7777,
            no_daemon: false,
        }
    }

    #[test]
    fn installs_all_clients_idempotently_with_backups() {
        let home = tempfile::TempDir::new().unwrap();
        let opencode = home.path().join(".config/opencode/opencode.json");
        std::fs::create_dir_all(opencode.parent().unwrap()).unwrap();
        std::fs::write(
            &opencode,
            "{\n  \"mcp\": {\n    \"openviking\": {\"type\": \"local\", \"command\": [\"node\", \"x\"]},\n  },\n  // keep comment\n  \"model\": \"x\"\n}\n",
        )
        .unwrap();
        let claude_md = home.path().join(".claude/CLAUDE.md");
        std::fs::create_dir_all(claude_md.parent().unwrap()).unwrap();
        std::fs::write(&claude_md, "@RTK.md\n").unwrap();

        execute(&args(home.path(), "all", false)).unwrap();

        let claude_settings: Value = serde_json::from_str(
            &std::fs::read_to_string(home.path().join(".claude/settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(claude_settings["mcpServers"]["openkb"]["type"], "http");
        assert_eq!(
            claude_settings["mcpServers"]["openkb"]["url"],
            "http://127.0.0.1:7777/mcp"
        );
        assert!(std::fs::read_to_string(&claude_md)
            .unwrap()
            .contains("<!-- openkb:start -->"));
        assert!(home.path().join(".claude/skills/openkb/SKILL.md").exists());
        for (event, _) in CLAUDE_HOOK_EVENTS {
            assert_eq!(
                claude_settings["hooks"][event][0]["hooks"][0]["command"],
                "/opt/test/bin/openkb hook",
                "{event}"
            );
        }
        assert!(home.path().join(".claude/skills/openkb/SKILL.md").exists());
        assert!(std::fs::read_dir(home.path().join(".claude"))
            .unwrap()
            .any(|e| {
                e.unwrap()
                    .file_name()
                    .to_string_lossy()
                    .contains("CLAUDE.md.bak-openkb")
            }));

        let codex = std::fs::read_to_string(home.path().join(".codex/config.toml")).unwrap();
        assert!(codex.contains("[mcp_servers.openkb]"));
        assert!(codex.contains("url = \"http://127.0.0.1:7777/mcp\""));
        assert!(!codex.contains("command = "));
        assert!(home.path().join(".codex/AGENTS.md").exists());
        assert!(home.path().join(".codex/skills/openkb/SKILL.md").exists());

        let gemini: Value = serde_json::from_str(
            &std::fs::read_to_string(home.path().join(".gemini/settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            gemini["mcpServers"]["openkb"]["httpUrl"],
            "http://127.0.0.1:7777/mcp"
        );
        assert!(home.path().join(".gemini/GEMINI.md").exists());
        assert!(home
            .path()
            .join(".gemini/extensions/openkb/gemini-extension.json")
            .exists());
        assert!(home.path().join(".gemini/skills/openkb/SKILL.md").exists());

        let oc = std::fs::read_to_string(&opencode).unwrap();
        assert!(oc.contains("\"openviking\""));
        assert!(oc.contains("\"openkb\""));
        assert!(oc.contains("// keep comment"));
        assert!(oc.contains("\"type\": \"remote\""));
        assert!(oc.contains("\"url\": \"http://127.0.0.1:7777/mcp\""));
        assert!(home
            .path()
            .join(".config/opencode/skills/openkb/SKILL.md")
            .exists());
        let plugin =
            std::fs::read_to_string(home.path().join(".config/opencode/plugins/openkb.js"))
                .unwrap();
        assert!(plugin.contains("const OPENKB_BIN = \"/opt/test/bin/openkb\";"));
        assert!(!plugin.contains("__OPENKB_BIN__"));

        let before = std::fs::read_to_string(&opencode).unwrap();
        let claude_before = std::fs::read_to_string(&claude_md).unwrap();
        execute(&args(home.path(), "all", false)).unwrap();
        assert_eq!(std::fs::read_to_string(&opencode).unwrap(), before);
        let claude_after = std::fs::read_to_string(&claude_md).unwrap();
        assert_eq!(claude_before, claude_after);
        assert_eq!(claude_after.matches("<!-- openkb:start -->").count(), 1);
    }

    #[test]
    fn claude_hooks_replace_old_openkb_hooks_and_keep_others() {
        let home = tempfile::TempDir::new().unwrap();
        let settings = home.path().join(".claude/settings.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(
            &settings,
            json!({"hooks": {
                "UserPromptSubmit": [{"hooks": [
                    {"type": "command", "command": "/home/x/.config/openkb/recall.sh"},
                    {"type": "command", "command": "other-tool notify"}
                ]}],
                "SessionEnd": [{"hooks": [
                    {"type": "command", "command": "/home/x/.claude/plugins/openkb/hooks/session-end.sh"}
                ]}]
            }})
            .to_string(),
        )
        .unwrap();

        execute(&args(home.path(), "claude", false)).unwrap();
        let text = std::fs::read_to_string(&settings).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        let cmds = |event: &str| -> Vec<String> {
            v["hooks"][event]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|g| g["hooks"].as_array().unwrap().iter())
                .map(|h| h["command"].as_str().unwrap().to_string())
                .collect()
        };
        assert_eq!(
            cmds("UserPromptSubmit"),
            ["other-tool notify", "/opt/test/bin/openkb hook"]
        );
        assert_eq!(cmds("SessionEnd"), ["/opt/test/bin/openkb hook"]);
        assert_eq!(v["hooks"]["SubagentStart"][0]["hooks"][0]["timeout"], 10);

        execute(&args(home.path(), "claude", false)).unwrap();
        assert_eq!(
            std::fs::read_to_string(&settings).unwrap(),
            text,
            "second run is a no-op"
        );
    }

    #[test]
    fn opencode_prefers_existing_jsonc_config() {
        let home = tempfile::TempDir::new().unwrap();
        let base = home.path().join(".config/opencode");
        std::fs::create_dir_all(&base).unwrap();
        let json = "{\n  \"plugins\": [\"x\"]\n}\n";
        std::fs::write(base.join("opencode.json"), json).unwrap();
        std::fs::write(
            base.join("opencode.jsonc"),
            "{\n  // mine\n  \"mcp\": {}\n}\n",
        )
        .unwrap();

        execute(&args(home.path(), "opencode", false)).unwrap();

        let jsonc = std::fs::read_to_string(base.join("opencode.jsonc")).unwrap();
        assert!(jsonc.contains("\"openkb\": {"), "{jsonc}");
        assert!(jsonc.contains("// mine"));
        assert_eq!(
            std::fs::read_to_string(base.join("opencode.json")).unwrap(),
            json
        );
    }

    #[test]
    fn dry_run_writes_nothing() {
        let home = tempfile::TempDir::new().unwrap();
        execute(&args(home.path(), "claude,codex,gemini,opencode", true)).unwrap();
        assert!(!home.path().join(".claude/settings.json").exists());
        assert!(!home.path().join(".codex/config.toml").exists());
        assert!(!home.path().join(".gemini/settings.json").exists());
        assert!(!home.path().join(".config/opencode/opencode.json").exists());
        assert!(!home
            .path()
            .join("Library/LaunchAgents/com.openkb.serve.plist")
            .exists());
    }

    #[test]
    fn rejects_unknown_agent() {
        let home = tempfile::TempDir::new().unwrap();
        assert!(execute(&args(home.path(), "bogus", false)).is_err());
    }

    #[test]
    fn parses_install_command() {
        use crate::cli::Cli;
        use clap::Parser;
        let cli =
            Cli::try_parse_from(["openkb", "install", "--agent", "claude", "--dry-run"]).unwrap();
        match cli.command {
            crate::cli::Commands::Install(ref a) => {
                assert_eq!(a.agent, "claude");
                assert!(a.dry_run);
            }
            other => panic!("expected Install, got {other:?}"),
        }
    }

    #[test]
    fn claude_json_and_opencode_preserve_existing_values() {
        let home = tempfile::TempDir::new().unwrap();
        std::fs::write(
            home.path().join(".claude.json"),
            r#"{"firstStartTime":"2026-01-01","mcpServers":{"other":{"command":"x"}}}"#,
        )
        .unwrap();
        let oc = home.path().join(".config/opencode/opencode.json");
        std::fs::create_dir_all(oc.parent().unwrap()).unwrap();
        std::fs::write(
            &oc,
            "{\n  \"mcp\": {\n    \"openkb\": {\n      \"type\": \"local\",\n      \"command\": [\"openkb\", \"serve\"],\n      \"enabled\": true,\n      \"timeout\": 15000\n    },\n  },\n  // keep\n  \"model\": \"m\"\n}\n",
        )
        .unwrap();
        execute(&args(home.path(), "claude,opencode", false)).unwrap();
        let cj: Value = serde_json::from_str(
            &std::fs::read_to_string(home.path().join(".claude.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(cj["firstStartTime"], "2026-01-01");
        assert_eq!(cj["mcpServers"]["other"]["command"], "x");
        assert_eq!(cj["mcpServers"]["openkb"]["type"], "http");
        let oc_text = std::fs::read_to_string(&oc).unwrap();
        assert!(oc_text.contains("// keep"));
        assert!(oc_text.contains("\"type\": \"remote\""));
        assert!(!oc_text.contains("\"type\": \"local\""));
        assert!(oc_text.contains("\"timeout\": 30000"));
    }
}
