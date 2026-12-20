// spec §2: `pat server start [--port]` detaches a background dashboard process;
// `pat server stop` ends it. D9: PID file in the data dir tracks the child.
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::sync::Mutex;

use crate::config::{Config, Paths};

pub mod api;

pub struct AppState {
    pub db_path: PathBuf,
    /// Serialized DB access; single-user local tool, one mutex is plenty.
    pub db: Mutex<rusqlite::Connection>,
    pub categories: Arc<Vec<String>>,
}

fn port_alive(port: u16) -> bool {
    TcpStream::connect_timeout(
        &SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_millis(300),
    )
    .is_ok()
}

/// Best-effort identification of the process LISTENING on `port`
/// (name, pid). Used to make "port in use" errors actionable — and to tell
/// our own server apart from a foreign process squatting on the port.
#[cfg(unix)]
fn port_owner(port: u16) -> Option<(String, u32)> {
    // -Fpc = machine-readable field output: "p<pid>" / "c<command>" lines
    let out = std::process::Command::new("lsof")
        .args(["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN", "-Fpc"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut pid = None;
    let mut name = None;
    for line in text.lines() {
        if let Some(v) = line.strip_prefix('p') {
            pid = v.parse().ok();
        } else if let Some(v) = line.strip_prefix('c') {
            name = Some(v.to_string());
        }
    }
    match (pid, name) {
        (Some(p), Some(n)) => Some((n, p)),
        _ => None,
    }
}

#[cfg(windows)]
fn port_owner(port: u16) -> Option<(String, u32)> {
    let out = std::process::Command::new("netstat").args(["-ano"]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let pid = text
        .lines()
        .filter(|l| l.contains("LISTENING") && l.contains(&format!(":{port} ")))
        .next()
        .and_then(|l| l.split_whitespace().next_back()?.parse::<u32>().ok())?;
    let name = std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .output()
        .ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .next()
                .map(|l| l.split(',').next().unwrap_or("\"unknown\"").trim_matches('"').to_string())
        })
        .unwrap_or_else(|| "unknown".to_string());
    Some((name, pid))
}

/// True if a process with this pid currently exists.
#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    // `kill -0` performs error checking without sending a signal
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(windows)]
fn process_alive(pid: u32) -> bool {
    std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}")])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains(&pid.to_string()))
        .unwrap_or(false)
}

fn read_pidfile_at(path: &Path) -> Option<u32> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// spec §2: start detached; print URL; optionally open browser.
///
/// "Already running" is reported only when the pid file and the port's actual
/// listener agree — a foreign process squatting on the port is a hard error
/// naming that process, never a fake success (the old check only probed the
/// port, so it reported "already running" while e.g. an editor held the port
/// and no PAT server existed).
pub fn start(port: u16, open_browser: bool) -> Result<()> {
    let url = format!("http://127.0.0.1:{port}");
    let pidfile = {
        let paths = Paths::new()?;
        paths.data_dir.join("server.pid")
    };

    if port_alive(port) {
        let own = read_pidfile_at(&pidfile);
        let alive = own.filter(|&p| process_alive(p));
        let owner = port_owner(port);
        match (alive, owner) {
            // our server: the pid file's process IS the port's listener
            (Some(pid), Some((_, owner_pid))) if owner_pid == pid => {
                println!("Dashboard already running at {url}");
                return Ok(());
            }
            // owner lookup failed but our pid file says we're alive — trust it
            (Some(_), None) => {
                println!("Dashboard already running at {url}");
                return Ok(());
            }
            // a foreign process holds the port: name it and stop
            (_, Some((name, owner_pid))) => {
                anyhow::bail!(
                    "port {port} is already in use by '{name}' (PID {owner_pid}) — \
                     PAT's dashboard is not running there. Stop that process, or \
                     start with --port <OTHER>."
                );
            }
            // the port answers but we have no live pid file for it
            (None, None) => {
                anyhow::bail!(
                    "port {port} is already in use by another process — \
                     PAT's dashboard is not running there. Stop that process, or \
                     start with --port <OTHER>."
                );
            }
        }
    } else if let Some(p) = read_pidfile_at(&pidfile) {
        // port free: clean a pid file left by a crashed server (keep it if the
        // process is alive — it may be serving another port)
        if !process_alive(p) {
            let _ = std::fs::remove_file(&pidfile);
        }
    }

    let exe = std::env::current_exe().context("cannot locate executable")?;
    let mut cmd = Command::new(exe);
    cmd.args(["server", "run", "--port", &port.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0); // detach from our process group
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS (0x8) | CREATE_NEW_PROCESS_GROUP (0x200)
        cmd.creation_flags(0x0000_0208);
    }
    let mut child = cmd.spawn().context("failed to spawn dashboard process")?;

    // Success = the child wrote its pid file (it does so only after a
    // successful bind). Catch an early exit so bind failures surface now
    // instead of hanging for the full 10s.
    for _ in 0..100 {
        if let Some(status) = child.try_wait().context("failed to check the dashboard process")? {
            anyhow::bail!("dashboard process exited during startup ({status}) — port {port} may be in use");
        }
        if read_pidfile_at(&pidfile) == Some(child.id()) {
            println!("Dashboard: {url}");
            if open_browser {
                let _ = open::that(&url);
            }
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    anyhow::bail!("server did not come up within 10s (check port {port} is free)")
}

/// spec §2: gracefully stop the background process without touching the DB.
pub fn stop() -> Result<()> {
    let paths = Paths::new()?;
    let pidfile = paths.data_dir.join("server.pid");
    let pid = std::fs::read_to_string(&pidfile)
        .with_context(|| "dashboard is not running (no pid file)")?;
    let pid = pid.trim().to_string();
    let status = if cfg!(unix) {
        Command::new("kill").args(["-TERM", &pid]).status()
    } else {
        Command::new("taskkill").args(["/PID", &pid]).status()
    }
    .context("failed to signal server process")?;
    let _ = std::fs::remove_file(&pidfile);
    if status.success() {
        println!("Dashboard stopped.");
    } else {
        println!("Process {pid} was already gone; cleaned up pid file.");
    }
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c().await.ok();
    };
    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

/// Internal: run the dashboard in the foreground (spawned by `server start`).
pub fn run(port: u16) -> Result<()> {
    let paths = Paths::new()?;
    let cfg = Config::load(&paths)?;
    std::fs::create_dir_all(&paths.data_dir)?;
    let db_path = cfg.db_path(&paths);
    let conn = crate::db::open(&db_path)?;
    let state = Arc::new(AppState {
        db_path,
        db: Mutex::new(conn),
        categories: Arc::new(cfg.categories.clone()),
    });

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    rt.block_on(async move {
        // spec §5.C: background worker embeds pending descriptions every 30s.
        let worker_state = state.clone();
        tokio::spawn(async move {
            loop {
                let s = worker_state.clone();
                let _ = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
                    let mut conn = s.db.blocking_lock();
                    crate::embedding::process_pending(&mut conn)?;
                    Ok(())
                })
                .await;
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
        });

        let app = api::router(state);
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .with_context(|| format!("cannot bind 127.0.0.1:{port} (already running?)"))?;
        // D9: PID file only after a successful bind
        let pidfile = paths.data_dir.join("server.pid");
        std::fs::write(&pidfile, std::process::id().to_string())?;
        axum::serve(listener, app)
            .with_graceful_shutdown(shutdown_signal())
            .await
            .context("server error")?;
        let _ = std::fs::remove_file(&pidfile);
        Ok::<(), anyhow::Error>(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_alive_sees_self_and_rejects_missing() {
        assert!(process_alive(std::process::id()));
        assert!(!process_alive(u32::MAX - 1)); // effectively never a live pid
    }

    #[test]
    fn read_pidfile_at_parses_trimmed_pid() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.pid");
        std::fs::write(&path, " 4242\n").unwrap();
        assert_eq!(read_pidfile_at(&path), Some(4242));
        std::fs::write(&path, "not-a-pid").unwrap();
        assert_eq!(read_pidfile_at(&path), None);
        assert_eq!(read_pidfile_at(&dir.path().join("absent.pid")), None);
    }

    #[test]
    fn port_owner_of_free_port_is_none() {
        // port 1: nothing listens there
        assert!(port_owner(1).is_none());
    }
}
