//! Process-level sandbox for [`ctx_execute`](super::handler::ctx_execute).
//!
//! Phase 5b: spawn `/bin/sh -c …` / `/usr/bin/env python3 -c …`, enforce
//! wall-clock timeout, cap address space at 256 MiB on Linux via
//! `setrlimit(RLIMIT_AS, …)`, and capture stdout/stderr separately with a
//! 1 MiB per-stream cap.
//!
//! **Interpreter resolution (R1)**: shells and interpreters are launched via
//! common fixed paths on Darwin/Linux runners (`/bin/sh`, `/usr/bin/env`)
//! so a poisoned `$PATH` cannot hijack the interpreter itself before
//! `env_clear()` sanitizes the child env.
//!
//! **Env isolation (R2)**: `Command::env_clear()` strips every inherited
//! variable; only `PATH` (allowlisted via [`SANDBOX_PATH`]), `LANG=C.UTF-8`,
//! `TERM=dumb`, and `HOME` (if set on the parent) are re-exported.
//!
//! **Memory cap platform note**: the 256 MiB cap is applied on Linux only.
//! macOS `RLIMIT_AS` is the alias `RLIMIT_RSS` and the Darwin kernel refuses
//! `setrlimit` calls that would reduce the cap below current VM usage
//! (EINVAL at fork time); there is no portable equivalent. On macOS / BSD
//! the sandbox still receives `setsid` (F3) but no memory cap.
//!
//! Non-goals (MVP): cgroup limits beyond `RLIMIT_AS`, filesystem jail,
//! network isolation, uid downgrade. Authorization lives in the MCP tool
//! surface, not here.

use std::io::Read;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use super::types::{ExecuteError, ScriptLang};

/// Poll cadence for `try_wait`.
const POLL_INTERVAL: Duration = Duration::from_millis(25);
/// Per-stream capture cap; prevents a runaway child from OOM-ing the parent.
const MAX_CAPTURE_BYTES: usize = 1 << 20; // 1 MiB
/// Address-space cap applied via `setrlimit(RLIMIT_AS, …)` on Linux only
/// (see module docs for macOS rationale).
#[cfg(target_os = "linux")]
const MEMORY_CAP_BYTES: u64 = 256 * 1024 * 1024; // 256 MiB
/// Minimal `PATH` exposed to the sandboxed child.
///
/// This is process/env isolation, not a strict binary allowlist —
/// any binary in these system directories remains reachable. Includes
/// `/opt/homebrew/bin` for Apple Silicon Homebrew compatibility (Q2.A).
const SANDBOX_PATH: &str = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin";

/// Captured outcome of a *completed* sandbox run. Timeout surfaces as
/// [`ExecuteError::Timeout`], not a zero-code outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxOutcome {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
}

/// Execute `script` under `lang` with a strict wall-clock timeout. On
/// timeout the child (and its entire process group, on Unix) is killed and
/// [`ExecuteError::Timeout`] is returned.
pub fn run_sandboxed(
    lang: ScriptLang,
    script: &str,
    timeout_ms: u64,
) -> Result<SandboxOutcome, ExecuteError> {
    let started = Instant::now();
    let mut cmd = build_command(lang, script);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(unix)]
    apply_unix_child_setup(&mut cmd);

    let child = cmd
        .spawn()
        .map_err(|e| ExecuteError::Sandbox(format!("spawn failed: {e}")))?;
    wait_with_timeout(child, timeout_ms, started)
}

fn build_command(lang: ScriptLang, script: &str) -> Command {
    let mut c = match lang {
        // R1: common fixed path on Darwin/Linux runners.
        ScriptLang::Bash => {
            let mut cmd = Command::new("/bin/sh");
            cmd.arg("-c").arg(script);
            cmd
        }
        // R1: common fixed path on Darwin/Linux runners.
        ScriptLang::Python => {
            let mut cmd = Command::new("/usr/bin/env");
            cmd.arg("python3").arg("-c").arg(script);
            cmd
        }
    };

    // R2: sanitize child environment — clear inherited env, then re-add
    // only the minimal allowlist needed for correct operation.
    c.env_clear();
    c.env("PATH", SANDBOX_PATH);
    c.env("LANG", "C.UTF-8");
    c.env("TERM", "dumb");
    if let Ok(home) = std::env::var("HOME") {
        c.env("HOME", home);
    }

    c
}

/// Pre-`execve` child hardening on Unix:
/// * `setsid()` → fresh session + process group so `kill(-pid, SIGKILL)`
///   reaps the entire subtree (F3, all Unix).
/// * `setrlimit(RLIMIT_AS, 256 MiB)` caps virtual memory (F1, Linux only;
///   Darwin rejects `setrlimit(RLIMIT_AS)` with EINVAL at fork time).
///
/// Both syscalls are async-signal-safe (the only thing permitted inside
/// `pre_exec`, which runs between fork and exec). No allocation / locking
/// / logging.
#[cfg(unix)]
fn apply_unix_child_setup(cmd: &mut Command) {
    // SAFETY: only async-signal-safe syscalls invoked; `rlimit` lives on
    // the child's stack; no heap / locks / non-AS-safe calls.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            #[cfg(target_os = "linux")]
            {
                let lim = libc::rlimit {
                    rlim_cur: MEMORY_CAP_BYTES as libc::rlim_t,
                    rlim_max: MEMORY_CAP_BYTES as libc::rlim_t,
                };
                if libc::setrlimit(libc::RLIMIT_AS, &lim) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
}

/// Wait for `child` to exit, killing it if `timeout_ms` elapses first.
/// Pipes are drained in background threads to avoid pipe-full deadlock.
fn wait_with_timeout(
    mut child: Child,
    timeout_ms: u64,
    started: Instant,
) -> Result<SandboxOutcome, ExecuteError> {
    let stdout_thread = child.stdout.take().map(spawn_drain);
    let stderr_thread = child.stderr.take().map(spawn_drain);

    // Defensive: handler clamps `timeout_ms` into `1..=MAX_TIMEOUT_MS` so
    // `checked_add` should never fail. Surfacing `InvalidRequest` (not
    // panic) preserves the invariant that the sandbox never aborts.
    let deadline = Instant::now()
        .checked_add(Duration::from_millis(timeout_ms))
        .ok_or_else(|| {
            ExecuteError::InvalidRequest("timeout_ms overflow computing deadline".to_string())
        })?;

    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let duration_ms = elapsed_ms(started);
                let exit_code = status.code().unwrap_or(-1);
                let stdout = join_drain(stdout_thread);
                let stderr = join_drain(stderr_thread);
                return Ok(SandboxOutcome {
                    exit_code,
                    stdout,
                    stderr,
                    duration_ms,
                });
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    kill_child(&mut child);
                    let _ = join_drain(stdout_thread);
                    let _ = join_drain(stderr_thread);
                    return Err(ExecuteError::Timeout {
                        duration_ms: timeout_ms,
                    });
                }
                thread::sleep(POLL_INTERVAL);
            }
            Err(e) => {
                kill_child(&mut child);
                return Err(ExecuteError::Sandbox(format!("wait failed: {e}")));
            }
        }
    }
}

/// Best-effort termination: on Unix target the whole process group via
/// `kill(-pid, SIGKILL)` (F3); otherwise fall back to `Child::kill()`.
fn kill_child(child: &mut Child) {
    #[cfg(unix)]
    {
        let pid = child.id() as libc::pid_t;
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
        let _ = child.wait();
    }
    #[cfg(not(unix))]
    {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Drain a child stream, capped at [`MAX_CAPTURE_BYTES`]. Keeps consuming
/// (and discarding) past the cap to avoid pipe-full deadlock. On cap
/// appends `"... [truncated at <N> bytes]"` in-band so callers surface the
/// truncation without a new error variant.
fn spawn_drain<R>(mut reader: R) -> thread::JoinHandle<String>
where
    R: Read + Send + 'static,
{
    thread::spawn(move || {
        let mut buf = [0u8; 8192];
        let mut out = Vec::<u8>::with_capacity(MAX_CAPTURE_BYTES.min(64 * 1024));
        let mut truncated = false;
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) => break,
            };
            let remaining = MAX_CAPTURE_BYTES.saturating_sub(out.len());
            if remaining == 0 {
                truncated = true;
                continue;
            }
            let take = n.min(remaining);
            out.extend_from_slice(&buf[..take]);
            if take < n {
                truncated = true;
            }
        }
        let mut s = String::from_utf8_lossy(&out).into_owned();
        if truncated {
            s.push_str(&format!("... [truncated at {MAX_CAPTURE_BYTES} bytes]"));
        }
        s
    })
}

fn join_drain(handle: Option<thread::JoinHandle<String>>) -> String {
    handle
        .map(|h| h.join().unwrap_or_default())
        .unwrap_or_default()
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}
