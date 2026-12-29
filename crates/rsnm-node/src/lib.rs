//! Embeddable and standalone headless R.S.N.M node agent library.

pub mod ai_mesh;
pub mod config;
pub mod discovery;
pub mod process;
pub mod sync_engine;
pub mod telemetry;
pub mod toolchain;
pub mod transport;
pub mod tunnel_engine;

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::Result;
use rsnm_protocol::{HardwareTelemetry, LogEvent, NodeId, NodeIdentity, OsKind, PeerSummary};
use tokio::sync::{broadcast, watch};
use tokio_util::sync::CancellationToken;

pub use config::{DEFAULT_PAIRING_TOKEN, DEFAULT_QUIC_PORT, NodeConfig, NodePaths};
pub use discovery::{DiscoveredPeer, MDNS_SERVICE_TYPE, MdnsDiscovery};
pub use process::ProcessManager;
pub use sync_engine::{SyncStats, scan_directory, spawn_workspace_watcher};
pub use toolchain::{LocalSdkInfo, ToolchainManager, extract_archive};
pub use transport::{MeshTransport, NodeServices, PeerClient};
pub use tunnel_engine::TunnelManager;

/// Running instance of an R.S.N.M node agent (used both standalone and embedded in `rsnm-app`).
pub struct NodeAgent {
    identity: Arc<NodeIdentity>,
    display_name: String,
    pairing_token: String,
    paths: NodePaths,
    transport: MeshTransport,
    telemetry_rx: watch::Receiver<HardwareTelemetry>,
    log_tx: broadcast::Sender<LogEvent>,
    processes: ProcessManager,
    toolchains: ToolchainManager,
    tunnels: TunnelManager,
    discovery: Option<MdnsDiscovery>,
    cancel: CancellationToken,
}

impl std::fmt::Debug for NodeAgent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeAgent")
            .field("node_id", self.identity.node_id())
            .field("display_name", &self.display_name)
            .field("local_addr", &self.transport.local_addr())
            .finish()
    }
}

impl NodeAgent {
    /// Starts a live [`NodeAgent`] with QUIC transport, telemetry sampler, process isolation,
    /// portable toolchain manager, tunnel manager, and optional `mdns-sd` LAN discovery.
    pub fn start(config: NodeConfig) -> Result<Self> {
        let identity = Arc::new(NodeIdentity::load_or_create(&config.paths.identity_key)?);
        let cancel = CancellationToken::new();
        let (log_tx, _) = broadcast::channel(512);

        let telemetry_rx = telemetry::spawn_telemetry_sampler(
            identity.node_id().clone(),
            config.display_name.clone(),
            config.paths.clone(),
            cancel.clone(),
        );

        let processes = ProcessManager::new(
            identity.node_id().clone(),
            config.display_name.clone(),
            config.paths.clone(),
            log_tx.clone(),
        );
        let toolchains = ToolchainManager::new(config.paths.clone());
        let tunnels = TunnelManager::new();

        let transport = MeshTransport::bind(config.bind_addr, Arc::clone(&identity))?;

        let services = NodeServices {
            identity: Arc::clone(&identity),
            display_name: config.display_name.clone(),
            pairing_token: config.pairing_token.clone(),
            paths: config.paths.clone(),
            telemetry_rx: telemetry_rx.clone(),
            log_tx: log_tx.clone(),
            processes: processes.clone(),
            toolchains: toolchains.clone(),
            tunnels: tunnels.clone(),
        };
        transport.spawn_accept_loop(services, cancel.clone());

        let discovery = if config.enable_mdns {
            let gpu_label = telemetry_rx
                .borrow()
                .gpu
                .as_ref()
                .map_or_else(|| "No GPU".to_owned(), |g| g.name.clone());
            Some(MdnsDiscovery::start(
                identity.node_id().clone(),
                &config.display_name,
                transport.local_addr().port(),
                &gpu_label,
                cancel.clone(),
            ))
        } else {
            None
        };

        Ok(Self {
            identity,
            display_name: config.display_name,
            pairing_token: config.pairing_token,
            paths: config.paths,
            transport,
            telemetry_rx,
            log_tx,
            processes,
            toolchains,
            tunnels,
            discovery,
            cancel,
        })
    }

    /// Returns this node's Ed25519-derived [`NodeId`].
    #[must_use]
    pub fn node_id(&self) -> &NodeId {
        self.identity.node_id()
    }

    /// Returns this node's human-readable hostname/display name.
    #[must_use]
    pub fn display_name(&self) -> &str {
        &self.display_name
    }

    /// Returns the pairing token accepted by this node.
    #[must_use]
    pub fn pairing_token(&self) -> &str {
        &self.pairing_token
    }

    /// Returns the bound QUIC socket address.
    #[must_use]
    pub fn local_addr(&self) -> SocketAddr {
        self.transport.local_addr()
    }

    /// Returns this node's [`NodePaths`].
    #[must_use]
    pub fn paths(&self) -> &NodePaths {
        &self.paths
    }

    /// Returns a [`PeerSummary`] describing this node.
    #[must_use]
    pub fn peer_summary(&self) -> PeerSummary {
        PeerSummary {
            node_id: self.identity.node_id().clone(),
            hostname: self.display_name.clone(),
            os: OsKind::current(),
            quic_port: self.transport.local_addr().port(),
        }
    }

    /// Returns a non-blocking receiver for local hardware telemetry snapshots.
    #[must_use]
    pub fn telemetry_receiver(&self) -> watch::Receiver<HardwareTelemetry> {
        self.telemetry_rx.clone()
    }

    /// Subscribes to local process stdout/stderr/system log events.
    #[must_use]
    pub fn subscribe_logs(&self) -> broadcast::Receiver<LogEvent> {
        self.log_tx.subscribe()
    }

    /// Returns a receiver for mDNS-discovered LAN peers if mDNS is enabled.
    #[must_use]
    pub fn discovered_peers_receiver(&self) -> Option<watch::Receiver<Vec<DiscoveredPeer>>> {
        self.discovery.as_ref().map(MdnsDiscovery::peers_receiver)
    }

    /// Returns the local [`ProcessManager`].
    #[must_use]
    pub fn processes(&self) -> &ProcessManager {
        &self.processes
    }

    /// Returns the local [`ToolchainManager`].
    #[must_use]
    pub fn toolchains(&self) -> &ToolchainManager {
        &self.toolchains
    }

    /// Returns the local [`TunnelManager`].
    #[must_use]
    pub fn tunnels(&self) -> &TunnelManager {
        &self.tunnels
    }

    /// Dials and authenticates against a remote `rsnm-node` over encrypted QUIC.
    pub async fn connect_peer(&self, addr: SocketAddr, pairing_token: &str) -> Result<PeerClient> {
        self.transport
            .connect_peer(
                addr,
                pairing_token,
                self.peer_summary(),
                self.tunnels.clone(),
            )
            .await
    }

    /// Gracefully shuts down all spawned processes, tunnels, mDNS, and QUIC endpoints.
    pub async fn shutdown(&self) {
        let _ = self.processes.stop_all().await;
        self.tunnels.close_all().await;
        self.cancel.cancel();
        self.transport.close();
    }
}
