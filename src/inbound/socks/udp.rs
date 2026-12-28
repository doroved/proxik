use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::net::UdpSocket;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio::time::{MissedTickBehavior, interval};

use crate::inbound::socks::proto::{Address, UdpPacket};
use crate::stats::ConnectionGuard;
use crate::utils::resolve_ipv4;

struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// NAT entry for a single UDP destination target.
struct OutboundEntry {
    socket: Arc<UdpSocket>,
    last_active: Instant,
    recv_task: JoinHandle<()>,
}

impl Drop for OutboundEntry {
    fn drop(&mut self) {
        self.recv_task.abort();
    }
}

/// Manages a single SOCKS5 UDP ASSOCIATE session (RFC 1928 Section 7).
/// Implements a per-target NAT table so one client can talk to multiple UDP destinations.
pub async fn run_session(
    inbound: Arc<UdpSocket>,
    port: u16,
    idle_timeout: Duration,
    guard: Arc<ConnectionGuard>,
) -> io::Result<()> {
    let mut buf = vec![0u8; 65535];

    // Learn client's UDP source address from the first packet.
    let (n, client_addr) = tokio::time::timeout(idle_timeout, inbound.recv_from(&mut buf))
        .await
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                "Client did not send any UDP packet",
            )
        })??;

    let nat: Arc<Mutex<HashMap<String, OutboundEntry>>> = Arc::new(Mutex::new(HashMap::new()));

    // Periodic sweeper to clean up idle NAT entries.
    let nat_for_sweep = Arc::clone(&nat);
    let _sweep_guard = AbortOnDrop(tokio::spawn(async move {
        let mut tick = interval(Duration::from_secs(30));
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let mut map = nat_for_sweep.lock().await;
            let dead_keys: Vec<String> = map
                .iter()
                .filter(|(_, v)| v.last_active.elapsed() > idle_timeout)
                .map(|(k, _)| k.clone())
                .collect();

            for k in dead_keys {
                if map.remove(&k).is_some() {
                    tracing::info!(
                        "[UDP:{}] NAT entry for {} timed out and was removed.",
                        port,
                        k
                    );
                }
            }
        }
    }));

    handle_client_packet(&inbound, port, client_addr, &nat, &buf[..n], &guard).await?;

    loop {
        match tokio::time::timeout(idle_timeout, inbound.recv_from(&mut buf)).await {
            Ok(Ok((n, src))) => {
                if src != client_addr {
                    continue;
                }
                if let Err(e) =
                    handle_client_packet(&inbound, port, client_addr, &nat, &buf[..n], &guard).await
                {
                    tracing::error!("[UDP:{}] Error handling client packet: {}", port, e);
                    return Err(e);
                }
            }
            Ok(Err(e)) => return Err(e),
            Err(_) => return Ok(()),
        }
    }
}

async fn handle_client_packet(
    inbound: &Arc<UdpSocket>,
    port: u16,
    client_addr: SocketAddr,
    nat: &Arc<Mutex<HashMap<String, OutboundEntry>>>,
    raw: &[u8],
    guard: &Arc<ConnectionGuard>,
) -> io::Result<()> {
    let pkt = UdpPacket::parse(raw)?;

    let target_sock_addr: SocketAddr = match pkt.address {
        Address::IPv4(v4) => SocketAddr::V4(v4),
        Address::IPv6(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "IPv6 UDP is disabled, only IPv4 is supported",
            ));
        }
        Address::Domain(ref domain, dst_port) => {
            let full_addr = format!("{}:{}", domain, dst_port);
            resolve_ipv4(&full_addr).await?
        }
    };

    let target_key = target_sock_addr.to_string();
    let mut map = nat.lock().await;

    if !map.contains_key(&target_key) {
        let outbound = Arc::new(UdpSocket::bind("0.0.0.0:0").await?);

        let recv_task = {
            let outbound_rx = Arc::clone(&outbound);
            let inbound_tx = Arc::clone(inbound);
            let original_target_key = target_key.clone();
            let guard = Arc::clone(guard);

            tokio::spawn(async move {
                let mut buf = vec![0u8; 65535];
                loop {
                    match outbound_rx.recv_from(&mut buf).await {
                        Ok((n, src_addr)) => {
                            guard.add_rx(n as u64);
                            let response = UdpPacket::encode(&Address::from(src_addr), &buf[..n]);
                            if let Err(e) = inbound_tx.send_to(&response, client_addr).await {
                                tracing::error!(
                                    "[UDP:{}] Failed to send reply to client for target {}: {}",
                                    port,
                                    original_target_key,
                                    e
                                );
                                break;
                            }
                        }
                        Err(e) => {
                            tracing::error!(
                                "[UDP:{}] Error on outbound socket for target {}: {}",
                                port,
                                original_target_key,
                                e
                            );
                            break;
                        }
                    }
                }
            })
        };

        tracing::info!(
            "[UDP:{}] New NAT entry created for target: {}",
            port,
            target_key
        );
        map.insert(
            target_key.clone(),
            OutboundEntry {
                socket: outbound,
                last_active: Instant::now(),
                recv_task,
            },
        );
    }

    if let Some(entry) = map.get_mut(&target_key) {
        entry.last_active = Instant::now();
        guard.add_tx(pkt.data.len() as u64);
        entry.socket.send_to(&pkt.data, target_sock_addr).await?;
    } else {
        return Err(io::Error::other("Failed to get or create NAT entry"));
    }

    Ok(())
}
