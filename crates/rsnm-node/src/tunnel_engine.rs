//! Native bidirectional TCP port tunneling over multiplexed QUIC streams.
//!
//! Supports Local Forward (`127.0.0.1:<local> -> remote:<port>`), Reverse Forward
//! (`remote:<port> -> controller 127.0.0.1:<local>` for USB phone ADB `:5555` / Dart VM Service `:8888`),
//! and Peer-to-Peer forwarding (`master node -> worker node` for `llama.cpp` RPC `:50052`).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use anyhow::{Context, Result};
use rsnm_protocol::{
    ActiveTunnelInfo, NodeId, StreamKind, TunnelDirection, TunnelProtocol, TunnelStreamHeader,
    read_frame, write_frame,
};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

struct ManagedTunnel {
    info: ActiveTunnelInfo,
    active_conns: Arc<AtomicU32>,
    bytes_tx: Arc<AtomicU64>,
    bytes_rx: Arc<AtomicU64>,
    cancel: CancellationToken,
}

/// Manages active TCP port forwards (Local, Reverse, and P2P) over QUIC connections.
#[derive(Clone, Default)]
pub struct TunnelManager {
    tunnels: Arc<Mutex<HashMap<String, ManagedTunnel>>>,
}

impl std::fmt::Debug for TunnelManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TunnelManager").finish_non_exhaustive()
    }
}

impl TunnelManager {
    /// Creates an empty [`TunnelManager`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Opens a Local Forward (`127.0.0.1:<local_bind_port>` -> remote node `127.0.0.1:<remote_port>`).
    /// Returns the actual bound local TCP port (useful when `local_bind_port == 0`).
    #[allow(clippy::too_many_arguments)]
    pub async fn open_local_forward(
        &self,
        conn: quinn::Connection,
        tunnel_id: String,
        local_bind_port: u16,
        remote_port: u16,
        target_node_id: NodeId,
        target_node_name: String,
        protocol: TunnelProtocol,
        direction: TunnelDirection,
    ) -> Result<u16> {
        self.close_tunnel(&tunnel_id).await;

        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], local_bind_port)))
            .await
            .with_context(|| format!("failed to bind local tunnel port 127.0.0.1:{local_bind_port}"))?;
        let bound_port = listener.local_addr()?.port();

        let cancel = CancellationToken::new();
        let active_conns = Arc::new(AtomicU32::new(0));
        let bytes_tx = Arc::new(AtomicU64::new(0));
        let bytes_rx = Arc::new(AtomicU64::new(0));

        let info = ActiveTunnelInfo {
            id: tunnel_id.clone(),
            local_endpoint: format!("localhost:{bound_port}"),
            target_node_id,
            target_node_name,
            remote_port,
            direction,
            protocol,
            active: true,
            active_connections: 0,
            bytes_tx: 0,
            bytes_rx: 0,
        };

        {
            let mut map = self.tunnels.lock().await;
            map.insert(
                tunnel_id.clone(),
                ManagedTunnel {
                    info,
                    active_conns: Arc::clone(&active_conns),
                    bytes_tx: Arc::clone(&bytes_tx),
                    bytes_rx: Arc::clone(&bytes_rx),
                    cancel: cancel.clone(),
                },
            );
        }

        let tid = tunnel_id;
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = cancel.cancelled() => break,
                    accepted = listener.accept() => {
                        let Ok((tcp, _peer)) = accepted else {
                            break;
                        };
                        let conn_c = conn.clone();
                        let tid_c = tid.clone();
                        let conns_c = Arc::clone(&active_conns);
                        let tx_c = Arc::clone(&bytes_tx);
                        let rx_c = Arc::clone(&bytes_rx);

                        tokio::spawn(async move {
                            conns_c.fetch_add(1, Ordering::Relaxed);
                            if let Ok((mut q_send, q_recv)) = conn_c.open_bi().await {
                                let header = TunnelStreamHeader {
                                    tunnel_id: tid_c,
                                    target_host: "127.0.0.1".to_owned(),
                                    target_port: remote_port,
                                };
                                let init_ok = q_send
                                    .write_all(&[StreamKind::ForwardTunnel as u8])
                                    .await
                                    .is_ok()
                                    && write_frame(&mut q_send, &header).await.is_ok();
                                if init_ok {
                                    let (tx, rx) = pump_tcp_and_quic(tcp, q_send, q_recv).await;
                                    tx_c.fetch_add(tx, Ordering::Relaxed);
                                    rx_c.fetch_add(rx, Ordering::Relaxed);
                                }
                            }
                            conns_c.fetch_sub(1, Ordering::Relaxed);
                        });
                    }
                }
            }
        });

        Ok(bound_port)
    }

    /// Opens a Reverse Forward listener on a remote node (`127.0.0.1:<remote_bind_port>` -> controller
    /// `127.0.0.1:<controller_target_port>`). Returns the actual bound port on the remote node.
    pub async fn open_reverse_listener(
        &self,
        conn: quinn::Connection,
        tunnel_id: String,
        remote_bind_port: u16,
        controller_target_port: u16,
        controller_node_id: NodeId,
    ) -> Result<u16> {
        self.close_tunnel(&tunnel_id).await;

        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], remote_bind_port)))
            .await
            .with_context(|| format!("failed to bind reverse tunnel port 127.0.0.1:{remote_bind_port}"))?;
        let bound_port = listener.local_addr()?.port();

        let cancel = CancellationToken::new();
        let active_conns = Arc::new(AtomicU32::new(0));
        let bytes_tx = Arc::new(AtomicU64::new(0));
        let bytes_rx = Arc::new(AtomicU64::new(0));

        let info = ActiveTunnelInfo {
            id: tunnel_id.clone(),
            local_endpoint: format!("127.0.0.1:{bound_port}"),
            target_node_id: controller_node_id,
            target_node_name: "Controller".to_owned(),
            remote_port: controller_target_port,
            direction: TunnelDirection::ReverseForward,
            protocol: TunnelProtocol::Tcp,
            active: true,
            active_connections: 0,
            bytes_tx: 0,
            bytes_rx: 0,
        };

        {
            let mut map = self.tunnels.lock().await;
            map.insert(
                tunnel_id.clone(),
                ManagedTunnel {
                    info,
                    active_conns: Arc::clone(&active_conns),
                    bytes_tx: Arc::clone(&bytes_tx),
                    bytes_rx: Arc::clone(&bytes_rx),
                    cancel: cancel.clone(),
                },
            );
        }

        let tid = tunnel_id;
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = cancel.cancelled() => break,
                    accepted = listener.accept() => {
                        let Ok((tcp, _peer)) = accepted else {
                            break;
                        };
                        let conn_c = conn.clone();
                        let tid_c = tid.clone();
                        let conns_c = Arc::clone(&active_conns);
                        let tx_c = Arc::clone(&bytes_tx);
                        let rx_c = Arc::clone(&bytes_rx);

                        tokio::spawn(async move {
                            conns_c.fetch_add(1, Ordering::Relaxed);
                            if let Ok((mut q_send, q_recv)) = conn_c.open_bi().await {
                                let header = TunnelStreamHeader {
                                    tunnel_id: tid_c,
                                    target_host: "127.0.0.1".to_owned(),
                                    target_port: controller_target_port,
                                };
                                let init_ok = q_send
                                    .write_all(&[StreamKind::ReverseTunnel as u8])
                                    .await
                                    .is_ok()
                                    && write_frame(&mut q_send, &header).await.is_ok();
                                if init_ok {
                                    let (tx, rx) = pump_tcp_and_quic(tcp, q_send, q_recv).await;
                                    tx_c.fetch_add(tx, Ordering::Relaxed);
                                    rx_c.fetch_add(rx, Ordering::Relaxed);
                                }
                            }
                            conns_c.fetch_sub(1, Ordering::Relaxed);
                        });
                    }
                }
            }
        });

        Ok(bound_port)
    }

    /// Closes a single active tunnel listener.
    pub async fn close_tunnel(&self, tunnel_id: &str) -> bool {
        let removed = {
            let mut map = self.tunnels.lock().await;
            map.remove(tunnel_id)
        };
        if let Some(t) = removed {
            t.cancel.cancel();
            true
        } else {
            false
        }
    }

    /// Closes all active tunnel listeners cleanly.
    pub async fn close_all(&self) {
        let all: Vec<ManagedTunnel> = {
            let mut map = self.tunnels.lock().await;
            map.drain().map(|(_, v)| v).collect()
        };
        for t in all {
            t.cancel.cancel();
        }
    }

    /// Snapshots all active tunnels with live traffic counters for the GUI drawer table.
    pub async fn snapshot(&self) -> Vec<ActiveTunnelInfo> {
        let map = self.tunnels.lock().await;
        let mut list: Vec<ActiveTunnelInfo> = map
            .values()
            .map(|t| {
                let mut info = t.info.clone();
                info.active_connections = t.active_conns.load(Ordering::Relaxed);
                info.bytes_tx = t.bytes_tx.load(Ordering::Relaxed);
                info.bytes_rx = t.bytes_rx.load(Ordering::Relaxed);
                info
            })
            .collect();
        list.sort_by(|a, b| a.id.cmp(&b.id));
        list
    }
}

/// Handles an incoming `StreamKind::ForwardTunnel` or `StreamKind::ReverseTunnel` stream by
/// connecting to the requested local TCP port and piping traffic bidirectionally.
pub async fn handle_incoming_tunnel_stream(
    q_send: quinn::SendStream,
    mut q_recv: quinn::RecvStream,
) -> Result<()> {
    let header: TunnelStreamHeader = read_frame(&mut q_recv).await?;
    let target_addr = format!("{}:{}", header.target_host, header.target_port);
    let tcp = TcpStream::connect(&target_addr)
        .await
        .with_context(|| format!("tunnel '{}' failed to connect to {}", header.tunnel_id, target_addr))?;

    let _ = pump_tcp_and_quic(tcp, q_send, q_recv).await;
    Ok(())
}

/// Copies bytes bidirectionally between a TCP socket and a QUIC bidirectional stream.
async fn pump_tcp_and_quic<S, R>(mut tcp: TcpStream, mut q_send: S, mut q_recv: R) -> (u64, u64)
where
    S: AsyncWrite + Unpin,
    R: AsyncRead + Unpin,
{
    let (mut tcp_read, mut tcp_write) = tcp.split();
    let client_to_remote = async {
        let copied = tokio::io::copy(&mut tcp_read, &mut q_send).await.unwrap_or(0);
        let _ = q_send.shutdown().await;
        copied
    };
    let remote_to_client = async {
        let copied = tokio::io::copy(&mut q_recv, &mut tcp_write).await.unwrap_or(0);
        let _ = tcp_write.shutdown().await;
        copied
    };

    tokio::join!(client_to_remote, remote_to_client)
}
