# Proxik (Blood Edition)

> [!NOTE]
> **This `blood` branch is an experimental zero-dependency rewrite of Proxik in the [Blood](https://github.com/anomalyco/blood) programming language (`blood 0.0.25`, pure `std`, worker-pool model).**
> - Looking for the unified single-thread `epoll`/`kqueue` event-loop version (6 threads instead of 75, lower RSS)? See the [`blood-epoll`](https://github.com/doroved/proxik/tree/blood-epoll) branch.
> - For the production Rust version and prebuilt Linux releases, see the [`main`](https://github.com/doroved/proxik/tree/main) branch.
> - See [BENCHMARKS.md](BENCHMARKS.md) for Rust vs Blood comparisons (build time, binary size, startup latency, and throughput).

Lightweight, zero-dependency unified HTTP/HTTPS and SOCKS5 proxy server written in Blood.

## Features

- **Zero External Dependencies**: Built entirely on Blood's `std` (`std.sys.Net`, `std.sys.Poll`, `std.sys.Unix`, `std.sys.Dns`, `std.tasks`, `std.json`, `std.enc`).
- **Tiny Native Binary**: ~766 KB (`--opt 3 --lto full`) or **~478 KB** (`--opt z --lto full`), automatically stripped by Blood in release mode.
- **Unified Port (HTTP + SOCKS5)**: Every configured port automatically accepts both HTTP/HTTPS (`CONNECT`) and SOCKS5 (TCP + UDP association) connections.
- **Authentication**: Optional `user:pass` authentication for both HTTP and SOCKS5 on the same port.
- **Systemd Integration**: Managed via `systemd` (`proxik.service`), auto-installed on `proxik start`.
- **Realtime Logs**: Stream live logs from `journalctl -u proxik -n 100 -f -o cat`.
- **Interactive Connection Monitor**: Built-in ANSI terminal UI (`proxik top`) showing live active connections, traffic (Sent/Recv), transfer speed, uptime, pause, sorting, and scrolling.
- **Per-Port Control**: Enable/disable individual ports (`proxik start <port>` / `proxik stop <port>`) without removing them from `~/.proxik/config.toml`.

## Prerequisites

Install the Blood compiler (`0.0.25+`):

```bash
curl -fsSL https://blood-lang.org/install.sh | sh
export PATH="$HOME/.blood/bin:$PATH"
```

## Building

### Using `make` (Recommended)

```bash
# Release build optimized for speed (--opt 3 --lto full) -> ./proxik (~766 KB)
make build

# Release build optimized for size (--opt z --lto full) -> ./proxik (~478 KB)
make build-small

# Cross-compile static Linux x86_64 musl binary from macOS -> ./proxik-linux (~887 KB)
# Requires: brew install FiloSottile/musl-cross/musl-cross
make build-linux
make build-linux-small

# Typecheck / lint / clean
make check
make lint
make clean
```

### Direct `blood` Commands

```bash
# Typecheck
blood check

# Release build (max speed)
blood build --release --opt 3 --lto full -o ./proxik

# Release build (smallest binary)
blood build --release --opt z --lto full -o ./proxik

# Cross-compile for Linux (requires a Linux musl/glibc sysroot; on macOS use `make build-linux`)
BLOOD_MUSL_SYSROOT=<sysroot> BLOOD_CC=<x86_64-unknown-linux-musl-clang> \
  blood build --release --opt 3 --lto full --target x86_64-unknown-linux-musl -o ./proxik-linux
```

> Release builds are stripped automatically by Blood (pass `--symbols` only if you want to keep debug symbols).

## Project Structure

```text
package.blood         # Blood package manifest (zero external deps)
Makefile              # Build shortcuts
BENCHMARKS.md         # Rust vs Blood benchmark comparison
src/
├── main.blood        # CLI entry point & argument parsing
├── commands.blood    # Command handlers (add, rm, start, stop, ls, serve, uninstall)
├── config.blood      # ~/.proxik/config.toml parser & serializer
├── inbound.blood     # Unified HTTP/HTTPS + RFC 1928/1929 SOCKS5 (TCP + UDP) & Poll copy loop
├── stats.blood       # Live connection tracker & Unix-socket IPC (~/.proxik/proxik.sock)
├── tui.blood         # Interactive `proxik top` monitor
├── systemd.blood     # systemd service management & journalctl logs
├── updater.blood     # Self-updater via curl + tar
└── utils.blood       # IPv4 resolution, public IP detection, formatting, process helpers
```

## Usage

### Configuration Management

Manage your `~/.proxik/config.toml` configuration:

```bash
# Add a new proxy port (accepts both HTTP and SOCKS5)
proxik add -p 1080 -a admin:hello

# Add a proxy without authentication
proxik add -p 8080

# Remove one or more proxies from config by port
proxik rm 1080
proxik rm 1080 8080 5555

# Remove all proxies from config
proxik rm --all
```

### Service Management (systemd)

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

### Testing Without Systemd (Isolated Mode)

You can test `proxik-blood` in the foreground without installing a systemd service and without conflicting with an already running Rust `proxik` instance by passing a separate `HOME` directory and free port:

```bash
HOME=/tmp/blood-test proxik-blood add -p 10888 -a test:test
HOME=/tmp/blood-test proxik-blood serve
```

In a second terminal / SSH session:

```bash
HOME=/tmp/blood-test proxik-blood ls
HOME=/tmp/blood-test proxik-blood top
```

### Live Connection Monitor

```bash
proxik top
```

![Proxik Top Monitor](assets/top.png)

Controls:
- `↑` / `↓`, `j` / `k`: Scroll connections
- `g` / `G`: Jump to top/bottom
- `s`: Cycle sort column (Speed, Sent, Recv, Duration, Port)
- `r`: Reverse sort order
- `p` / `Space`: Pause / Resume updates
- `q` / `Esc` / `Ctrl+c`: Quit

### List and Status

```bash
proxik ls
```

Example output:
```text
BIND            STATUS     USER       PASS           URLS (HTTP / SOCKS5)
--------------- ---------- ---------- -------------- --------------------------------------------------
0.0.0.0:1080    RUNNING    admin      hello          http://admin:hello@92.123.135.139:1080 | socks5h://admin:hello@92.123.135.139:1080
0.0.0.0:8080    DISABLED   -          -              http://92.123.135.139:8080 | socks5h://92.123.135.139:8080
0.0.0.0:9090    STOPPED    -          -              http://92.123.135.139:9090 | socks5h://92.123.135.139:9090
```

### Self-Update

```bash
proxik update
```

### Uninstall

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

Proxies are stored in `~/.proxik/config.toml` (100% compatible with the Rust version):

```toml
[[proxies]]
port = 1080
username = "admin"
password = "password123"
enabled = true

[[proxies]]
port = 8080
enabled = false
```

## License

MIT
