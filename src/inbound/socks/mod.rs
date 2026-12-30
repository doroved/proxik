pub mod proto;
mod udp;

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::AsyncReadExt;
use tokio::net::{TcpStream, UdpSocket};

use crate::inbound::socks::proto::{
    Address, AuthMethod, Command, Reply, Request, authenticate_userpass, read_methods,
    read_request, write_auth_method, write_reply,
};
use crate::stats::ConnectionTracker;
use crate::utils::{format_bytes, resolve_ipv4};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
const UDP_IDLE_TIMEOUT: Duration = Duration::from_secs(180);

pub async fn handle_connection(
    mut stream: TcpStream,
    peer_addr: SocketAddr,
    local_addr: SocketAddr,
    port: u16,
    auth: Option<(String, String)>,
    tracker: Arc<ConnectionTracker>,
) {
    let request = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
        let methods = read_methods(&mut stream).await?;
        match auth {
            Some((ref user, ref pass)) => {
                if !methods.contains(&(AuthMethod::UsernamePassword as u8)) {
                    let _ = write_auth_method(&mut stream, AuthMethod::NoAcceptable).await;
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "Username/Password authentication required",
                    ));
                }
                write_auth_method(&mut stream, AuthMethod::UsernamePassword).await?;
                authenticate_userpass(&mut stream, user, pass).await?;
            }
            None => {
                if !methods.contains(&(AuthMethod::NoAuth as u8)) {
                    let _ = write_auth_method(&mut stream, AuthMethod::NoAcceptable).await;
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "No acceptable authentication method",
                    ));
                }
                write_auth_method(&mut stream, AuthMethod::NoAuth).await?;
            }
        }
        read_request(&mut stream).await
    })
    .await;

    let request = match request {
        Ok(Ok(req)) => req,
        Ok(Err(e)) => {
            tracing::warn!(
                "[SOCKS5:{}] Handshake error from {}: {}",
                port,
                peer_addr,
                e
            );
            return;
        }
        Err(_) => {
            tracing::warn!("[SOCKS5:{}] Handshake timeout from {}", port, peer_addr);
            return;
        }
    };

    if let Err(e) = handle_request(&mut stream, peer_addr, local_addr, port, request, tracker).await
    {
        tracing::warn!("[SOCKS5:{}] Connection {} error: {}", port, peer_addr, e);
    }
}

async fn handle_request(
    stream: &mut TcpStream,
    peer_addr: SocketAddr,
    local_addr: SocketAddr,
    port: u16,
    request: Request,
    tracker: Arc<ConnectionTracker>,
) -> io::Result<()> {
    match request.command {
        Command::Connect => {
            let target_display = request.address.to_string();
            tracing::info!(
                "[SOCKS5:{}] {} → connecting to {}",
                port,
                peer_addr,
                target_display
            );

            // Force IPv4 for outgoing connections
            let target_addr = match request.address {
                Address::IPv4(v4) => SocketAddr::V4(v4),
                Address::Domain(ref domain, dst_port) => {
                    let full_addr = format!("{}:{}", domain, dst_port);
                    match resolve_ipv4(&full_addr).await {
                        Ok(addr) => addr,
                        Err(e) => {
                            let _ = write_reply(
                                stream,
                                Reply::HostUnreachable,
                                &Address::unspecified(),
                            )
                            .await;
                            return Err(e);
                        }
                    }
                }
                Address::IPv6(_) => {
                    let _ = write_reply(
                        stream,
                        Reply::AddressTypeNotSupported,
                        &Address::unspecified(),
                    )
                    .await;
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "IPv6 is disabled, only IPv4 is supported",
                    ));
                }
            };

            let target = match TcpStream::connect(target_addr).await {
                Ok(t) => t,
                Err(e) => {
                    let _ = write_reply(stream, Reply::from_io_error(&e), &Address::unspecified())
                        .await;
                    return Err(e);
                }
            };

            let bound_addr = target
                .local_addr()
                .map(Address::from)
                .unwrap_or_else(|_| Address::unspecified());
            write_reply(stream, Reply::Succeeded, &bound_addr).await?;

            let guard = tracker.register(
                port,
                "SOCKS5",
                peer_addr.to_string(),
                target_display.clone(),
            );
            let mut counted_target = guard.wrap_stream(target);

            let start = Instant::now();
            tokio::select! {
                res = crate::inbound::copy_graceful(stream, &mut counted_target) => {
                    res?;
                }
                _ = guard.cancelled() => {
                    tracing::info!("[SOCKS5:{}] {} → {} killed via proxik top", port, peer_addr, target_display);
                }
            }

            tracing::info!(
                "[SOCKS5:{}] {} → {} | Sent: {}, Received: {} | Duration: {}",
                port,
                peer_addr,
                target_display,
                format_bytes(guard.tx()),
                format_bytes(guard.rx()),
                format!("{:.2?}", start.elapsed())
            );
        }
        Command::UdpAssociate => {
            let server_ip = local_addr.ip();
            let inbound = Arc::new(UdpSocket::bind("0.0.0.0:0").await?);
            let udp_port = inbound.local_addr()?.port();

            let reply_addr = Address::from(SocketAddr::new(server_ip, udp_port));
            write_reply(stream, Reply::Succeeded, &reply_addr).await?;

            tracing::info!(
                "[UDP:{}] Association created for {}. Client should send UDP to {}.",
                port,
                peer_addr,
                reply_addr
            );

            let guard = Arc::new(tracker.register(
                port,
                "UDP",
                peer_addr.to_string(),
                "UDP-ASSOC".to_string(),
            ));

            let start = Instant::now();
            // RFC 1928 Section 7: terminate UDP association immediately when TCP control stream closes.
            let tcp_closed = async {
                let mut buf = [0u8; 1];
                loop {
                    match stream.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                }
            };

            tokio::select! {
                res = udp::run_session(inbound, port, UDP_IDLE_TIMEOUT, Arc::clone(&guard)) => {
                    res?;
                }
                _ = tcp_closed => {}
                _ = guard.cancelled() => {
                    tracing::info!("[UDP:{}] Association for {} killed via proxik top", port, peer_addr);
                }
            }

            tracing::info!(
                "[UDP:{}] Association for {} ended | Sent: {}, Received: {} | Duration: {}",
                port,
                peer_addr,
                format_bytes(guard.tx()),
                format_bytes(guard.rx()),
                format!("{:.2?}", start.elapsed())
            );
        }
        Command::Bind | Command::Unsupported(_) => {
            write_reply(stream, Reply::CommandNotSupported, &Address::unspecified()).await?;
        }
    }

    Ok(())
}
