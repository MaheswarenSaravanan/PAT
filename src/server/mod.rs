// spec §2: `pat server start [--port]` detaches a background dashboard process;
// `pat server stop` ends it. D9: PID file in the data dir tracks the child.
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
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

/// spec §2: start detached; print URL; optionally open browser.
pub fn start(port: u16, open_browser: bool) -> Result<()> {
    let url = format!("http://127.0.0.1:{port}");
    if port_alive(port) {
        println!("Dashboard already running at {url}");
        return Ok(());
    }
    // clean stale pidfile from a crashed server
    if let Ok(paths) = Paths::new() {
        let pidfile = paths.data_dir.join("server.pid");
        if pidfile.exists() {
            let _ = std::fs::remove_file(pidfile);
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
    cmd.spawn().context("failed to spawn dashboard process")?;
    for _ in 0..100 {
        if port_alive(port) {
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
