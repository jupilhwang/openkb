//! Serve subcommand — stdio MCP (default), HTTP MCP server, and daemon lifecycle.

use std::process::Stdio;

use clap::Args;

use crate::config::Config;
use crate::server::http::{
    daemon_status, pid_file_path, process_alive, read_pid_file, run_http_server, stop_daemon,
};
use crate::server::{boot_index, index_embeddings, init_app_state, McpServer};

const DEFAULT_HTTP_PORT: u16 = 7777;

/// Arguments for the `serve` subcommand.
#[derive(Args, Debug)]
pub struct ServeArgs {
    /// Serve MCP over HTTP instead of stdio.
    #[arg(long)]
    pub http: bool,
    /// Run the HTTP server in the background.
    #[arg(long)]
    pub daemon: bool,
    /// HTTP port (default 7777 or OPENKB_HTTP_PORT).
    #[arg(long)]
    pub port: Option<u16>,
    /// Show HTTP daemon status.
    #[arg(long)]
    pub status: bool,
    /// Stop the HTTP daemon.
    #[arg(long)]
    pub stop: bool,
}

fn resolve_port(args: &ServeArgs) -> u16 {
    args.port
        .or_else(|| {
            std::env::var("OPENKB_HTTP_PORT")
                .ok()
                .and_then(|v| v.parse().ok())
        })
        .unwrap_or(DEFAULT_HTTP_PORT)
}

pub async fn execute(args: &ServeArgs) -> anyhow::Result<()> {
    let config = Config::from_env();
    let pid_path = pid_file_path(&config.cache_dir);

    if args.status {
        println!("{}", daemon_status(&pid_path));
        return Ok(());
    }
    if args.stop {
        println!("{}", stop_daemon(&pid_path)?);
        return Ok(());
    }
    if args.daemon && !args.http {
        anyhow::bail!("--daemon requires --http");
    }

    let port = resolve_port(args);
    if args.daemon {
        if let Some((pid, _)) = read_pid_file(&pid_path) {
            if process_alive(pid) {
                anyhow::bail!("openkb http server already running (pid {pid})");
            }
        }
        return spawn_daemon(&config, port);
    }

    let state = init_app_state(config)?;
    let index_state = state.clone();
    tokio::spawn(async move {
        boot_index(index_state.clone()).await;
        index_embeddings(index_state).await;
    });

    if args.http {
        let pid = pid_file_path(&state.config.cache_dir);
        run_http_server(state, port, Some(pid)).await?;
    } else {
        McpServer::new(state).run_stdio().await?;
    }
    Ok(())
}

fn spawn_daemon(config: &Config, port: u16) -> anyhow::Result<()> {
    std::fs::create_dir_all(&config.cache_dir)?;
    let log_path = config.cache_dir.join("serve-http.log");
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)?;
    let exe = std::env::current_exe()?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["serve", "--http", "--port", &port.to_string()])
        .env("OPENKB_DAEMON_CHILD", "1")
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    let child = cmd.spawn()?;
    println!(
        "started openkb http server (pid {}, port {port}, log {})",
        child.id(),
        log_path.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(port: Option<u16>) -> ServeArgs {
        ServeArgs {
            http: false,
            daemon: false,
            port,
            status: false,
            stop: false,
        }
    }

    #[test]
    fn parse_serve_http_daemon_port() {
        use crate::cli::Cli;
        use clap::Parser;
        let cli = Cli::try_parse_from([
            "openkb",
            "serve",
            "--http",
            "--daemon",
            "--port",
            "8123",
        ])
        .unwrap();
        match cli.command {
            crate::cli::Commands::Serve(ref a) => {
                assert!(a.http);
                assert!(a.daemon);
                assert_eq!(a.port, Some(8123));
            }
            other => panic!("expected Serve, got {other:?}"),
        }
    }

    #[test]
    fn parse_serve_default_is_stdio() {
        use crate::cli::Cli;
        use clap::Parser;
        let cli = Cli::try_parse_from(["openkb", "serve"]).unwrap();
        match cli.command {
            crate::cli::Commands::Serve(ref a) => {
                assert!(!a.http);
                assert!(!a.daemon);
                assert_eq!(a.port, None);
            }
            other => panic!("expected Serve, got {other:?}"),
        }
    }

    #[test]
    fn default_port_is_7777() {
        assert_eq!(resolve_port(&args(None)), 7777);
        assert_eq!(resolve_port(&args(Some(9000))), 9000);
    }
}
