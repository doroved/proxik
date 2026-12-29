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
        Commands::Start { ports } => commands::start(&mut config, ports)?,
        Commands::Restart => {
            if config.proxies.is_empty() {
                println!("No proxies configured in ~/.proxik/config.toml");
                return Ok(());
            }
            if !config.has_enabled_proxies() {
                println!(
                    "All configured proxies are disabled. Use 'proxik start <PORT>' to enable one."
                );
                return Ok(());
            }
            systemd::restart()?;
        }
        Commands::Stop { ports } => commands::stop(&mut config, ports)?,
        Commands::Log => systemd::show_logs()?,
        Commands::Ls => commands::list(&config),
        Commands::Top => tokio::runtime::Runtime::new()?.block_on(tui::run())?,
        Commands::Update => updater::update()?,
        Commands::Uninstall { yes } => commands::uninstall(yes)?,
    }

    Ok(())
}
