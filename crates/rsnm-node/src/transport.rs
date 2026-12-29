//! Native encrypted multiplexed QUIC transport (`quinn` + `rustls/ring`) with Ed25519 + pairing-token auth.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use rsnm_protocol::{
    HardwareTelemetry, InstalledToolchain, LogEvent, ModuleInstance, NodeIdentity,
    PeerSummary, ProvisionProgress, ResourceLimits, RpcRequest, RpcResponse, StreamKind,
    SyncTarget, ToolchainKind, TunnelDirection, TunnelProtocol, build_quic_client_tls,
    build_quic_server_tls, compute_pairing_proof, read_frame, verify_pairing_proof, write_frame,
};
use tokio::sync::{broadcast, watch};
use tokio_util::sync::CancellationToken;

use crate::config::NodePaths;
use crate::process::ProcessManager;
use crate::sync_engine::{SyncStats, handle_sync_stream, send_incremental_sync};
use crate::toolchain::ToolchainManager;
use crate::tunnel_engine::{TunnelManager, handle_incoming_tunnel_stream};

/// Shared node services accessed by incoming QUIC peer connections.
#[derive(Debug, Clone)]
pub struct NodeServices {
    pub identity: Arc<NodeIdentity>,
    pub display_name: String,
    pub pairing_token: String,
    pub paths: NodePaths,
    pub telemetry_rx: watch::Receiver<HardwareTelemetry>,
    pub log_tx: broadcast::Sender<LogEvent>,
    pub processes: ProcessManager,
    pub toolchains: ToolchainManager,
    pub tunnels: TunnelManager,
}

/// Dual-role QUIC mesh endpoint capable of both accepting peers and dialing remote peers.
#[derive(Clone)]
pub struct MeshTransport {
    endpoint: quinn::Endpoint,
    identity: Arc<NodeIdentity>,
    local_addr: SocketAddr,
}

impl std::fmt::Debug for MeshTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MeshTransport")
            .field("local_addr", &self.local_addr)
            .field("node_id", self.identity.node_id())
            .finish()
    }
}

impl MeshTransport {
    /// Binds a single UDP socket configured with Ed25519 mTLS for both server and client QUIC sessions.
    pub fn bind(bind_addr: SocketAddr, identity: Arc<NodeIdentity>) -> Result<Self> {
        let server_tls = build_quic_server_tls(&identity)?;
        let client_tls = build_quic_client_tls(&identity)?;

        let mut transport_cfg = quinn::TransportConfig::default();
        transport_cfg.keep_alive_interval(Some(Duration::from_secs(5)));
        transport_cfg.max_idle_timeout(Some(
            Duration::from_secs(30)
                .try_into()
                .context("invalid quic idle timeout")?,
        ));
        let transport_cfg = Arc::new(transport_cfg);

        let quic_server_crypto = QuicServerConfig::try_from(server_tls)
            .context("failed to wrap rustls ServerConfig for quinn")?;
        let mut server_config = quinn::ServerConfig::with_crypto(Arc::new(quic_server_crypto));
        server_config.transport_config(Arc::clone(&transport_cfg));

        let quic_client_crypto = QuicClientConfig::try_from(client_tls)
            .context("failed to wrap rustls ClientConfig for quinn")?;
        let mut client_config = quinn::ClientConfig::new(Arc::new(quic_client_crypto));
        client_config.transport_config(transport_cfg);

        let mut endpoint = quinn::Endpoint::server(server_config, bind_addr)
            .with_context(|| format!("failed to bind QUIC UDP socket on {bind_addr}"))?;
        endpoint.set_default_client_config(client_config);

        let local_addr = endpoint.local_addr()?;
        Ok(Self {
            endpoint,
            identity,
            local_addr,
        })
    }

    /// Returns the actual bound UDP socket address.
    #[must_use]
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Spawns the server accept loop dispatching incoming authenticated peer connections.
    pub fn spawn_accept_loop(&self, services: NodeServices, cancel: CancellationToken) {
        let endpoint = self.endpoint.clone();
        let transport = self.clone();

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = cancel.cancelled() => break,
                    incoming = endpoint.accept() => {
                        let Some(connecting) = incoming else {
                            break;
                        };
                        let svc = services.clone();
                        let tr = transport.clone();
                        let c = cancel.clone();
                        tokio::spawn(async move {
                            if let Ok(conn) = connecting.await
                                && let Err(err) = handle_server_connection(conn, svc, tr, c).await
                            {
                                tracing::debug!(error = %err, "peer connection closed");
                            }
                        });
                    }
                }
            }
        });
    }

    /// Dials a remote `rsnm-node` over QUIC, verifies its pairing handshake, and returns a [`PeerClient`].
    pub async fn connect_peer(
        &self,
        addr: SocketAddr,
        pairing_token: &str,
        local_summary: PeerSummary,
        tunnels: TunnelManager,
    ) -> Result<PeerClient> {
        let connecting = self
            .endpoint
            .connect(addr, "localhost")
            .with_context(|| format!("failed to initiate QUIC connect to {addr}"))?;
        let conn = tokio::time::timeout(Duration::from_secs(8), connecting)
            .await
            .with_context(|| format!("QUIC connect timed out to {addr}"))?
            .with_context(|| format!("QUIC handshake failed to {addr}"))?;

        let pubkey = self.identity.public_key_bytes();
        let proof = compute_pairing_proof(pairing_token, self.identity.node_id(), &pubkey);

        let (mut send, mut recv) = conn.open_bi().await?;
        send.write_all(&[StreamKind::ControlRpc as u8]).await?;
        write_frame(
            &mut send,
            &RpcRequest::Authenticate {
                node_id: self.identity.node_id().clone(),
                public_key: pubkey,
                pairing_proof: proof,
                peer: local_summary,
            },
        )
        .await?;

        let remote_peer = match read_frame::<_, RpcResponse>(&mut recv).await? {
            RpcResponse::Authenticated { peer } => peer,
            RpcResponse::Error { code, message } => {
                conn.close(1u32.into(), b"auth failed");
                bail!("peer rejected auth [{code}]: {message}");
            }
            other => {
                conn.close(1u32.into(), b"unexpected handshake");
                bail!("unexpected handshake response: {other:?}");
            }
        };

        // Background task handling incoming ReverseTunnel streams initiated by the remote node.
        let conn_bg = conn.clone();
        tokio::spawn(async move {
            while let Ok((q_send, mut q_recv)) = conn_bg.accept_bi().await {
                tokio::spawn(async move {
                    let mut tag = [0u8; 1];
                    if q_recv.read_exact(&mut tag).await.is_err() {
                        return;
                    }
                    if matches!(StreamKind::try_from(tag[0]), Ok(StreamKind::ReverseTunnel)) {
                        let _ = handle_incoming_tunnel_stream(q_send, q_recv).await;
                    }
                });
            }
        });

        Ok(PeerClient {
            conn,
            remote_peer,
            tunnels,
        })
    }

    /// Gracefully closes the QUIC endpoint.
    pub fn close(&self) {
        self.endpoint.close(0u32.into(), b"shutdown");
    }
}

async fn handle_server_connection(
    conn: quinn::Connection,
    services: NodeServices,
    transport: MeshTransport,
    cancel: CancellationToken,
) -> Result<()> {
    // First bidirectional stream MUST authenticate with valid Ed25519 + pairing-token proof.
    let (mut auth_send, mut auth_recv) = conn.accept_bi().await?;
    let mut tag = [0u8; 1];
    auth_recv.read_exact(&mut tag).await?;
    if StreamKind::try_from(tag[0])? != StreamKind::ControlRpc {
        conn.close(2u32.into(), b"expected auth control stream");
        bail!("first stream was not ControlRpc");
    }

    let req: RpcRequest = read_frame(&mut auth_recv).await?;
    let client_peer = match req {
        RpcRequest::Authenticate {
            node_id,
            public_key,
            pairing_proof,
            peer,
        } => {
            if !verify_pairing_proof(&services.pairing_token, &node_id, &public_key, &pairing_proof)
            {
                let _ = write_frame(
                    &mut auth_send,
                    &RpcResponse::Error {
                        code: "AUTH_REJECTED".to_owned(),
                        message: "invalid pairing token".to_owned(),
                    },
                )
                .await;
                conn.close(3u32.into(), b"auth rejected");
                bail!("peer {node_id} failed pairing token check");
            }
            peer
        }
        _ => {
            let _ = write_frame(
                &mut auth_send,
                &RpcResponse::Error {
                    code: "AUTH_REQUIRED".to_owned(),
                    message: "must authenticate first".to_owned(),
                },
            )
            .await;
            conn.close(3u32.into(), b"auth required");
            bail!("peer did not send Authenticate first");
        }
    };

    let local_summary = PeerSummary {
        node_id: services.identity.node_id().clone(),
        hostname: services.display_name.clone(),
        os: rsnm_protocol::OsKind::current(),
        quic_port: transport.local_addr().port(),
    };
    write_frame(
        &mut auth_send,
        &RpcResponse::Authenticated {
            peer: local_summary,
        },
    )
    .await?;
    let _ = auth_send.finish();

    // Authenticated multiplexed stream dispatch loop.
    loop {
        tokio::select! {
            () = cancel.cancelled() => {
                conn.close(0u32.into(), b"node shutdown");
                break;
            }
            accepted = conn.accept_bi() => {
                let Ok((q_send, mut q_recv)) = accepted else {
                    break;
                };
                let svc = services.clone();
                let tr = transport.clone();
                let conn_c = conn.clone();
                let peer_c = client_peer.clone();
                let c = cancel.clone();

                tokio::spawn(async move {
                    let mut stream_tag = [0u8; 1];
                    if q_recv.read_exact(&mut stream_tag).await.is_err() {
                        return;
                    }
                    let Ok(kind) = StreamKind::try_from(stream_tag[0]) else {
                        return;
                    };
                    match kind {
                        StreamKind::ControlRpc => {
                            let _ = handle_rpc_stream(q_send, q_recv, svc, tr, conn_c, peer_c).await;
                        }
                        StreamKind::LogStream => {
                            let _ = handle_log_subscription(q_send, svc.log_tx.subscribe(), c).await;
                        }
                        StreamKind::FileSync => {
                            let mut s = q_send;
                            let mut r = q_recv;
                            let _ = handle_sync_stream(&mut s, &mut r, &svc.paths).await;
                        }
                        StreamKind::ForwardTunnel | StreamKind::ReverseTunnel => {
                            let _ = handle_incoming_tunnel_stream(q_send, q_recv).await;
                        }
                    }
                });
            }
        }
    }

    Ok(())
}

async fn handle_rpc_stream(
    mut send: quinn::SendStream,
    mut recv: quinn::RecvStream,
    services: NodeServices,
    transport: MeshTransport,
    conn: quinn::Connection,
    client_peer: PeerSummary,
) -> Result<()> {
    let req: RpcRequest = read_frame(&mut recv).await?;
    let resp = match req {
        RpcRequest::Ping { sent_at_ms } => RpcResponse::Pong {
            sent_at_ms,
            server_time_ms: now_ms(),
        },
        RpcRequest::GetTelemetry => {
            let mut snap = services.telemetry_rx.borrow().clone();
            snap.rtt_ms = conn.rtt().as_secs_f32() * 1000.0;
            RpcResponse::Telemetry(Box::new(snap))
        }
        RpcRequest::ListToolchains => {
            RpcResponse::Toolchains(services.toolchains.list_installed())
        }
        RpcRequest::EnsureToolchain { kind, version } => {
            match services.toolchains.ensure_toolchain(kind, &version).await {
                Ok(progress) => RpcResponse::ToolchainReady(progress),
                Err(err) => RpcResponse::Error {
                    code: "TOOLCHAIN_ERROR".to_owned(),
                    message: err.to_string(),
                },
            }
        }
        RpcRequest::ClearCache { kind } => match services.toolchains.clear_cache(kind) {
            Ok(freed_bytes) => RpcResponse::CacheCleared { freed_bytes },
            Err(err) => RpcResponse::Error {
                code: "CLEAR_CACHE_ERROR".to_owned(),
                message: err.to_string(),
            },
        },
        RpcRequest::StartModule {
            module,
            workspace_id,
            rpc_endpoints,
            limits,
        } => {
            let id = module.id.clone();
            match services
                .processes
                .start_module(*module, workspace_id, rpc_endpoints, limits)
                .await
            {
                Ok(pid) => RpcResponse::ModuleStarted { module_id: id, pid },
                Err(err) => RpcResponse::Error {
                    code: "START_FAILED".to_owned(),
                    message: err.to_string(),
                },
            }
        }
        RpcRequest::StopModule { module_id } => {
            match services.processes.stop_module(&module_id).await {
                Ok(_) => RpcResponse::ModuleStopped { module_id },
                Err(err) => RpcResponse::Error {
                    code: "STOP_FAILED".to_owned(),
                    message: err.to_string(),
                },
            }
        }
        RpcRequest::RestartModule { module_id } => {
            match services.processes.restart_module(&module_id).await {
                Ok(pid) => RpcResponse::ModuleStarted { module_id, pid },
                Err(err) => RpcResponse::Error {
                    code: "RESTART_FAILED".to_owned(),
                    message: err.to_string(),
                },
            }
        }
        RpcRequest::StopAllModules => {
            let count = services.processes.stop_all().await;
            services.tunnels.close_all().await;
            RpcResponse::AllStopped { count }
        }
        RpcRequest::OpenReverseTunnel {
            tunnel_id,
            remote_bind_port,
            controller_target_port,
        } => match services
            .tunnels
            .open_reverse_listener(
                conn,
                tunnel_id.clone(),
                remote_bind_port,
                controller_target_port,
                client_peer.node_id,
            )
            .await
        {
            Ok(bound_port) => RpcResponse::TunnelOpened {
                tunnel_id,
                bound_port,
            },
            Err(err) => RpcResponse::Error {
                code: "TUNNEL_FAILED".to_owned(),
                message: err.to_string(),
            },
        },
        RpcRequest::OpenPeerTunnel {
            tunnel_id,
            local_bind_port,
            peer_addr,
            pairing_token,
            remote_port,
        } => match peer_addr.parse::<SocketAddr>() {
            Ok(sock_addr) => {
                let my_summary = PeerSummary {
                    node_id: services.identity.node_id().clone(),
                    hostname: services.display_name.clone(),
                    os: rsnm_protocol::OsKind::current(),
                    quic_port: transport.local_addr().port(),
                };
                match transport
                    .connect_peer(sock_addr, &pairing_token, my_summary, services.tunnels.clone())
                    .await
                {
                    Ok(peer_client) => match services
                        .tunnels
                        .open_local_forward(
                            peer_client.conn.clone(),
                            tunnel_id.clone(),
                            local_bind_port,
                            remote_port,
                            peer_client.remote_peer.node_id.clone(),
                            peer_client.remote_peer.hostname.clone(),
                            TunnelProtocol::LlamaRpc,
                            TunnelDirection::PeerToPeer,
                        )
                        .await
                    {
                        Ok(bound_port) => RpcResponse::TunnelOpened {
                            tunnel_id,
                            bound_port,
                        },
                        Err(err) => RpcResponse::Error {
                            code: "PEER_TUNNEL_FAILED".to_owned(),
                            message: err.to_string(),
                        },
                    },
                    Err(err) => RpcResponse::Error {
                        code: "PEER_CONNECT_FAILED".to_owned(),
                        message: err.to_string(),
                    },
                }
            }
            Err(err) => RpcResponse::Error {
                code: "BAD_ADDR".to_owned(),
                message: err.to_string(),
            },
        },
        RpcRequest::CloseTunnel { tunnel_id } => {
            let _ = services.tunnels.close_tunnel(&tunnel_id).await;
            RpcResponse::TunnelClosed { tunnel_id }
        }
        RpcRequest::Authenticate { .. } => RpcResponse::Error {
            code: "ALREADY_AUTH".to_owned(),
            message: "connection already authenticated".to_owned(),
        },
    };

    write_frame(&mut send, &resp).await?;
    let _ = send.finish();
    Ok(())
}

async fn handle_log_subscription(
    mut send: quinn::SendStream,
    mut rx: broadcast::Receiver<LogEvent>,
    cancel: CancellationToken,
) -> Result<()> {
    loop {
        tokio::select! {
            () = cancel.cancelled() => break,
            msg = rx.recv() => {
                match msg {
                    Ok(event) => {
                        if write_frame(&mut send, &event).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
    Ok(())
}

/// Authenticated QUIC client handle to a remote `rsnm-node` peer.
#[derive(Clone)]
pub struct PeerClient {
    conn: quinn::Connection,
    remote_peer: PeerSummary,
    tunnels: TunnelManager,
}

impl std::fmt::Debug for PeerClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PeerClient")
            .field("remote_peer", &self.remote_peer)
            .field("rtt_ms", &self.rtt_ms())
            .finish()
    }
}

impl PeerClient {
    /// Returns the authenticated remote peer summary.
    #[must_use]
    pub fn remote_peer(&self) -> &PeerSummary {
        &self.remote_peer
    }

    /// Returns the live QUIC-measured round-trip latency in milliseconds.
    #[must_use]
    pub fn rtt_ms(&self) -> f32 {
        self.conn.rtt().as_secs_f32() * 1000.0
    }

    /// Returns the remote UDP socket address.
    #[must_use]
    pub fn remote_address(&self) -> SocketAddr {
        self.conn.remote_address()
    }

    /// Sends a single control-plane RPC request over a multiplexed QUIC stream `0x01`.
    pub async fn call_rpc(&self, req: &RpcRequest) -> Result<RpcResponse> {
        let (mut send, mut recv) = self.conn.open_bi().await?;
        send.write_all(&[StreamKind::ControlRpc as u8]).await?;
        write_frame(&mut send, req).await?;
        let _ = send.finish();
        let resp = read_frame(&mut recv).await?;
        Ok(resp)
    }

    /// Measures explicit RPC ping RTT in milliseconds.
    pub async fn ping_ms(&self) -> Result<f32> {
        let started = std::time::Instant::now();
        let resp = self
            .call_rpc(&RpcRequest::Ping {
                sent_at_ms: now_ms(),
            })
            .await?;
        match resp {
            RpcResponse::Pong { .. } => Ok(started.elapsed().as_secs_f32() * 1000.0),
            RpcResponse::Error { code, message } => bail!("ping error [{code}]: {message}"),
            other => bail!("unexpected ping response: {other:?}"),
        }
    }

    /// Fetches the latest live hardware & GPU telemetry snapshot from the peer.
    pub async fn get_telemetry(&self) -> Result<HardwareTelemetry> {
        match self.call_rpc(&RpcRequest::GetTelemetry).await? {
            RpcResponse::Telemetry(mut t) => {
                t.rtt_ms = self.rtt_ms();
                Ok(*t)
            }
            RpcResponse::Error { code, message } => bail!("telemetry error [{code}]: {message}"),
            other => bail!("unexpected telemetry response: {other:?}"),
        }
    }

    /// Lists portable toolchains installed on the peer.
    pub async fn list_toolchains(&self) -> Result<Vec<InstalledToolchain>> {
        match self.call_rpc(&RpcRequest::ListToolchains).await? {
            RpcResponse::Toolchains(list) => Ok(list),
            RpcResponse::Error { code, message } => bail!("toolchains error [{code}]: {message}"),
            other => bail!("unexpected toolchains response: {other:?}"),
        }
    }

    /// Ensures a portable toolchain is downloaded/cached on the peer.
    pub async fn ensure_toolchain(
        &self,
        kind: ToolchainKind,
        version: &str,
    ) -> Result<ProvisionProgress> {
        match self
            .call_rpc(&RpcRequest::EnsureToolchain {
                kind,
                version: version.to_owned(),
            })
            .await?
        {
            RpcResponse::ToolchainReady(p) => Ok(p),
            RpcResponse::Error { code, message } => bail!("provision error [{code}]: {message}"),
            other => bail!("unexpected provision response: {other:?}"),
        }
    }

    /// Clears cached portable toolchains on the remote peer and returns reclaimed bytes.
    pub async fn clear_cache(&self, kind: Option<ToolchainKind>) -> Result<u64> {
        match self.call_rpc(&RpcRequest::ClearCache { kind }).await? {
            RpcResponse::CacheCleared { freed_bytes } => Ok(freed_bytes),
            RpcResponse::Error { code, message } => bail!("clear cache error [{code}]: {message}"),
            other => bail!("unexpected clear cache response: {other:?}"),
        }
    }

    /// Starts an isolated module on the remote peer.
    pub async fn start_module(
        &self,
        module: ModuleInstance,
        workspace_id: Option<String>,
        rpc_endpoints: Vec<String>,
        limits: ResourceLimits,
    ) -> Result<u32> {
        match self
            .call_rpc(&RpcRequest::StartModule {
                module: Box::new(module),
                workspace_id,
                rpc_endpoints,
                limits,
            })
            .await?
        {
            RpcResponse::ModuleStarted { pid, .. } => Ok(pid),
            RpcResponse::Error { code, message } => bail!("start module error [{code}]: {message}"),
            other => bail!("unexpected start module response: {other:?}"),
        }
    }

    /// Stops a module on the remote peer.
    pub async fn stop_module(&self, module_id: &str) -> Result<()> {
        match self
            .call_rpc(&RpcRequest::StopModule {
                module_id: module_id.to_owned(),
            })
            .await?
        {
            RpcResponse::ModuleStopped { .. } => Ok(()),
            RpcResponse::Error { code, message } => bail!("stop module error [{code}]: {message}"),
            other => bail!("unexpected stop module response: {other:?}"),
        }
    }

    /// Stops every module and tunnel on the remote peer.
    pub async fn stop_all(&self) -> Result<usize> {
        match self.call_rpc(&RpcRequest::StopAllModules).await? {
            RpcResponse::AllStopped { count } => Ok(count),
            RpcResponse::Error { code, message } => bail!("stop all error [{code}]: {message}"),
            other => bail!("unexpected stop all response: {other:?}"),
        }
    }

    /// Incrementally syncs a local workspace or same-OS SDK directory to the remote peer over QUIC stream `0x03`.
    pub async fn sync_directory(&self, local_root: &Path, target: SyncTarget) -> Result<SyncStats> {
        let (mut send, mut recv) = self.conn.open_bi().await?;
        send.write_all(&[StreamKind::FileSync as u8]).await?;
        let stats = send_incremental_sync(&mut send, &mut recv, local_root, target).await?;
        let _ = send.finish();
        Ok(stats)
    }

    /// Opens a Local Forward TCP tunnel (`127.0.0.1:<local_port>` -> remote `127.0.0.1:<remote_port>`).
    pub async fn open_local_forward(
        &self,
        tunnel_id: String,
        local_port: u16,
        remote_port: u16,
        protocol: TunnelProtocol,
    ) -> Result<u16> {
        self.tunnels
            .open_local_forward(
                self.conn.clone(),
                tunnel_id,
                local_port,
                remote_port,
                self.remote_peer.node_id.clone(),
                self.remote_peer.hostname.clone(),
                protocol,
                TunnelDirection::LocalForward,
            )
            .await
    }

    /// Requests the remote peer to bind a Reverse Forward TCP listener forwarding back to controller `127.0.0.1:<controller_target_port>`.
    pub async fn open_reverse_forward(
        &self,
        tunnel_id: &str,
        remote_bind_port: u16,
        controller_target_port: u16,
    ) -> Result<u16> {
        match self
            .call_rpc(&RpcRequest::OpenReverseTunnel {
                tunnel_id: tunnel_id.to_owned(),
                remote_bind_port,
                controller_target_port,
            })
            .await?
        {
            RpcResponse::TunnelOpened { bound_port, .. } => Ok(bound_port),
            RpcResponse::Error { code, message } => bail!("reverse tunnel error [{code}]: {message}"),
            other => bail!("unexpected reverse tunnel response: {other:?}"),
        }
    }

    /// Requests this peer to open a direct P2P QUIC tunnel to a third worker peer (for Mode B `llama.cpp` RPC).
    pub async fn open_peer_tunnel(
        &self,
        tunnel_id: &str,
        local_bind_port: u16,
        worker_addr: &str,
        pairing_token: &str,
        worker_remote_port: u16,
    ) -> Result<u16> {
        match self
            .call_rpc(&RpcRequest::OpenPeerTunnel {
                tunnel_id: tunnel_id.to_owned(),
                local_bind_port,
                peer_addr: worker_addr.to_owned(),
                pairing_token: pairing_token.to_owned(),
                remote_port: worker_remote_port,
            })
            .await?
        {
            RpcResponse::TunnelOpened { bound_port, .. } => Ok(bound_port),
            RpcResponse::Error { code, message } => bail!("peer tunnel error [{code}]: {message}"),
            other => bail!("unexpected peer tunnel response: {other:?}"),
        }
    }

    /// Subscribes to the peer's live stdout/stderr log stream on QUIC stream `0x02`.
    pub fn spawn_log_subscriber(
        &self,
        tx: tokio::sync::mpsc::Sender<LogEvent>,
        cancel: CancellationToken,
    ) {
        let conn = self.conn.clone();
        tokio::spawn(async move {
            let Ok((mut send, mut recv)) = conn.open_bi().await else {
                return;
            };
            if send.write_all(&[StreamKind::LogStream as u8]).await.is_err() {
                return;
            }
            loop {
                tokio::select! {
                    () = cancel.cancelled() => break,
                    frame = read_frame::<_, LogEvent>(&mut recv) => {
                        match frame {
                            Ok(event) => {
                                if tx.send(event).await.is_err() {
                                    break;
                                }
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
        });
    }

    /// Closes this peer connection cleanly.
    pub fn close(&self) {
        self.conn.close(0u32.into(), b"disconnect");
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}
