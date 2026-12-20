use clap::{Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(name = "pat", version, about = "Personal Activity Tracker — log activities from your terminal")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Interactive TUI to manage categories and the database folder
    Setup,
    /// Web dashboard commands
    Server {
        #[command(subcommand)]
        action: ServerAction,
    },
}

#[derive(Subcommand, Debug)]
pub enum ServerAction {
    /// Start the dashboard as a detached background process
    Start {
        /// Port to serve on (default: `port` from config.toml, else 3000)
        #[arg(long)]
        port: Option<u16>,
        /// Print the URL but do not open the default browser
        #[arg(long)]
        no_browser: bool,
    },
    /// Gracefully stop the background dashboard process
    Stop,
    /// Internal: run the dashboard in the foreground (spawned by `server start`)
    #[command(hide = true)]
    Run {
        #[arg(long, default_value_t = 3000)]
        port: u16,
    },
}
