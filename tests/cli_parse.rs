// spec §2: CLI & subcommand architecture — `pat`, `pat setup`,
// `pat server start [--port <PORT>]` (default: config.toml `port`),
// `pat server stop`.
use clap::Parser;
use pat::cli::{Cli, Command, ServerAction};

#[test]
fn bare_pat_has_no_subcommand() {
    let c = Cli::try_parse_from(["pat"]).unwrap();
    assert!(c.command.is_none());
}

#[test]
fn setup_subcommand() {
    let c = Cli::try_parse_from(["pat", "setup"]).unwrap();
    assert!(matches!(c.command, Some(Command::Setup)));
}

#[test]
fn server_start_defaults_and_port() {
    let c = Cli::try_parse_from(["pat", "server", "start"]).unwrap();
    match c.command {
        Some(Command::Server { action: ServerAction::Start { port, no_browser } }) => {
            // no flag → None; main.rs resolves it via config.toml `port`
            assert_eq!(port, None);
            assert!(!no_browser);
        }
        _ => panic!("wrong parse"),
    }
    let c = Cli::try_parse_from(["pat", "server", "start", "--port", "8080", "--no-browser"]).unwrap();
    match c.command {
        Some(Command::Server { action: ServerAction::Start { port, no_browser } }) => {
            assert_eq!(port, Some(8080));
            assert!(no_browser);
        }
        _ => panic!("wrong parse"),
    }
}

#[test]
fn server_stop_and_hidden_run() {
    let c = Cli::try_parse_from(["pat", "server", "stop"]).unwrap();
    assert!(matches!(c.command, Some(Command::Server { action: ServerAction::Stop })));
    let c = Cli::try_parse_from(["pat", "server", "run", "--port", "4000"]).unwrap();
    match c.command {
        Some(Command::Server { action: ServerAction::Run { port } }) => assert_eq!(port, 4000),
        _ => panic!("wrong parse"),
    }
}
