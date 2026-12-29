# Proxik (Blood Edition)

> [!NOTE]
> **This `blood` branch contains an experimental rewrite of Proxik in the [Blood](https://github.com/anomalyco/blood) programming language (`blood 0.0.25`, zero external dependencies — pure `std`).**
> For the production Rust version, see the `main` branch. See [BENCHMARKS.md](BENCHMARKS.md) for Rust vs Blood build, binary size, and throughput comparisons.

Lightweight and minimalistic unified HTTP/HTTPS and SOCKS5 proxy server rewritten in Blood.

## Features

- **Unified Port (HTTP + SOCKS5)**: Every configured port automatically accepts both HTTP/HTTPS (`CONNECT`) and SOCKS5 (TCP + UDP association) connections.
- **Authentication**: Optional `user:pass` authentication for both HTTP and SOCKS5 on the same port.
- **Systemd Integration**: Managed cleanly via `systemd` (`proxik.service`), auto-installed on `proxik start`.
- **Realtime Logs**: Stream live logs from `journalctl -u proxik -n 100 -f -o cat`.
- **Interactive Connection Monitor**: Built-in terminal UI (`proxik top`) showing live active connections, traffic (Sent/Recv), transfer speed, uptime, sorting, and scrolling.
- **Auto-Config**: Save proxies to `~/.proxik/config.toml` and manage them via CLI commands.
- **Auto-Update**: Built-in self-update mechanism via GitHub Releases.

## Installation

The easiest way to install Proxik on Linux (x86_64 or aarch64) is:

```bash
curl -fsSL https://proxik.pages.dev | bash
```

<details>
<summary>Alternative installation method</summary>

```bash
curl -sSL https://raw.githubusercontent.com/doroved/proxik/main/cf/install.sh | bash
```

</details>

### Manual Build (Blood)

```bash
blood check
blood build -o proxik
```

The binary will be available at `./proxik`.

## Usage

### Configuration Management

Manage your `~/.proxik/config.toml` configuration easily:

```bash
# Add a new proxy port (accepts both HTTP and SOCKS5)
# Note: If the systemd service is running, it will automatically restart to apply changes!
proxik add --port 1080 --auth admin:hello

# Add a proxy without authentication
proxik add --port 8080

# Remove one or more proxies from config by port
proxik rm 1080
proxik rm 1080 8080 5555

# Remove all proxies from config
proxik rm --all
```

### Service Management (systemd)

Proxik runs as a `systemd` service (`proxik.service`).

```bash
# Start proxik service (automatically installs and enables proxik.service if missing)
proxik start

# Enable and start specific proxy port(s)
proxik start 1080 8080

# Restart proxik service
proxik restart

# Stop proxik service
proxik stop

# Disable and stop specific proxy port(s) without removing them from config
proxik stop 1080 8080

# Stream realtime logs (journalctl -u proxik -n 100 -f -o cat)
proxik log
```

### Live Connection Monitor

Monitor all active connections in real time with traffic counters and transfer speed:

```bash
proxik top
```

![Proxik Top Monitor](assets/top.png)

Controls:
- `↑` / `↓`, `j` / `k`, Mouse wheel: Scroll connections
- `PgUp` / `PgDn`, `Ctrl+u` / `Ctrl+d`: Page up/down
- `g` / `G`, `Home` / `End`: Jump to top/bottom
- `s`: Cycle sort column (Speed, Sent, Recv, Duration, Port)
- `r`: Reverse sort order
- `p` / `Space`: Pause / Resume updates
- `q` / `Esc` / `Ctrl+c`: Quit

### List and Status

To see all configured proxies and their current status:

```bash
proxik ls
```

Example output:
```text
BIND           STATUS    USER    PASS         URLS (HTTP / SOCKS5)
-------------- --------- ------- ------------ --------------------------------------------------
0.0.0.0:1080   RUNNING   admin   hello        http://admin:hello@92.123.135.139:1080 | socks5h://admin:hello@92.123.135.139:1080
0.0.0.0:8080   STOPPED   -       -            http://92.123.135.139:8080 | socks5h://92.123.135.139:8080
```

### Self-Update

To update the application to the latest version from GitHub:

```bash
proxik update
```

### Uninstall

To completely remove Proxik (stops and removes the systemd service, deletes `~/.proxik` config directory, and removes the binary):

```bash
proxik uninstall
# or skip confirmation prompt:
proxik uninstall --yes
```

### Command Overview

- `add`: Add a unified HTTP + SOCKS5 proxy to configuration.
  - `-p, --port <PORT>`: Listen port (default: `1080`).
  - `-a, --auth <user:pass>`: Optional credentials for authentication.
- `rm <PORT>...`: Remove one or more proxies from configuration.
  - `-a, --all`: Remove all proxies from configuration.
- `start [PORT...]`: Start `proxik` systemd service (installs unit file if missing), or enable and start specific port(s).
- `stop [PORT...]`: Stop `proxik` systemd service, or disable and stop specific port(s).
- `restart`: Restart `proxik` systemd service.
- `log`: Stream realtime logs via `journalctl`.
- `ls`: Show all configured proxies and their status.
- `top`: Interactive monitor of active connections and traffic.
- `update`: Update the application from GitHub.
- `uninstall`: Completely remove proxik (service, config, and binary).
  - `-y, --yes`: Skip confirmation prompt.

## Configuration

Proxies are stored in `~/.proxik/config.toml`.

```toml
[[proxies]]
port = 1080
username = "admin"
password = "password123"

[[proxies]]
port = 8080
```

## License

MIT
