//! Daemon subcommand — macOS LaunchAgent (launchd) management for the openkb HTTP MCP daemon.

use std::path::{Path, PathBuf};
use std::process::Command;

use clap::{Args, Subcommand};
use serde_json::json;

use crate::cli::formatter;
use crate::config::Config;
use crate::server::http::{daemon_status, pid_file_path, read_pid_file, stop_daemon};

pub const LAUNCHD_LABEL: &str = "com.openkb.serve";
pub const DEFAULT_MCP_PORT: u16 = 7777;

#[derive(Args, Debug)]
#[command(
    long_about = "Manage the macOS LaunchAgent (launchd) for the openkb HTTP MCP daemon at http://127.0.0.1:7777/mcp. KeepAlive + RunAtLoad keep the daemon running across crashes and logins.",
    after_help = "EXAMPLES:\n  openkb daemon install\n  openkb daemon status\n  openkb daemon restart\n  openkb daemon uninstall"
)]
pub struct DaemonArgs {
    #[command(subcommand)]
    pub action: DaemonAction,
}

#[derive(Subcommand, Debug)]
pub enum DaemonAction {
    /// Install and load ~/Library/LaunchAgents/com.openkb.serve.plist
    Install {
        /// HTTP port for the daemon.
        #[arg(long, default_value_t = 7777)]
        port: u16,
        /// Write the plist but do not load it into launchd.
        #[arg(long)]
        no_start: bool,
    },
    /// Unload and remove the LaunchAgent.
    Uninstall,
    /// Show launchd, pidfile, and port status.
    Status,
    /// Restart the daemon (launchctl kickstart if loaded).
    Restart,
}

pub fn plist_path(home: &Path) -> PathBuf {
    home.join("Library/LaunchAgents").join(format!("{LAUNCHD_LABEL}.plist"))
}

fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

pub fn render_plist(bin: &str, port: u16, cache_dir: &Path, home: &Path) -> String {
    let log = cache_dir.join("serve-http.log");
    let err = cache_dir.join("serve-http.err.log");
    let bin_dir = Path::new(bin)
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "/usr/local/bin".to_string());
    let path_env = format!(
        "{bin_dir}:/Users/jhwang/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
    );
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n  <key>Label</key>\n  <string>{label}</string>\n  <key>ProgramArguments</key>\n  <array>\n    <string>{bin}</string>\n    <string>serve</string>\n    <string>--http</string>\n    <string>--port</string>\n    <string>{port}</string>\n  </array>\n  <key>WorkingDirectory</key>\n  <string>{home}</string>\n  <key>EnvironmentVariables</key>\n  <dict>\n    <key>HOME</key>\n    <string>{home}</string>\n    <key>PATH</key>\n    <string>{path_env}</string>\n  </dict>\n  <key>RunAtLoad</key>\n  <true/>\n  <key>KeepAlive</key>\n  <true/>\n  <key>StandardOutPath</key>\n  <string>{log}</string>\n  <key>StandardErrorPath</key>\n  <string>{err}</string>\n</dict>\n</plist>\n",
        label = LAUNCHD_LABEL,
        bin = xml_escape(bin),
        port = port,
        home = xml_escape(&home.to_string_lossy()),
        path_env = xml_escape(&path_env),
        log = xml_escape(&log.to_string_lossy()),
        err = xml_escape(&err.to_string_lossy()),
    )
}

pub fn write_plist(
    home: &Path,
    bin: &str,
    port: u16,
    cache_dir: &Path,
    dry_run: bool,
) -> anyhow::Result<(PathBuf, Vec<String>)> {
    let path = plist_path(home);
    let content = render_plist(bin, port, cache_dir, home);
    let mut actions = Vec::new();
    if let Ok(existing) = std::fs::read_to_string(&path) {
        if existing == content {
            actions.push(format!("unchanged {}", path.display()));
            return Ok((path, actions));
        }
    }
    if dry_run {
        actions.push(format!("would write {}", path.display()));
        return Ok((path, actions));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if path.exists() {
        let backup = PathBuf::from(format!(
            "{}.bak-openkb-{}",
            path.display(),
            chrono::Utc::now().timestamp()
        ));
        std::fs::copy(&path, &backup)?;
        actions.push(format!("backup {}", backup.display()));
    }
    std::fs::write(&path, content)?;
    actions.push(format!("wrote {}", path.display()));
    Ok((path, actions))
}

fn uid() -> u32 {
    unsafe { libc::getuid() }
}

pub fn launchd_loaded() -> bool {
    Command::new("launchctl")
        .args(["print", &format!("gui/{}/{LAUNCHD_LABEL}", uid())])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn register_launchd(plist: &Path) -> anyhow::Result<()> {
    let domain = format!("gui/{}", uid());
    let _ = Command::new("launchctl")
        .args(["bootout", &format!("{domain}/{LAUNCHD_LABEL}")])
        .output();
    let out = Command::new("launchctl")
        .args(["bootstrap", &domain, &plist.to_string_lossy()])
        .output()?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let fallback = Command::new("launchctl")
        .args(["load", "-w", &plist.to_string_lossy()])
        .output()?;
    if fallback.status.success() {
        return Ok(());
    }
    anyhow::bail!(
        "launchctl bootstrap failed: {}; load fallback failed: {}",
        err.trim(),
        String::from_utf8_lossy(&fallback.stderr).trim()
    )
}

pub fn unregister_launchd() -> anyhow::Result<()> {
    let domain = format!("gui/{}", uid());
    let out = Command::new("launchctl")
        .args(["bootout", &format!("{domain}/{LAUNCHD_LABEL}")])
        .output()?;
    if out.status.success() || !launchd_loaded() {
        return Ok(());
    }
    anyhow::bail!(
        "launchctl bootout failed: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    )
}

pub fn kickstart_launchd() -> anyhow::Result<()> {
    let out = Command::new("launchctl")
        .args(["kickstart", "-k", &format!("gui/{}/{LAUNCHD_LABEL}", uid())])
        .output()?;
    if out.status.success() {
        Ok(())
    } else {
        anyhow::bail!(
            "launchctl kickstart failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )
    }
}

pub fn install_launchd_agent(
    home: &Path,
    bin: &str,
    port: u16,
    cache_dir: &Path,
    dry_run: bool,
    register: bool,
) -> anyhow::Result<Vec<String>> {
    let (path, mut actions) = write_plist(home, bin, port, cache_dir, dry_run)?;
    if register && !dry_run && cfg!(target_os = "macos") {
        register_launchd(&path)?;
        actions.push(format!("loaded launchd service {LAUNCHD_LABEL}"));
    }
    Ok(actions)
}

fn find_bin(home: &Path) -> String {
    let paths = std::env::var_os("PATH");
    if let Some(paths) = paths {
        for dir in std::env::split_paths(&paths) {
            let cand = dir.join("openkb");
            if cand.is_file() {
                return cand.to_string_lossy().into_owned();
            }
        }
    }
    let cargo = home.join(".cargo/bin/openkb");
    if cargo.is_file() {
        return cargo.to_string_lossy().into_owned();
    }
    "openkb".to_string()
}

fn port_listening(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        std::time::Duration::from_millis(300),
    )
    .is_ok()
}

pub fn execute(args: &DaemonArgs, json_output: bool) -> anyhow::Result<()> {
    let config = Config::from_env();
    let home = dirs::home_dir().ok_or_else(|| anyhow::anyhow!("cannot determine home dir"))?;
    let pid_path = pid_file_path(&config.cache_dir);
    match &args.action {
        DaemonAction::Install { port, no_start } => {
            let bin = find_bin(&home);
            let register = !*no_start && cfg!(target_os = "macos");
            let actions = install_launchd_agent(
                &home,
                &bin,
                *port,
                &config.cache_dir,
                false,
                register,
            )?;
            if json_output {
                formatter::print_json(&json!({
                    "status": "ok",
                    "result": {
                        "plist": plist_path(&home).to_string_lossy(),
                        "bin": bin,
                        "port": port,
                        "registered": register,
                        "actions": actions,
                    }
                }));
            } else {
                for a in &actions {
                    println!("{a}");
                }
            }
            Ok(())
        }
        DaemonAction::Uninstall => {
            if launchd_loaded() || cfg!(target_os = "macos") {
                let _ = unregister_launchd();
            }
            let path = plist_path(&home);
            let mut removed = false;
            if path.exists() {
                std::fs::remove_file(&path)?;
                removed = true;
            }
            let killed = stop_daemon(&pid_path).ok();
            let msg = format!(
                "openkb daemon uninstalled (plist_removed={removed}, {})",
                killed.unwrap_or_default()
            );
            if json_output {
                formatter::print_json(&json!({"status": "ok", "result": msg}));
            } else {
                println!("{msg}");
            }
            Ok(())
        }
        DaemonAction::Status => {
            let loaded = launchd_loaded();
            let pid = read_pid_file(&pid_path);
            let port = pid.as_ref().map(|(_, p)| *p).unwrap_or(DEFAULT_MCP_PORT);
            let listening = port_listening(port);
            let msg = format!(
                "launchd loaded={loaded}; port {} listening={listening}; {}",
                port,
                daemon_status(&pid_path)
            );
            if json_output {
                formatter::print_json(&json!({
                    "status": "ok",
                    "result": {
                        "launchd_loaded": loaded,
                        "port": port,
                        "listening": listening,
                        "pidfile": pid,
                        "status": daemon_status(&pid_path),
                    }
                }));
            } else {
                println!("{msg}");
            }
            Ok(())
        }
        DaemonAction::Restart => {
            if launchd_loaded() {
                kickstart_launchd()?;
                let msg = format!("restarted launchd service {LAUNCHD_LABEL}");
                if json_output {
                    formatter::print_json(&json!({"status": "ok", "result": msg}));
                } else {
                    println!("{msg}");
                }
                return Ok(());
            }
            let (_, port) = read_pid_file(&pid_path).unwrap_or((0, DEFAULT_MCP_PORT));
            let _ = stop_daemon(&pid_path);
            let bin = find_bin(&home);
            let out = Command::new(bin)
                .args(["serve", "--http", "--daemon", "--port", &port.to_string()])
                .output()?;
            let msg = format!(
                "daemon restarted on port {port}: {}",
                String::from_utf8_lossy(&out.stdout).trim()
            );
            if json_output {
                formatter::print_json(&json!({"status": "ok", "result": msg}));
            } else {
                println!("{msg}");
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_launchd_plist_with_keepalive_and_logs() {
        let home = Path::new("/Users/tester");
        let cache = Path::new("/Users/tester/.cache/openkb");
        let plist = render_plist("/Users/tester/.cargo/bin/openkb", 7777, cache, home);
        assert!(plist.contains("<string>com.openkb.serve</string>"));
        assert!(plist.contains("<key>KeepAlive</key>\n  <true/>"));
        assert!(plist.contains("<key>RunAtLoad</key>\n  <true/>"));
        assert!(plist.contains("<string>serve</string>"));
        assert!(plist.contains("<string>--http</string>"));
        assert!(plist.contains("serve-http.log"));
        assert!(plist.contains("/Users/tester/.cargo/bin/openkb"));
    }

    #[test]
    fn write_plist_is_idempotent_and_backs_up() {
        let home = tempfile::TempDir::new().unwrap();
        let cache = home.path().join(".cache/openkb");
        let (path, actions) =
            write_plist(home.path(), "/bin/openkb", 7777, &cache, false).unwrap();
        assert!(path.exists());
        assert!(actions.iter().any(|a| a.starts_with("wrote")));
        let (_, actions2) =
            write_plist(home.path(), "/bin/openkb", 7777, &cache, false).unwrap();
        assert!(actions2.iter().any(|a| a.starts_with("unchanged")));
        let (_, actions3) =
            write_plist(home.path(), "/opt/openkb", 7777, &cache, false).unwrap();
        assert!(actions3.iter().any(|a| a.starts_with("backup")));
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("/opt/openkb"));
    }

    #[test]
    fn dry_run_writes_nothing() {
        let home = tempfile::TempDir::new().unwrap();
        let cache = home.path().join(".cache/openkb");
        let (path, actions) =
            write_plist(home.path(), "/bin/openkb", 7777, &cache, true).unwrap();
        assert!(!path.exists());
        assert!(actions.iter().any(|a| a.starts_with("would write")));
    }

    #[test]
    fn parses_daemon_subcommands() {
        use crate::cli::Cli;
        use clap::Parser;
        let cli = Cli::try_parse_from(["openkb", "daemon", "install", "--port", "7788"]).unwrap();
        match cli.command {
            crate::cli::Commands::Daemon(ref a) => match &a.action {
                DaemonAction::Install { port, no_start } => {
                    assert_eq!(*port, 7788);
                    assert!(!no_start);
                }
                other => panic!("expected Install, got {other:?}"),
            },
            other => panic!("expected Daemon, got {other:?}"),
        }
        let cli = Cli::try_parse_from(["openkb", "daemon", "status"]).unwrap();
        assert!(matches!(
            cli.command,
            crate::cli::Commands::Daemon(DaemonArgs {
                action: DaemonAction::Status
            })
        ));
    }
}
