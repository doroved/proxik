use anyhow::{Context, Result};
use std::fs;
use std::path::Path;
use std::process::Command;

const SERVICE_NAME: &str = "proxik";
const SERVICE_PATH: &str = "/etc/systemd/system/proxik.service";

pub fn service_exists() -> bool {
    if Path::new(SERVICE_PATH).exists() {
        return true;
    }

    Command::new("systemctl")
        .args(["cat", SERVICE_NAME])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn install_service() -> Result<()> {
    crate::utils::require_root()?;

    let exe_path = std::env::current_exe()
        .ok()
        .and_then(|p| p.to_str().map(|s| s.to_string()))
        .unwrap_or_else(|| "/usr/local/bin/proxik".to_string());

    let unit_content = format!(
        "[Unit]\n\
         Description=Proxik Service\n\
         After=network-online.target\n\
         Wants=network-online.target\n\
         \n\
         [Service]\n\
         Type=simple\n\
         \n\
         User=root\n\
         \n\
         ExecStart={} serve\n\
         Restart=always\n\
         RestartSec=3\n\
         \n\
         [Install]\n\
         WantedBy=multi-user.target\n",
        exe_path
    );

    println!("Installing systemd service at {}...", SERVICE_PATH);
    fs::write(SERVICE_PATH, unit_content)
        .with_context(|| format!("Failed to write systemd service file at {}", SERVICE_PATH))?;

    run_systemctl(&["daemon-reload"])?;
    run_systemctl(&["enable", SERVICE_NAME])?;

    println!("Systemd service '{}' installed and enabled.", SERVICE_NAME);
    Ok(())
}

pub fn is_active() -> bool {
    Command::new("systemctl")
        .args(["is-active", "--quiet", SERVICE_NAME])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn start() -> Result<()> {
    crate::utils::require_root()?;

    if !service_exists() {
        install_service()?;
    }

    run_systemctl(&["start", SERVICE_NAME])?;
    println!("Proxik service started.");
    Ok(())
}

pub fn stop() -> Result<()> {
    crate::utils::require_root()?;

    run_systemctl(&["stop", SERVICE_NAME])?;
    println!("Proxik service stopped.");
    Ok(())
}

pub fn restart() -> Result<()> {
    crate::utils::require_root()?;

    if !service_exists() {
        install_service()?;
    }

    run_systemctl(&["restart", SERVICE_NAME])?;
    println!("Proxik service restarted.");
    Ok(())
}

pub fn show_logs() -> Result<()> {
    let mut child = Command::new("journalctl")
        .args(["-u", SERVICE_NAME, "-n", "100", "-f", "-o", "cat"])
        .spawn()
        .context("Failed to execute journalctl")?;

    let _ = child.wait()?;
    Ok(())
}

pub fn remove_service() -> Result<()> {
    crate::utils::require_root()?;

    if is_active() {
        run_systemctl(&["stop", SERVICE_NAME])?;
        println!("Proxik service stopped.");
    }

    let _ = Command::new("systemctl")
        .args(["disable", SERVICE_NAME])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();

    if Path::new(SERVICE_PATH).exists() {
        fs::remove_file(SERVICE_PATH)
            .with_context(|| format!("Failed to remove systemd service file at {}", SERVICE_PATH))?;
        println!("Removed systemd service file: {}", SERVICE_PATH);
    }

    let _ = run_systemctl(&["daemon-reload"]);
    let _ = Command::new("systemctl")
        .args(["reset-failed", SERVICE_NAME])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();

    Ok(())
}

fn run_systemctl(args: &[&str]) -> Result<()> {
    let output = Command::new("systemctl")
        .args(args)
        .output()
        .with_context(|| format!("Failed to execute systemctl {}", args.join(" ")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!(
            "systemctl {} failed: {}",
            args.join(" "),
            stderr.trim()
        );
    }

    Ok(())
}
