# Agent Guidelines for `proxik`

## Code Quality & Verification
- Always run `cargo fmt` and `cargo clippy --all-targets -- -D warnings` after making Rust code changes.
- Fix all compiler and clippy warnings before finishing.
- Keep `src/main.rs` thin (initialization + CLI dispatch only); put command handlers in `src/commands.rs` and domain logic in dedicated modules.

## Dependencies
- Always specify exact `major.minor.patch` versions in `Cargo.toml` (e.g. `ratatui = "0.30.2"`, not `"0.30"`).
- Avoid heavy dependencies when lightweight system tools (`curl`, `tar`, `systemctl`, `journalctl`) or existing crates (`crossterm`, `tokio`) already cover the need.
- Keep `Cargo.toml` features minimal (e.g. `hyper-util` with `["tokio"]`, not `["full"]`).

## Architecture
- `src/inbound/` holds unified HTTP + SOCKS5 listeners and protocol implementations (`http.rs`, `socks/`).
- `src/stats.rs` handles live connection tracking and Unix-socket IPC (`~/.proxik/proxik.sock`).
- `src/tui.rs` implements the `proxik top` interactive monitor.
- `src/systemd.rs` manages `proxik.service` via `systemctl` and `journalctl`.
