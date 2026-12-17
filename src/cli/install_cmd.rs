//! `openkb install` — install MCP config, skill, instructions, and hooks for agent clients.

use std::path::{Path, PathBuf};

use clap::Args;
use serde_json::{json, Value};

const SKILL_MD: &str = include_str!("../../skills/openkb/SKILL.md");
const MCP_SETUP_MD: &str = include_str!("../../skills/openkb/references/mcp-setup.md");
const CLAUDE_INSTRUCTIONS: &str = include_str!("../../integrations/claude/instructions/openkb.md");
const CLAUDE_PLUGIN_JSON: &str = include_str!("../../integrations/claude/.claude-plugin/plugin.json");
const CLAUDE_HOOKS_JSON: &str = include_str!("../../integrations/claude/hooks/hooks.json");
const HOOK_SESSION_START: &str = include_str!("../../integrations/claude/hooks/session-start.sh");
const HOOK_PRE_COMPACT: &str = include_str!("../../integrations/claude/hooks/pre-compact.sh");
const HOOK_SESSION_END: &str = include_str!("../../integrations/claude/hooks/session-end.sh");
const CLAUDE_CMD_SEARCH: &str = include_str!("../../integrations/claude/commands/openkb-search.md");
const CLAUDE_CMD_RECALL: &str = include_str!("../../integrations/claude/commands/openkb-recall.md");
const CLAUDE_CMD_SAVE: &str = include_str!("../../integrations/claude/commands/openkb-save.md");
const CODEX_AGENTS_MD: &str = include_str!("../../integrations/codex/AGENTS.md");
const GEMINI_MD: &str = include_str!("../../integrations/gemini/GEMINI.md");
const GEMINI_EXT_JSON: &str = include_str!("../../integrations/gemini/gemini-extension.json");
const GEMINI_CMD_SEARCH: &str = include_str!("../../integrations/gemini/commands/openkb-search.toml");
const GEMINI_CMD_RECALL: &str = include_str!("../../integrations/gemini/commands/openkb-recall.toml");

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
    /// Override home directory (testing).
    #[arg(long, hide = true)]
    pub home: Option<PathBuf>,
}

struct Installer {
    home: PathBuf,
    bin: String,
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

    fn append_block(&mut self, path: &Path, marker: &str, block: &str) -> anyhow::Result<()> {
        let existing = std::fs::read_to_string(path).unwrap_or_default();
        if existing.contains(marker) {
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
        content.push_str(block.trim_end());
        content.push('\n');
        self.write_file(path, &content, false)
    }

    fn merge_mcp_json(&mut self, path: &Path) -> anyhow::Result<()> {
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
        let entry = json!({"command": self.bin, "args": ["serve"]});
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

    fn merge_opencode_jsonc(&mut self, path: &Path) -> anyhow::Result<()> {
        let existing = std::fs::read_to_string(path).unwrap_or_default();
        let entry = format!(
            "\n    \"openkb\": {{\n      \"type\": \"local\",\n      \"command\": [\"{}\", \"serve\"],\n      \"enabled\": true,\n      \"timeout\": 15000\n    }},",
            self.bin.replace('\\', "\\\\").replace('"', "\\\"")
        );
        if existing.contains("\"openkb\"") {
            self.actions.push(format!("unchanged {}", path.display()));
            return Ok(());
        }
        let content = if existing.trim().is_empty() {
            format!(
                "{{\n  \"mcp\": {{{}\n  }}\n}}\n",
                entry
            )
        } else if let Some(idx) = existing.find("\"mcp\"") {
            let rest = &existing[idx..];
            let brace = rest.find('{').ok_or_else(|| {
                anyhow::anyhow!("opencode.json has malformed mcp section")
            })? + idx + 1;
            let mut content = String::with_capacity(existing.len() + entry.len());
            content.push_str(&existing[..brace]);
            content.push_str(&entry);
            content.push_str(&existing[brace..]);
            content
        } else {
            let trimmed = existing.trim_end();
            let without_brace = trimmed.strip_suffix('}').unwrap_or(trimmed);
            format!("{without_brace},\n  \"mcp\": {{{}\n  }}\n}}\n", entry)
        };
        self.write_file(path, &content, false)
    }

    fn install_claude(&mut self) -> anyhow::Result<()> {
        let base = self.home.join(".claude");
        self.merge_mcp_json(&base.join("settings.json"))?;
        self.append_marked(&base.join("CLAUDE.md"), CLAUDE_INSTRUCTIONS)?;
        self.write_file(&base.join("skills/openkb/SKILL.md"), SKILL_MD, false)?;
        self.write_file(
            &base.join("skills/openkb/references/mcp-setup.md"),
            MCP_SETUP_MD,
            false,
        )?;
        let plugin = base.join("plugins/openkb");
        self.write_file(&plugin.join(".claude-plugin/plugin.json"), CLAUDE_PLUGIN_JSON, false)?;
        let mcp_json = format!(
            "{{\n  \"mcpServers\": {{\n    \"openkb\": {{\n      \"command\": \"{}\",\n      \"args\": [\"serve\"]\n    }}\n  }}\n}}\n",
            self.bin.replace('\\', "\\\\").replace('"', "\\\"")
        );
        self.write_file(&plugin.join(".mcp.json"), &mcp_json, false)?;
        self.write_file(&plugin.join("skills/openkb/SKILL.md"), SKILL_MD, false)?;
        self.write_file(&plugin.join("commands/openkb-search.md"), CLAUDE_CMD_SEARCH, false)?;
        self.write_file(&plugin.join("commands/openkb-recall.md"), CLAUDE_CMD_RECALL, false)?;
        self.write_file(&plugin.join("commands/openkb-save.md"), CLAUDE_CMD_SAVE, false)?;
        self.write_file(&plugin.join("hooks/hooks.json"), CLAUDE_HOOKS_JSON, false)?;
        self.write_file(
            &plugin.join("hooks/session-start.sh"),
            HOOK_SESSION_START,
            true,
        )?;
        self.write_file(
            &plugin.join("hooks/pre-compact.sh"),
            HOOK_PRE_COMPACT,
            true,
        )?;
        self.write_file(&plugin.join("hooks/session-end.sh"), HOOK_SESSION_END, true)?;
        Ok(())
    }

    fn install_codex(&mut self) -> anyhow::Result<()> {
        let base = self.home.join(".codex");
        let block = format!(
            "[mcp_servers.openkb]\ncommand = \"{}\"\nargs = [\"serve\"]",
            self.bin.replace('\\', "\\\\").replace('"', "\\\"")
        );
        self.append_block(&base.join("config.toml"), "[mcp_servers.openkb]", &block)?;
        self.append_marked(&base.join("AGENTS.md"), CODEX_AGENTS_MD)?;
        self.write_file(&base.join("skills/openkb/SKILL.md"), SKILL_MD, false)?;
        Ok(())
    }

    fn install_gemini(&mut self) -> anyhow::Result<()> {
        let base = self.home.join(".gemini");
        self.merge_mcp_json(&base.join("settings.json"))?;
        self.merge_mcp_json(&base.join("config/mcp_config.json"))?;
        self.append_marked(&base.join("GEMINI.md"), GEMINI_MD)?;
        self.write_file(&base.join("skills/openkb/SKILL.md"), SKILL_MD, false)?;
        let ext = base.join("extensions/openkb");
        let ext_json = format!(
            "{{\n  \"name\": \"openkb\",\n  \"version\": \"0.1.0\",\n  \"description\": \"Local knowledge and memory engine MCP server + skill for Gemini CLI\",\n  \"contextFileName\": \"GEMINI.md\",\n  \"mcpServers\": {{\n    \"openkb\": {{\n      \"command\": \"{}\",\n      \"args\": [\"serve\"]\n    }}\n  }}\n}}\n",
            self.bin.replace('\\', "\\\\").replace('"', "\\\"")
        );
        let _ = GEMINI_EXT_JSON;
        self.write_file(&ext.join("gemini-extension.json"), &ext_json, false)?;
        self.write_file(&ext.join("GEMINI.md"), GEMINI_MD, false)?;
        self.write_file(&ext.join("commands/openkb-search.toml"), GEMINI_CMD_SEARCH, false)?;
        self.write_file(&ext.join("commands/openkb-recall.toml"), GEMINI_CMD_RECALL, false)?;
        self.write_file(&ext.join("skills/openkb/SKILL.md"), SKILL_MD, false)?;
        Ok(())
    }

    fn install_opencode(&mut self) -> anyhow::Result<()> {
        let base = self.home.join(".config/opencode");
        self.merge_opencode_jsonc(&base.join("opencode.json"))?;
        self.write_file(&base.join("skills/openkb/SKILL.md"), SKILL_MD, false)?;
        self.write_file(
            &base.join("skills/openkb/references/mcp-setup.md"),
            MCP_SETUP_MD,
            false,
        )?;
        Ok(())
    }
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

    let mut installer = Installer {
        home,
        bin,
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
    let prefix = if args.dry_run { "[dry-run] " } else { "" };
    for action in &installer.actions {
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
        assert_eq!(claude_settings["mcpServers"]["openkb"]["command"], "/opt/test/bin/openkb");
        assert!(std::fs::read_to_string(&claude_md).unwrap().contains("<!-- openkb:start -->"));
        assert!(home.path().join(".claude/skills/openkb/SKILL.md").exists());
        assert!(home.path().join(".claude/plugins/openkb/hooks/hooks.json").exists());
        let hook = home.path().join(".claude/plugins/openkb/hooks/session-start.sh");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert!(std::fs::metadata(&hook).unwrap().permissions().mode() & 0o111 != 0);
        }
        assert!(home.path().join(".claude/skills/openkb/SKILL.md").exists());
        assert!(std::fs::read_dir(home.path().join(".claude")).unwrap().any(|e| {
            e.unwrap().file_name().to_string_lossy().contains("CLAUDE.md.bak-openkb")
        }));

        let codex = std::fs::read_to_string(home.path().join(".codex/config.toml")).unwrap();
        assert!(codex.contains("[mcp_servers.openkb]"));
        assert!(codex.contains("/opt/test/bin/openkb"));
        assert!(home.path().join(".codex/AGENTS.md").exists());
        assert!(home.path().join(".codex/skills/openkb/SKILL.md").exists());

        let gemini: Value = serde_json::from_str(
            &std::fs::read_to_string(home.path().join(".gemini/settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(gemini["mcpServers"]["openkb"]["args"][0], "serve");
        assert!(home.path().join(".gemini/GEMINI.md").exists());
        assert!(home.path().join(".gemini/extensions/openkb/gemini-extension.json").exists());
        assert!(home.path().join(".gemini/skills/openkb/SKILL.md").exists());

        let oc = std::fs::read_to_string(&opencode).unwrap();
        assert!(oc.contains("\"openviking\""));
        assert!(oc.contains("\"openkb\""));
        assert!(oc.contains("// keep comment"));
        assert!(oc.contains("\"/opt/test/bin/openkb\", \"serve\""));
        assert!(home.path().join(".config/opencode/skills/openkb/SKILL.md").exists());

        let before = std::fs::read_to_string(&opencode).unwrap();
        let claude_before = std::fs::read_to_string(&claude_md).unwrap();
        execute(&args(home.path(), "all", false)).unwrap();
        assert_eq!(std::fs::read_to_string(&opencode).unwrap(), before);
        let claude_after = std::fs::read_to_string(&claude_md).unwrap();
        assert_eq!(claude_before, claude_after);
        assert_eq!(claude_after.matches("<!-- openkb:start -->").count(), 1);
    }

    #[test]
    fn dry_run_writes_nothing() {
        let home = tempfile::TempDir::new().unwrap();
        execute(&args(home.path(), "claude,codex,gemini,opencode", true)).unwrap();
        assert!(!home.path().join(".claude/settings.json").exists());
        assert!(!home.path().join(".codex/config.toml").exists());
        assert!(!home.path().join(".gemini/settings.json").exists());
        assert!(!home.path().join(".config/opencode/opencode.json").exists());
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
        let cli = Cli::try_parse_from(["openkb", "install", "--agent", "claude", "--dry-run"]).unwrap();
        match cli.command {
            crate::cli::Commands::Install(ref a) => {
                assert_eq!(a.agent, "claude");
                assert!(a.dry_run);
            }
            other => panic!("expected Install, got {other:?}"),
        }
    }
}
