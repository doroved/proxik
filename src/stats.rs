use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::task::{Context as TaskContext, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, ReadBuf};
use tokio::net::UnixListener;
use tokio::sync::Notify;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionSnapshot {
    pub id: u64,
    pub port: u16,
    pub protocol: String,
    pub client: String,
    pub target: String,
    pub tx_bytes: u64,
    pub rx_bytes: u64,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct StatsSnapshot {
    pub total_tx_bytes: u64,
    pub total_rx_bytes: u64,
    pub uptime_ms: u64,
    pub connections: Vec<ConnectionSnapshot>,
}

struct ActiveConnection {
    id: u64,
    port: u16,
    protocol: &'static str,
    client: String,
    target: String,
    started_at: Instant,
    tx_bytes: Arc<AtomicU64>,
    rx_bytes: Arc<AtomicU64>,
    cancel: Arc<Notify>,
}

pub struct ConnectionTracker {
    started_at: Instant,
    next_id: AtomicU64,
    total_tx_bytes: Arc<AtomicU64>,
    total_rx_bytes: Arc<AtomicU64>,
    connections: RwLock<HashMap<u64, ActiveConnection>>,
}

impl ConnectionTracker {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            started_at: Instant::now(),
            next_id: AtomicU64::new(1),
            total_tx_bytes: Arc::new(AtomicU64::new(0)),
            total_rx_bytes: Arc::new(AtomicU64::new(0)),
            connections: RwLock::new(HashMap::new()),
        })
    }

    pub fn register(
        self: &Arc<Self>,
        port: u16,
        protocol: &'static str,
        client: String,
        target: String,
    ) -> ConnectionGuard {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let tx_bytes = Arc::new(AtomicU64::new(0));
        let rx_bytes = Arc::new(AtomicU64::new(0));
        let cancel = Arc::new(Notify::new());

        let conn = ActiveConnection {
            id,
            port,
            protocol,
            client,
            target,
            started_at: Instant::now(),
            tx_bytes: tx_bytes.clone(),
            rx_bytes: rx_bytes.clone(),
            cancel: cancel.clone(),
        };

        if let Ok(mut map) = self.connections.write() {
            map.insert(id, conn);
        }

        ConnectionGuard {
            id,
            tracker: Arc::clone(self),
            tx_bytes,
            rx_bytes,
            cancel,
        }
    }

    pub fn kill(&self, id: u64) -> bool {
        if let Ok(map) = self.connections.read()
            && let Some(conn) = map.get(&id)
        {
            conn.cancel.notify_one();
            return true;
        }
        false
    }

    pub fn snapshot(&self) -> StatsSnapshot {
        let mut connections = Vec::new();
        if let Ok(map) = self.connections.read() {
            connections.reserve(map.len());
            for conn in map.values() {
                connections.push(ConnectionSnapshot {
                    id: conn.id,
                    port: conn.port,
                    protocol: conn.protocol.to_string(),
                    client: conn.client.clone(),
                    target: conn.target.clone(),
                    tx_bytes: conn.tx_bytes.load(Ordering::Relaxed),
                    rx_bytes: conn.rx_bytes.load(Ordering::Relaxed),
                    duration_ms: conn.started_at.elapsed().as_millis() as u64,
                });
            }
        }
        StatsSnapshot {
            total_tx_bytes: self.total_tx_bytes.load(Ordering::Relaxed),
            total_rx_bytes: self.total_rx_bytes.load(Ordering::Relaxed),
            uptime_ms: self.started_at.elapsed().as_millis() as u64,
            connections,
        }
    }
}

pub struct ConnectionGuard {
    id: u64,
    tracker: Arc<ConnectionTracker>,
    tx_bytes: Arc<AtomicU64>,
    rx_bytes: Arc<AtomicU64>,
    cancel: Arc<Notify>,
}

impl ConnectionGuard {
    pub async fn cancelled(&self) {
        self.cancel.notified().await;
    }
    pub fn wrap_stream<S>(&self, inner: S) -> CountingStream<S> {
        CountingStream {
            inner,
            tx: Arc::clone(&self.tx_bytes),
            rx: Arc::clone(&self.rx_bytes),
            total_tx: Arc::clone(&self.tracker.total_tx_bytes),
            total_rx: Arc::clone(&self.tracker.total_rx_bytes),
        }
    }

    pub fn add_tx(&self, n: u64) {
        self.tx_bytes.fetch_add(n, Ordering::Relaxed);
        self.tracker.total_tx_bytes.fetch_add(n, Ordering::Relaxed);
    }

    pub fn add_rx(&self, n: u64) {
        self.rx_bytes.fetch_add(n, Ordering::Relaxed);
        self.tracker.total_rx_bytes.fetch_add(n, Ordering::Relaxed);
    }

    pub fn tx(&self) -> u64 {
        self.tx_bytes.load(Ordering::Relaxed)
    }

    pub fn rx(&self) -> u64 {
        self.rx_bytes.load(Ordering::Relaxed)
    }
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.tracker.connections.write() {
            map.remove(&self.id);
        }
    }
}

/// Wraps an outbound target stream to count bytes sent (write) and received (read)
/// for both the individual connection and the server-wide lifetime totals.
pub struct CountingStream<S> {
    inner: S,
    tx: Arc<AtomicU64>,
    rx: Arc<AtomicU64>,
    total_tx: Arc<AtomicU64>,
    total_rx: Arc<AtomicU64>,
}

impl<S: AsyncRead + Unpin> AsyncRead for CountingStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let res = Pin::new(&mut self.inner).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = &res {
            let read_bytes = buf.filled().len().saturating_sub(before) as u64;
            if read_bytes > 0 {
                self.rx.fetch_add(read_bytes, Ordering::Relaxed);
                self.total_rx.fetch_add(read_bytes, Ordering::Relaxed);
            }
        }
        res
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for CountingStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let res = Pin::new(&mut self.inner).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = &res
            && *n > 0
        {
            self.tx.fetch_add(*n as u64, Ordering::Relaxed);
            self.total_tx.fetch_add(*n as u64, Ordering::Relaxed);
        }
        res
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

pub fn get_socket_path() -> Result<PathBuf> {
    let base_dir = crate::config::Config::get_base_dir()?;
    Ok(base_dir.join("proxik.sock"))
}

pub async fn run_ipc_server(tracker: Arc<ConnectionTracker>) -> Result<()> {
    let sock_path = get_socket_path()?;
    if let Some(parent) = sock_path.parent() {
        std::fs::create_dir_all(parent).context("Failed to create directory for IPC socket")?;
    }
    if sock_path.exists() {
        let _ = std::fs::remove_file(&sock_path);
    }

    let listener = UnixListener::bind(&sock_path)
        .with_context(|| format!("Failed to bind IPC socket at {:?}", sock_path))?;

    loop {
        let (stream, _) = listener.accept().await?;
        let tracker = Arc::clone(&tracker);
        tokio::spawn(async move {
            let (reader, mut writer) = stream.into_split();
            let push_now = Arc::new(Notify::new());

            let cmd_tracker = Arc::clone(&tracker);
            let cmd_push = Arc::clone(&push_now);
            let cmd_task = tokio::spawn(async move {
                let mut lines = BufReader::new(reader).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if let Some(id_str) = line.trim().strip_prefix("KILL ")
                        && let Ok(id) = id_str.trim().parse::<u64>()
                        && cmd_tracker.kill(id)
                    {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        cmd_push.notify_one();
                    }
                }
            });

            let mut ticker = tokio::time::interval(Duration::from_secs(2));
            loop {
                tokio::select! {
                    _ = ticker.tick() => {}
                    _ = push_now.notified() => {}
                }
                let snapshot = tracker.snapshot();
                let Ok(mut line) = serde_json::to_string(&snapshot) else {
                    break;
                };
                line.push('\n');
                if writer.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
            }
            cmd_task.abort();
        });
    }
}
