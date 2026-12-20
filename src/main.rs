use anyhow::Result;
use clap::Parser;
use pat::{cli, config, db};

fn main() -> Result<()> {
    // Register sqlite-vec before any SQLite connection is opened anywhere.
    db::init_vec();
    let cli = cli::Cli::parse();
    let paths = config::Paths::new()?;
    let cfg = config::Config::load(&paths)?;
    match cli.command {
        None => pat::tui::run_main(&cfg, &paths),
        Some(cli::Command::Setup) => pat::tui::run_setup(&cfg, &paths),
        Some(cli::Command::Server { action }) => match action {
            cli::ServerAction::Start { port, no_browser } => {
                // no --port flag → config.toml `port` (Config default: 3000)
                pat::server::start(port.unwrap_or(cfg.port), !no_browser)
            }
            cli::ServerAction::Stop => pat::server::stop(),
            cli::ServerAction::Run { port } => pat::server::run(port),
        },
    }
}
