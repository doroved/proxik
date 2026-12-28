use anyhow::Result;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::time::Duration;

pub async fn resolve_ipv4(target: &str) -> std::io::Result<SocketAddr> {
    tokio::net::lookup_host(target)
        .await?
        .find(|a| a.is_ipv4())
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "No IPv4 address found for domain",
            )
        })
}

/// Detects the server's public IPv4 address.
/// Tries local routing table first via UdpSocket (instant, zero network traffic);
/// falls back to external IPv4 services only if the server is behind NAT.
pub fn detect_public_ip() -> String {
    let local_ip = detect_local_ipv4();
    if let Some(ip) = local_ip
        && is_public_ipv4(ip)
    {
        return ip.to_string();
    }

    tokio::runtime::Runtime::new()
        .ok()
        .and_then(|rt| rt.block_on(fetch_public_ip_http()).ok())
        .or_else(|| local_ip.map(|ip| ip.to_string()))
        .unwrap_or_else(|| "0.0.0.0".to_string())
}

fn detect_local_ipv4() -> Option<Ipv4Addr> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("1.1.1.1:80").ok()?;
    match sock.local_addr().ok()?.ip() {
        IpAddr::V4(ip) => Some(ip),
        _ => None,
    }
}

fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    !ip.is_private()
        && !ip.is_loopback()
        && !ip.is_link_local()
        && !ip.is_unspecified()
        && !ip.is_broadcast()
        && !ip.is_documentation()
}

async fn fetch_public_ip_http() -> Result<String> {
    let services = [
        "https://api4.ipify.org",
        "https://ipv4.icanhazip.com",
        "https://4.ident.me",
        "https://ifconfig.me/ip",
    ];

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
        .build()?;

    for service in services {
        let Ok(resp) = client.get(service).send().await else {
            continue;
        };
        let Ok(body) = resp.text().await else {
            continue;
        };

        if let Ok(ip) = body.trim().parse::<Ipv4Addr>() {
            return Ok(ip.to_string());
        }
    }

    anyhow::bail!("Failed to fetch public IPv4 from all services")
}

pub fn format_bytes(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = KIB * 1024;
    const GIB: u64 = MIB * 1024;

    if bytes >= GIB {
        format!("{:.2} GiB", bytes as f64 / GIB as f64)
    } else if bytes >= MIB {
        format!("{:.2} MiB", bytes as f64 / MIB as f64)
    } else if bytes >= KIB {
        format!("{:.2} KiB", bytes as f64 / KIB as f64)
    } else {
        format!("{} B", bytes)
    }
}

pub fn check_process_name_on_port(port: u16, process_name: &str) -> bool {
    if let Ok(output) = std::process::Command::new("lsof")
        .arg("-nP")
        .arg(format!("-iTCP:{}", port))
        .arg("-sTCP:LISTEN")
        .output()
    {
        let stdout = String::from_utf8_lossy(&output.stdout);
        if stdout
            .lines()
            .skip(1)
            .any(|line| line.starts_with(process_name))
        {
            return true;
        }
    }

    if let Ok(output) = std::process::Command::new("ss")
        .arg("-lptn")
        .arg(format!("sport = :{}", port))
        .output()
    {
        let stdout = String::from_utf8_lossy(&output.stdout);
        if stdout.contains(process_name) {
            return true;
        }
    }

    false
}

pub fn require_root() -> Result<()> {
    #[cfg(unix)]
    if std::process::Command::new("id")
        .arg("-u")
        .output()
        .is_ok_and(|output| String::from_utf8_lossy(&output.stdout).trim() != "0")
    {
        return Err(anyhow::anyhow!(
            "This command must be run as root. Please run with sudo."
        ));
    }
    Ok(())
}
