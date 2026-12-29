use anyhow::{Context, Result};
use serde::Deserialize;
use std::fs;
use std::process::Command;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    url: String,
}

pub fn update() -> Result<()> {
    crate::utils::require_root()?;

    let version = env!("CARGO_PKG_VERSION");
    let name = env!("CARGO_PKG_NAME");
    let user_agent = format!("User-Agent: {name}-updater");

    println!("Checking for updates (current version: v{version})...");

    let url = "https://api.github.com/repos/doroved/proxik/releases/latest";
    let release_out = Command::new("curl")
        .args(["-fsSL", "-H", &user_agent, url])
        .output()
        .context("Failed to execute curl")?;

    if !release_out.status.success() {
        let stderr = String::from_utf8_lossy(&release_out.stderr);
        anyhow::bail!(
            "Failed to get latest release from GitHub API: {}",
            stderr.trim()
        );
    }

    let release: Release = serde_json::from_slice(&release_out.stdout)
        .context("Failed to parse GitHub release JSON")?;

    let latest_tag = release.tag_name.trim_start_matches('v');
    if !is_newer(latest_tag, version) {
        println!("You are already using the latest version (v{version}).");
        return Ok(());
    }

    println!("New version found: v{latest_tag}. Downloading...");

    let target = match std::env::consts::ARCH {
        "x86_64" => "x86_64-unknown-linux-musl",
        "aarch64" => "aarch64-unknown-linux-musl",
        arch => anyhow::bail!("Unsupported architecture: {arch}"),
    };

    let expected_asset_name = format!("{name}-{latest_tag}-{target}.tar.gz");
    let asset = release
        .assets
        .iter()
        .find(|a| a.name == expected_asset_name)
        .with_context(|| format!("Could not find {expected_asset_name} in the latest release"))?;

    let temp_dir = std::env::temp_dir().join(format!("{name}_update_dir"));
    let archive_path = std::env::temp_dir().join(format!("{name}_update.tar.gz"));

    let _ = fs::remove_dir_all(&temp_dir);
    let _ = fs::remove_file(&archive_path);
    fs::create_dir_all(&temp_dir)?;

    let dl_out = Command::new("curl")
        .args([
            "-fsSL",
            "-H",
            &user_agent,
            "-H",
            "Accept: application/octet-stream",
            "-o",
            &archive_path.to_string_lossy(),
            &asset.url,
        ])
        .output()
        .context("Failed to execute curl to download release asset")?;

    if !dl_out.status.success() {
        let stderr = String::from_utf8_lossy(&dl_out.stderr);
        anyhow::bail!("Failed to download release asset: {}", stderr.trim());
    }

    println!("Unpacking...");
    let tar_output = Command::new("tar")
        .args([
            "-xzf",
            &archive_path.to_string_lossy(),
            "--no-same-owner",
            "-C",
            &temp_dir.to_string_lossy(),
        ])
        .output()
        .context("Failed to execute tar")?;

    if !tar_output.status.success() {
        let err = String::from_utf8_lossy(&tar_output.stderr);
        anyhow::bail!("Tar extraction failed: {}", err.trim());
    }

    let new_binary = temp_dir.join(name);
    if !new_binary.exists() {
        anyhow::bail!("Binary '{name}' not found in the downloaded archive");
    }

    let target_path = format!("/usr/local/bin/{name}");
    let was_active = crate::systemd::is_active();
    if was_active {
        let _ = crate::systemd::stop();
    }

    println!("Installing new binary to {target_path}...");
    // Rename bypasses "Text file busy" (ETXTBSY) if binary is running.
    if fs::rename(&new_binary, &target_path).is_err() {
        let _ = fs::remove_file(&target_path);
        fs::copy(&new_binary, &target_path)
            .context("Failed to overwrite the binary. Try running with sudo.")?;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&target_path)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&target_path, perms)?;
    }

    if was_active {
        let _ = crate::systemd::start();
    }

    let _ = fs::remove_dir_all(&temp_dir);
    let _ = fs::remove_file(&archive_path);

    println!("Successfully updated to v{latest_tag}!");
    Ok(())
}

fn parse_semver(v: &str) -> (u32, u32, u32) {
    let mut parts = v.split('.').filter_map(|s| s.parse::<u32>().ok());
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

fn is_newer(latest: &str, current: &str) -> bool {
    parse_semver(latest) > parse_semver(current)
}
