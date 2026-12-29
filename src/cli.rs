use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "proxik", version)]
#[command(
    about = "Lightweight unified HTTP/HTTPS/SOCKS5 proxy server",
    long_about = None,
    after_help = "Examples:\n  \
                  proxik add -p 1080 -a user:pass  Add proxy with auth (HTTP + SOCKS5)\n  \
                  proxik add -p 8080               Add proxy without auth\n  \
                  proxik rm 1080                   Remove proxy by port"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Add a proxy to configuration (accepts both HTTP and SOCKS5 on the same port)
    Add {
        /// Listen port
        #[arg(short, long, default_value = "1080")]
        port: u16,
        /// Credentials for authentication (format: user:pass)
        #[arg(short, long)]
        auth: Option<String>,
    },
    /// Remove one or more proxies from configuration
    Rm {
        /// Listen port(s) to remove
        #[arg(required_unless_present = "all", num_args = 1..)]
        ports: Vec<u16>,
        /// Remove all proxies from configuration
        #[arg(short, long)]
        all: bool,
    },
    /// Internal command executed by systemd to run proxies in foreground
    #[command(hide = true)]
    Serve,
    /// Start proxik systemd service, or enable and start specific port(s)
    Start {
        /// Specific port(s) to enable and start (omit to start the whole service)
        ports: Vec<u16>,
    },
    /// Restart proxik systemd service
    Restart,
    /// Stop proxik systemd service, or disable and stop specific port(s)
    Stop {
        /// Specific port(s) to disable and stop (omit to stop the whole service)
        ports: Vec<u16>,
    },
    /// Show realtime service logs (journalctl)
    Log,
    /// List configured proxies
    Ls,
    /// Interactive monitor of active connections and traffic
    Top,
    /// Update the application
    Update,
    /// Uninstall proxik (stop service, remove systemd unit, config, and binary)
    Uninstall {
        /// Skip confirmation prompt
        #[arg(short, long)]
        yes: bool,
    },
}
