# Universal SOCKS5 Module Architecture

This document outlines how to decouple `src/inbound/socks/` from `proxik`-specific logic so it can be reused as a standalone library/crate or paired with pluggable outbound transports (direct TCP, proxy chaining, VPN tunnels, rule-based routers, etc.).

## Current Coupling Analysis

- **`src/inbound/socks/proto.rs`** is already completely standalone — it only depends on `tokio`, `bytes`, and `std` and implements the RFC 1928 / RFC 1929 wire protocol.
- **`src/inbound/socks/mod.rs` and `src/inbound/socks/udp.rs`** are currently coupled to `proxik` in three places:
  1. `crate::stats::{ConnectionTracker, ConnectionGuard}` for live connection tracking and byte counters.
  2. `crate::utils::{resolve_ipv4, format_bytes}` for IPv4-only resolution and log formatting.
  3. Hardcoded outbound dialing (`TcpStream::connect` directly) instead of an abstract outbound dialer.

## Proposed Trait-Based Design

Invert dependencies using three small traits so the `socks` module handles **only** RFC 1928 / RFC 1929 protocol mechanics, while authentication, outbound dialing, and observability are injected by the caller.

```rust
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;

use crate::proto::{Address, Command, Reply, write_reply};

/// Verifies RFC 1929 username/password credentials.
/// Can be backed by static config, a multi-user map, database, etc.
pub trait Authenticator: Send + Sync {
    fn verify(&self, user: &str, pass: &str) -> impl Future<Output = bool> + Send;
}

/// Establishes outbound connections for SOCKS5 CONNECT requests
/// (e.g. direct TCP, IPv4-only, upstream proxy chain, tunnel, or rule router).
pub trait Outbound: Send + Sync {
    type Stream: AsyncRead + AsyncWrite + Unpin + Send;

    fn connect(
        &self,
        target: &Address,
        peer: SocketAddr,
    ) -> impl Future<Output = io::Result<Self::Stream>> + Send;
}

/// Optional lifecycle hooks for logging, metrics, or connection tracking (no-op by default).
pub trait Observer: Send + Sync {
    fn on_connect(&self, _peer: SocketAddr, _target: &Address) {}
    fn on_close(&self, _peer: SocketAddr, _target: &Address, _tx: u64, _rx: u64) {}
}

pub struct SocksConfig<A, O, M> {
    pub auth: Option<A>,
    pub outbound: O,
    pub observer: M,
    pub handshake_timeout: Duration,
    pub udp_idle_timeout: Duration,
}

pub async fn handle<A, O, M>(
    mut stream: TcpStream,
    peer_addr: SocketAddr,
    local_addr: SocketAddr,
    cfg: &SocksConfig<A, O, M>,
) -> io::Result<()>
where
    A: Authenticator,
    O: Outbound,
    M: Observer,
{
    // 1. RFC 1928 / RFC 1929 handshake & authentication
    let req = handshake(&mut stream, cfg.auth.as_ref(), cfg.handshake_timeout).await?;

    // 2. Command dispatch
    match req.command {
        Command::Connect => {
            let mut target = match cfg.outbound.connect(&req.address, peer_addr).await {
                Ok(s) => s,
                Err(e) => {
                    let _ = write_reply(
                        &mut stream,
                        Reply::from_io_error(&e),
                        &Address::unspecified(),
                    )
                    .await;
                    return Err(e);
                }
            };

            write_reply(&mut stream, Reply::Succeeded, &Address::unspecified()).await?;

            cfg.observer.on_connect(peer_addr, &req.address);
            let (tx, rx) = copy_graceful(&mut stream, &mut target).await?;
            cfg.observer.on_close(peer_addr, &req.address, tx, rx);
        }
        Command::UdpAssociate => {
            handle_udp(&mut stream, peer_addr, local_addr, cfg).await?;
        }
        _ => {
            write_reply(
                &mut stream,
                Reply::CommandNotSupported,
                &Address::unspecified(),
            )
            .await?;
        }
    }

    Ok(())
}
```

## Example Integration in `proxik`

`proxik` only needs a thin adapter implementing `Outbound` (returning `CountingStream<TcpStream>` with its `ConnectionGuard` attached) and `Authenticator`:

```rust
struct ProxikOutbound {
    port: u16,
    tracker: Arc<ConnectionTracker>,
}

impl Outbound for ProxikOutbound {
    type Stream = CountingStream<TcpStream>;

    async fn connect(&self, target: &Address, peer: SocketAddr) -> io::Result<Self::Stream> {
        let addr = resolve_ipv4(target).await?;
        let tcp = TcpStream::connect(addr).await?;
        let guard = self.tracker.register(
            self.port,
            "SOCKS5",
            peer.to_string(),
            target.to_string(),
        );
        Ok(guard.wrap_stream(tcp))
    }
}
```

## Benefits

- **Standalone reusability**: `socks/` can be extracted into an independent crate with zero application-specific dependencies.
- **Shared outbound layer**: The same `Outbound` implementations (`DirectOutbound`, `ChainOutbound`, `RuleRouterOutbound`, etc.) can be shared across both HTTP and SOCKS5 inbounds.
- **Testability**: Protocol handshake, auth, and error-reply logic can be unit-tested with mock `Outbound` and `Authenticator` implementations without opening real network sockets.
