pub mod http;
pub mod socks;

use crate::inbound::socks::proto::SOCKS_VERSION;
use crate::stats::ConnectionTracker;
use anyhow::Result;
use std::io;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;

/// Copies data bidirectionally between two streams, treating abrupt client disconnects
/// (`BrokenPipe`, `ConnectionReset`, `ConnectionAborted`, `NotConnected`) as normal tunnel close.
pub async fn copy_graceful<A, B>(a: &mut A, b: &mut B) -> io::Result<()>
where
    A: AsyncRead + AsyncWrite + Unpin,
    B: AsyncRead + AsyncWrite + Unpin,
{
    match tokio::io::copy_bidirectional(a, b).await {
        Ok(_) => Ok(()),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::BrokenPipe
                    | io::ErrorKind::ConnectionReset
                    | io::ErrorKind::ConnectionAborted
                    | io::ErrorKind::NotConnected
            ) =>
        {
            Ok(())
        }
        Err(e) => Err(e),
    }
}

/// Runs a unified inbound TCP listener accepting both HTTP/HTTPS and SOCKS5 on the same port.
pub async fn run(
    bind_addr: &str,
    port: u16,
    username: Option<String>,
    password: Option<String>,
    tracker: Arc<ConnectionTracker>,
) -> Result<()> {
    let listener = TcpListener::bind(bind_addr).await?;
    tracing::info!(
        "[INBOUND:{}] listening on {} (HTTP + SOCKS5)",
        port,
        listener.local_addr()?
    );

    let auth = match (username, password) {
        (Some(u), Some(p)) => Some((u, p)),
        _ => None,
    };

    loop {
        let (stream, peer_addr) = match listener.accept().await {
            Ok(res) => res,
            Err(e) => {
                tracing::error!("[INBOUND:{}] Failed to accept connection: {}", port, e);
                continue;
            }
        };

        let local_addr = match stream.local_addr() {
            Ok(addr) => addr,
            Err(e) => {
                tracing::error!(
                    "[INBOUND:{}] Failed to get local address for {}: {}",
                    port,
                    peer_addr,
                    e
                );
                continue;
            }
        };

        let auth = auth.clone();
        let tracker = Arc::clone(&tracker);

        tokio::spawn(async move {
            let mut peek_buf = [0u8; 1];
            let peek_res =
                tokio::time::timeout(Duration::from_secs(10), stream.peek(&mut peek_buf)).await;

            match peek_res {
                Ok(Ok(0)) => {}
                Ok(Ok(_)) => {
                    if peek_buf[0] == SOCKS_VERSION {
                        socks::handle_connection(
                            stream, peer_addr, local_addr, port, auth, tracker,
                        )
                        .await;
                    } else {
                        http::handle_connection(stream, peer_addr, port, auth, tracker).await;
                    }
                }
                Ok(Err(_)) | Err(_) => {}
            }
        });
    }
}
