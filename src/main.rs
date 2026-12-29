mod cli;
mod commands;
mod config;
mod inbound;
mod stats;
mod systemd;
mod tui;
mod updater;
pub mod utils;

use anyhow::Result;
use clap::Parser;
use cli::{Cli, Commands};
use config::Config;

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_ansi(true)
        .with_ansi_sanitization(false)
        .init();

    let cli = Cli::parse();
    let mut config = Config::load()?;

    match cli.command {
        Commands::Add { port, auth } => commands::add(&mut config, port, auth)?,
        Commands::Rm { ports, all } => commands::remove(&mut config, ports, all)?,
        Commands::Serve => commands::serve(&config)?,
        Commands::Start => {
            if config.proxies.is_empty() {
                println!("No proxies configured. Use 'proxik add' to add one.");
                return Ok(());
            }
            systemd::start()?;
        }
        Commands::Restart => {
            if config.proxies.is_empty() {
                println!("No proxies configured in ~/.proxik/config.toml");
                return Ok(());
            }
            systemd::restart()?;
        }
        Commands::Stop => systemd::stop()?,
        Commands::Log => systemd::show_logs()?,
        Commands::Ls => commands::list(&config),
        Commands::Top => tokio::runtime::Runtime::new()?.block_on(tui::run())?,
        Commands::Update => tokio::runtime::Runtime::new()?.block_on(updater::update())?,
        Commands::Uninstall { yes } => commands::uninstall(yes)?,
    }

    Ok(())
}
