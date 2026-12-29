use crate::config::{Config, ProxyConfig};
use crate::stats::{self, ConnectionTracker};
use crate::{inbound, systemd, utils};
use anyhow::Result;
use crossterm::style::Stylize;
use std::sync::Arc;

pub fn add(config: &mut Config, port: u16, auth: Option<String>) -> Result<()> {
    let Some((username, password)) = parse_auth(auth) else {
        println!("Invalid auth format. Use user:pass");
        return Ok(());
    };

    let proxy = ProxyConfig {
        port,
        username,
        password,
        enabled: true,
    };

    match config.add_proxy(proxy.clone()) {
        Some(old) => {
            println!(
                "Proxy on port {} overwritten: (User: {}, Pass: {}) → (User: {}, Pass: {})",
                proxy.port,
                old.username.as_deref().unwrap_or("-"),
                old.password.as_deref().unwrap_or("-"),
                proxy.username.as_deref().unwrap_or("-"),
                proxy.password.as_deref().unwrap_or("-")
            );
        }
        None => {
            println!(
                "Proxy on port {} added to config (HTTP + SOCKS5).",
                proxy.port
            );
        }
    }
    config.save()?;

    if systemd::is_active() {
        println!("Proxik service is running. Restarting to apply changes...");
        systemd::restart()?;
    }

    Ok(())
}

pub fn remove(config: &mut Config, ports: Vec<u16>, all: bool) -> Result<()> {
    if all {
        if config.proxies.is_empty() {
            println!("No proxies found in config.");
            return Ok(());
        }
        config.proxies.clear();
        config.save()?;
        println!("All proxies removed from config.");
        if systemd::is_active() {
            println!("Proxik service is running. Stopping service...");
            systemd::stop()?;
        }
        return Ok(());
    }

    let mut removed_any = false;
    for p in ports {
        if config.remove_proxy(p).is_some() {
            println!("Proxy on port {} removed from config.", p);
            removed_any = true;
        } else {
            println!("No proxy found on port {} in config.", p);
        }
    }

    if removed_any {
        config.save()?;
        if systemd::is_active() {
            if !config.has_enabled_proxies() {
                println!("No enabled proxies left. Stopping service...");
                systemd::stop()?;
            } else {
                println!("Proxik service is running. Restarting to apply changes...");
                systemd::restart()?;
            }
        }
    }

    Ok(())
}

pub fn start(config: &mut Config, ports: Vec<u16>) -> Result<()> {
    if ports.is_empty() {
        if config.proxies.is_empty() {
            println!("No proxies configured. Use 'proxik add' to add one.");
            return Ok(());
        }
        if !config.has_enabled_proxies() {
            println!(
                "All configured proxies are disabled. Use 'proxik start <PORT>' to enable one."
            );
            return Ok(());
        }
        return systemd::start();
    }

    let mut found_any = false;
    let mut changed_any = false;

    for p in ports {
        match config.set_enabled(p, true) {
            Some(true) => {
                println!("Proxy on port {p} enabled.");
                found_any = true;
                changed_any = true;
            }
            Some(false) => {
                println!("Proxy on port {p} is already enabled.");
                found_any = true;
            }
            None => {
                println!("No proxy found on port {p} in config.");
            }
        }
    }

    if changed_any {
        config.save()?;
    }

    if found_any {
        if systemd::is_active() {
            if changed_any {
                println!("Proxik service is running. Restarting to apply changes...");
                systemd::restart()?;
            }
        } else {
            systemd::start()?;
        }
    }

    Ok(())
}

pub fn stop(config: &mut Config, ports: Vec<u16>) -> Result<()> {
    if ports.is_empty() {
        return systemd::stop();
    }

    let mut changed_any = false;

    for p in ports {
        match config.set_enabled(p, false) {
            Some(true) => {
                println!("Proxy on port {p} disabled.");
                changed_any = true;
            }
            Some(false) => {
                println!("Proxy on port {p} is already disabled.");
            }
            None => {
                println!("No proxy found on port {p} in config.");
            }
        }
    }

    if changed_any {
        config.save()?;
        if systemd::is_active() {
            if !config.has_enabled_proxies() {
                println!("No enabled proxies left. Stopping service...");
                systemd::stop()?;
            } else {
                println!("Proxik service is running. Restarting to apply changes...");
                systemd::restart()?;
            }
        }
    }

    Ok(())
}

pub fn list(config: &Config) {
    if config.proxies.is_empty() {
        println!("No proxies configured in ~/.proxik/config.toml");
        return;
    }

    let public_ip = utils::detect_public_ip();

    struct Row {
        bind: String,
        enabled: bool,
        is_running: bool,
        user: String,
        pass: String,
        http_url: String,
        socks_url: String,
    }

    let rows: Vec<Row> = config
        .proxies
        .iter()
        .map(|proxy| {
            let bind = format!("0.0.0.0:{}", proxy.port);
            let is_running =
                proxy.enabled && utils::check_process_name_on_port(proxy.port, "proxik");

            let (http_url, socks_url) = match (&proxy.username, &proxy.password) {
                (Some(u), Some(p)) => (
                    format!("http://{}:{}@{}:{}", u, p, public_ip, proxy.port),
                    format!("socks5h://{}:{}@{}:{}", u, p, public_ip, proxy.port),
                ),
                _ => (
                    format!("http://{}:{}", public_ip, proxy.port),
                    format!("socks5h://{}:{}", public_ip, proxy.port),
                ),
            };

            Row {
                bind,
                enabled: proxy.enabled,
                is_running,
                user: proxy.username.clone().unwrap_or_else(|| "-".to_string()),
                pass: proxy.password.clone().unwrap_or_else(|| "-".to_string()),
                http_url,
                socks_url,
            }
        })
        .collect();

    let w_bind = rows
        .iter()
        .map(|r| r.bind.len())
        .max()
        .unwrap_or(0)
        .max("BIND".len())
        + 2;
    let w_status = "DISABLED".len() + 2;
    let w_user = rows
        .iter()
        .map(|r| r.user.len())
        .max()
        .unwrap_or(0)
        .max("USER".len())
        + 2;
    let w_pass = rows
        .iter()
        .map(|r| r.pass.len())
        .max()
        .unwrap_or(0)
        .max("PASS".len())
        + 2;

    println!(
        "{:<w_bind$} {:<w_status$} {:<w_user$} {:<w_pass$} URLS (HTTP / SOCKS5)",
        "BIND", "STATUS", "USER", "PASS"
    );
    println!(
        "{:-<w_bind$} {:-<w_status$} {:-<w_user$} {:-<w_pass$} {:-<50}",
        "", "", "", "", ""
    );

    for r in &rows {
        let status_label = if !r.enabled {
            "DISABLED"
        } else if r.is_running {
            "RUNNING"
        } else {
            "STOPPED"
        };
        let status_padded = format!("{status_label:<w_status$}");
        let status = if !r.enabled {
            status_padded.yellow()
        } else if r.is_running {
            status_padded.green()
        } else {
            status_padded.red()
        };

        println!(
            "{:<w_bind$} {} {:<w_user$} {:<w_pass$} {} | {}",
            r.bind,
            status,
            r.user,
            r.pass,
            r.http_url.as_str().blue(),
            r.socks_url.as_str().cyan()
        );
    }
}

pub fn serve(config: &Config) -> Result<()> {
    let active_proxies: Vec<ProxyConfig> = config
        .proxies
        .iter()
        .filter(|p| p.enabled)
        .cloned()
        .collect();

    if active_proxies.is_empty() {
        tracing::warn!("No enabled proxies configured in ~/.proxik/config.toml");
        return Ok(());
    }

    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(run_proxies(active_proxies))
}

async fn run_proxies(proxies: Vec<ProxyConfig>) -> Result<()> {
    let tracker = ConnectionTracker::new();

    let ipc_tracker = Arc::clone(&tracker);
    tokio::spawn(async move {
        if let Err(e) = stats::run_ipc_server(ipc_tracker).await {
            tracing::error!("IPC stats server error: {}", e);
        }
    });

    let mut handles = Vec::with_capacity(proxies.len());
    for proxy_cfg in proxies {
        let bind = format!("0.0.0.0:{}", proxy_cfg.port);
        let port = proxy_cfg.port;
        let tracker = Arc::clone(&tracker);
        handles.push(tokio::spawn(async move {
            if let Err(e) =
                inbound::run(&bind, port, proxy_cfg.username, proxy_cfg.password, tracker).await
            {
                tracing::error!("Inbound server error on {}: {}", bind, e);
            }
        }));
    }

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sigterm) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sigterm.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            tracing::info!("Shutting down (SIGINT)...");
        }
        _ = terminate => {
            tracing::info!("Shutting down (SIGTERM)...");
        }
        _ = async {
            for h in handles {
                let _ = h.await;
            }
        } => {}
    }

    if let Ok(sock_path) = stats::get_socket_path() {
        let _ = std::fs::remove_file(sock_path);
    }

    Ok(())
}

fn parse_auth(auth: Option<String>) -> Option<(Option<String>, Option<String>)> {
    match auth {
        None => Some((None, None)),
        Some(a) => {
            let (user, pass) = a.split_once(':')?;
            Some((Some(user.to_string()), Some(pass.to_string())))
        }
    }
}

pub fn uninstall(yes: bool) -> Result<()> {
    utils::require_root()?;

    if !yes {
        use std::io::{self, Write};
        print!(
            "This will stop proxik, remove the systemd service, config (~/.proxik), and binary. Continue? [y/N]: "
        );
        io::stdout().flush()?;

        let mut input = String::new();
        io::stdin().read_line(&mut input)?;
        let answer = input.trim().to_ascii_lowercase();
        if answer != "y" && answer != "yes" {
            println!("Uninstall cancelled.");
            return Ok(());
        }
    }

    systemd::remove_service()?;

    let base_dir = Config::get_base_dir()?;
    if base_dir.exists() {
        std::fs::remove_dir_all(&base_dir)?;
        println!("Removed config directory: {:?}", base_dir);
    }

    let default_bin =
        std::path::PathBuf::from(format!("/usr/local/bin/{}", env!("CARGO_PKG_NAME")));
    let current_exe = std::env::current_exe().ok();

    if let Some(ref exe) = current_exe
        && exe.exists()
    {
        std::fs::remove_file(exe)?;
        println!("Removed binary: {:?}", exe);
    }

    if default_bin.exists() && current_exe.as_ref() != Some(&default_bin) {
        std::fs::remove_file(&default_bin)?;
        println!("Removed binary: {:?}", default_bin);
    }

    println!("Proxik has been completely uninstalled.");
    Ok(())
}
