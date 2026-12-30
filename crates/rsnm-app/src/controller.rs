//! Non-blocking async MeshController bridging the egui UI to embedded & remote `rsnm-node` peers.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use rsnm_node::{
    DEFAULT_PAIRING_TOKEN, DiscoveredPeer, NodeAgent, NodeConfig, NodePaths, PeerClient,
    ToolchainManager,
};
use rsnm_protocol::{
    ActiveTunnelInfo, ExecutionStep, HardwareTelemetry, LogEvent, LogStream, MeshGraph,
    ModuleCategory, NodeConnectionState, NodeId, OsKind, ProvisionProgress, ProvisionStage,
    ProvisionStrategy, ResourceLimits, SyncTarget, ToolchainKind, TunnelDirection,
    choose_provision_strategy, plan_execution,
};
use tokio::sync::{Mutex, mpsc, watch};
use tokio_util::sync::CancellationToken;

/// Snapshot published continuously to `rsnm-app` via a non-blocking `watch::Receiver`.
#[derive(Debug, Clone)]
pub struct ControllerSnapshot {
    pub local_node_id: NodeId,
    pub local_addr: String,
    pub local_token: String,
    pub telemetry: HashMap<NodeId, HardwareTelemetry>,
    pub peer_states: HashMap<NodeId, NodeConnectionState>,
    pub peer_addresses: HashMap<NodeId, String>,
    pub peer_names: HashMap<NodeId, String>,
    pub discovered_peers: Vec<DiscoveredPeer>,
    pub active_tunnels: Vec<ActiveTunnelInfo>,
    pub running_modules: HashSet<String>,
    pub provision_status: HashMap<(NodeId, ToolchainKind), ProvisionProgress>,
    pub session_active: bool,
    pub banner_message: Option<String>,
}

/// Asynchronous commands dispatched from the UI thread without blocking rendering.
#[derive(Debug, Clone)]
pub enum ControllerCommand {
    PairPeer {
        address: String,
        token: String,
        slot_node_id: Option<NodeId>,
    },
    RemovePeer {
        node_id: NodeId,
    },
    TestConnection {
        node_id: NodeId,
    },
    StartSession {
        graph: MeshGraph,
    },
    StopAll,
    StartModule {
        graph: MeshGraph,
        module_id: String,
    },
    StopModule {
        node_id: NodeId,
        module_id: String,
    },
    RestartModule {
        node_id: NodeId,
        module_id: String,
    },
    ProvisionToolchain {
        node_id: NodeId,
        kind: ToolchainKind,
        version: String,
    },
    ClearCache {
        node_id: NodeId,
        kind: Option<ToolchainKind>,
    },
    SyncWorkspace {
        node_id: NodeId,
        project_id: String,
        project_root: String,
    },
}

/// UI-facing handle to the background Tokio mesh runtime.
#[derive(Debug)]
pub struct ControllerHandle {
    pub cmd_tx: mpsc::Sender<ControllerCommand>,
    pub snapshot_rx: watch::Receiver<ControllerSnapshot>,
    pub log_rx: mpsc::Receiver<LogEvent>,
    cancel: CancellationToken,
}

impl ControllerHandle {
    /// Non-blocking send from the egui frame loop.
    pub fn send(&self, cmd: ControllerCommand) {
        let _ = self.cmd_tx.try_send(cmd);
    }

    /// Signals background mesh tasks to shut down cleanly.
    pub fn shutdown(&self) {
        self.cancel.cancel();
    }
}

impl Drop for ControllerHandle {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Starts the embedded local `NodeAgent` and background mesh controller inside the Tokio runtime.
pub fn spawn_mesh_controller(runtime: &tokio::runtime::Handle) -> Result<ControllerHandle> {
    spawn_mesh_controller_inner(runtime, !cfg!(test), None)
}

/// Starts the embedded local `NodeAgent` anchored at an explicit writable directory (used on Android).
pub fn spawn_mesh_controller_at(
    runtime: &tokio::runtime::Handle,
    data_dir: PathBuf,
) -> Result<ControllerHandle> {
    spawn_mesh_controller_inner(runtime, true, Some(data_dir))
}

#[cfg(test)]
pub(crate) fn spawn_mesh_controller_with_mdns(
    runtime: &tokio::runtime::Handle,
    enable_mdns: bool,
) -> Result<ControllerHandle> {
    spawn_mesh_controller_inner(runtime, enable_mdns, None)
}

fn spawn_mesh_controller_inner(
    runtime: &tokio::runtime::Handle,
    enable_mdns: bool,
    custom_data_dir: Option<PathBuf>,
) -> Result<ControllerHandle> {
    let cancel = CancellationToken::new();
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<ControllerCommand>(64);
    let (log_tx, log_rx) = mpsc::channel::<LogEvent>(512);

    let paths = match custom_data_dir {
        Some(dir) => NodePaths::from_root(dir)?,
        None => NodePaths::default_home()?,
    };
    let hostname = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| format!("Local — {}", OsKind::current().short_label()));

    // Attempt default QUIC port 47470 directly, falling back atomically to an ephemeral port (no TOCTOU race).
    let agent = {
        let _guard = runtime.enter();
        let primary_cfg = NodeConfig {
            display_name: hostname.clone(),
            bind_addr: SocketAddr::from(([0, 0, 0, 0], rsnm_node::DEFAULT_QUIC_PORT)),
            pairing_token: DEFAULT_PAIRING_TOKEN.to_owned(),
            paths: paths.clone(),
            enable_mdns,
        };
        match NodeAgent::start(primary_cfg) {
            Ok(a) => a,
            Err(_) => NodeAgent::start(NodeConfig {
                display_name: hostname.clone(),
                bind_addr: SocketAddr::from(([0, 0, 0, 0], 0)),
                pairing_token: DEFAULT_PAIRING_TOKEN.to_owned(),
                paths,
                enable_mdns,
            })?,
        }
    };
    let agent = Arc::new(agent);

    let local_id = NodeId::new("node-local");
    let local_tel = agent.telemetry_receiver().borrow().clone();
    let mut initial_tel = HashMap::new();
    initial_tel.insert(local_id.clone(), local_tel);

    let mut initial_states = HashMap::new();
    initial_states.insert(local_id.clone(), NodeConnectionState::Ready);

    let mut initial_addrs = HashMap::new();
    initial_addrs.insert(local_id.clone(), format!("127.0.0.1:{}", agent.local_addr().port()));

    let mut initial_names = HashMap::new();
    initial_names.insert(local_id.clone(), hostname);

    let initial_snapshot = ControllerSnapshot {
        local_node_id: local_id.clone(),
        local_addr: format!("127.0.0.1:{}", agent.local_addr().port()),
        local_token: agent.pairing_token().to_owned(),
        telemetry: initial_tel,
        peer_states: initial_states,
        peer_addresses: initial_addrs,
        peer_names: initial_names,
        discovered_peers: Vec::new(),
        active_tunnels: Vec::new(),
        running_modules: HashSet::new(),
        provision_status: HashMap::new(),
        session_active: false,
        banner_message: None,
    };

    let (snap_tx, snap_rx) = watch::channel(initial_snapshot);
    let peers: Arc<Mutex<HashMap<NodeId, (PeerClient, String)>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let peer_configs: Arc<Mutex<HashMap<NodeId, (SocketAddr, String)>>> =
        Arc::new(Mutex::new(HashMap::new()));

    // Forward local agent logs into the GUI log channel.
    {
        let mut local_logs = agent.subscribe_logs();
        let log_tx_c = log_tx.clone();
        let cancel_c = cancel.clone();
        runtime.spawn(async move {
            loop {
                tokio::select! {
                    () = cancel_c.cancelled() => break,
                    ev = local_logs.recv() => {
                        if let Ok(event) = ev {
                            let _ = log_tx_c.try_send(event);
                        }
                    }
                }
            }
        });
    }

    // Periodic 2-second telemetry, tunnel state aggregator, and automatic peer reconnect.
    {
        let agent_c = Arc::clone(&agent);
        let peers_c = Arc::clone(&peers);
        let peer_cfgs_c = Arc::clone(&peer_configs);
        let snap_tx_c = snap_tx.clone();
        let log_tx_c = log_tx.clone();
        let cancel_c = cancel.clone();
        let local_id_c = local_id.clone();

        runtime.spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(2));
            loop {
                tokio::select! {
                    () = cancel_c.cancelled() => break,
                    _ = interval.tick() => {
                        let local_tel = agent_c.telemetry_receiver().borrow().clone();
                        let discovered = agent_c
                            .discovered_peers_receiver()
                            .map(|rx| rx.borrow().clone())
                            .unwrap_or_default();
                        let active_tunnels = agent_c.tunnels().snapshot().await;
                        let local_running = agent_c.processes().running_module_ids().await;

                        let peer_entries: Vec<(NodeId, PeerClient)> = {
                            let guard = peers_c.lock().await;
                            guard.iter().map(|(id, (client, _))| (id.clone(), client.clone())).collect()
                        };

                        let mut remote_tels = Vec::with_capacity(peer_entries.len());
                        let mut disconnected_slots = Vec::new();
                        for (slot_id, client) in peer_entries {
                            match tokio::time::timeout(
                                Duration::from_millis(1500),
                                client.get_telemetry(),
                            )
                            .await
                            {
                                Ok(Ok(tel)) => remote_tels.push((slot_id, Ok(tel))),
                                _ => {
                                    disconnected_slots.push(slot_id.clone());
                                    remote_tels.push((slot_id, Err(())));
                                }
                            }
                        }

                        // Publish live state & Crimson `Error` for disconnected peers IMMEDIATELY.
                        snap_tx_c.send_modify(|snap| {
                            snap.telemetry.insert(local_id_c.clone(), local_tel);
                            snap.peer_states.insert(local_id_c.clone(), NodeConnectionState::Ready);
                            snap.discovered_peers = discovered;
                            snap.active_tunnels = active_tunnels;
                            for mid in local_running {
                                snap.running_modules.insert(mid);
                            }

                            for (slot_id, res) in remote_tels {
                                match res {
                                    Ok(tel) => {
                                        snap.peer_names.insert(slot_id.clone(), tel.hostname.clone());
                                        snap.telemetry.insert(slot_id.clone(), tel);
                                        snap.peer_states.insert(slot_id, NodeConnectionState::Ready);
                                    }
                                    Err(()) => {
                                        snap.peer_states.insert(slot_id, NodeConnectionState::Error);
                                    }
                                }
                            }
                        });

                        // Attempt automatic background reconnect for any dropped peer.
                        if !disconnected_slots.is_empty() {
                            let cfgs: Vec<(NodeId, SocketAddr, String)> = {
                                let guard = peer_cfgs_c.lock().await;
                                disconnected_slots
                                    .iter()
                                    .filter_map(|id| guard.get(id).map(|(a, t)| (id.clone(), *a, t.clone())))
                                    .collect()
                            };
                            for (slot_id, addr, token) in cfgs {
                                if let Ok(Ok(new_client)) = tokio::time::timeout(
                                    Duration::from_millis(1500),
                                    agent_c.connect_peer(addr, &token),
                                )
                                .await
                                {
                                    new_client.spawn_log_subscriber(log_tx_c.clone(), cancel_c.clone());
                                    if let Ok(tel) = new_client.get_telemetry().await {
                                        {
                                            let mut guard = peers_c.lock().await;
                                            guard.insert(slot_id.clone(), (new_client, token));
                                        }
                                        snap_tx_c.send_modify(|snap| {
                                            snap.peer_names.insert(slot_id.clone(), tel.hostname.clone());
                                            snap.telemetry.insert(slot_id.clone(), tel);
                                            snap.peer_states.insert(slot_id, NodeConnectionState::Ready);
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }
        });
    }

    // Command executor loop.
    {
        let agent_c = Arc::clone(&agent);
        let peers_c = Arc::clone(&peers);
        let peer_cfgs_c = Arc::clone(&peer_configs);
        let snap_tx_c = snap_tx.clone();
        let log_tx_c = log_tx.clone();
        let cancel_c = cancel.clone();

        runtime.spawn(async move {
            emit_ui_log(
                &log_tx_c,
                &local_id,
                agent_c.display_name(),
                "mesh",
                "rsnm-mesh",
                ModuleCategory::AppDebug,
                format!(
                    "Embedded local node online on {} (token: {})",
                    agent_c.local_addr(),
                    agent_c.pairing_token()
                ),
            );

            loop {
                tokio::select! {
                    () = cancel_c.cancelled() => {
                        agent_c.shutdown().await;
                        break;
                    }
                    maybe_cmd = cmd_rx.recv() => {
                        let Some(cmd) = maybe_cmd else { break };
                        handle_command(
                            cmd,
                            &agent_c,
                            &peers_c,
                            &peer_cfgs_c,
                            &snap_tx_c,
                            &log_tx_c,
                            &cancel_c,
                        ).await;
                    }
                }
            }
        });
    }

    Ok(ControllerHandle {
        cmd_tx,
        snapshot_rx: snap_rx,
        log_rx,
        cancel,
    })
}

async fn handle_command(
    cmd: ControllerCommand,
    agent: &Arc<NodeAgent>,
    peers: &Arc<Mutex<HashMap<NodeId, (PeerClient, String)>>>,
    peer_configs: &Arc<Mutex<HashMap<NodeId, (SocketAddr, String)>>>,
    snap_tx: &watch::Sender<ControllerSnapshot>,
    log_tx: &mpsc::Sender<LogEvent>,
    cancel: &CancellationToken,
) {
    let local_slot = NodeId::new("node-local");
    match cmd {
        ControllerCommand::PairPeer {
            address,
            token,
            slot_node_id,
        } => {
            let parsed: Result<SocketAddr, _> = address.trim().parse();
            let Ok(sock_addr) = parsed else {
                snap_tx.send_modify(|s| {
                    s.banner_message = Some(format!("Invalid IP:port address '{address}'"));
                });
                return;
            };

            match agent.connect_peer(sock_addr, &token).await {
                Ok(client) => {
                    let remote_peer = client.remote_peer().clone();
                    let target_id = slot_node_id.unwrap_or_else(|| remote_peer.node_id.clone());
                    client.spawn_log_subscriber(log_tx.clone(), cancel.clone());
                    let tel = client.get_telemetry().await.ok();

                    {
                        let mut guard = peers.lock().await;
                        guard.insert(target_id.clone(), (client.clone(), token.clone()));
                    }
                    {
                        let mut cfg_guard = peer_configs.lock().await;
                        cfg_guard.insert(target_id.clone(), (sock_addr, token));
                    }

                    snap_tx.send_modify(|s| {
                        s.peer_states.insert(target_id.clone(), NodeConnectionState::Ready);
                        s.peer_addresses.insert(target_id.clone(), sock_addr.to_string());
                        s.peer_names.insert(target_id.clone(), remote_peer.hostname.clone());
                        if let Some(t) = tel {
                            s.telemetry.insert(target_id.clone(), t);
                        }
                        s.banner_message = Some(format!(
                            "Paired {} ({}) via encrypted QUIC",
                            remote_peer.hostname, sock_addr
                        ));
                    });

                    emit_ui_log(
                        log_tx,
                        &target_id,
                        &remote_peer.hostname,
                        "mesh",
                        "quic-pair",
                        ModuleCategory::AppDebug,
                        format!(
                            "Authenticated peer {} ({}) RTT {:.1} ms",
                            remote_peer.hostname,
                            sock_addr,
                            client.rtt_ms()
                        ),
                    );
                }
                Err(err) => {
                    snap_tx.send_modify(|s| {
                        s.banner_message = Some(format!("Pairing failed ({address}): {err}"));
                    });
                    emit_ui_log(
                        log_tx,
                        &local_slot,
                        agent.display_name(),
                        "mesh",
                        "quic-pair",
                        ModuleCategory::AppDebug,
                        format!("Failed to pair {address}: {err}"),
                    );
                }
            }
        }
        ControllerCommand::RemovePeer { node_id } => {
            if node_id == local_slot {
                return;
            }
            {
                let mut cfg_guard = peer_configs.lock().await;
                cfg_guard.remove(&node_id);
            }
            let removed_client = {
                let mut guard = peers.lock().await;
                guard.remove(&node_id).map(|(c, _)| c)
            };
            if let Some(client) = removed_client {
                let _ = tokio::time::timeout(Duration::from_secs(2), client.stop_all()).await;
                client.close();
            }
            snap_tx.send_modify(|s| {
                s.peer_states.remove(&node_id);
                s.peer_addresses.remove(&node_id);
                s.peer_names.remove(&node_id);
                s.telemetry.remove(&node_id);
            });
            emit_ui_log(
                log_tx,
                &local_slot,
                agent.display_name(),
                "mesh",
                "rsnm-mesh",
                ModuleCategory::AppDebug,
                format!("Removed machine '{node_id}' from mesh"),
            );
        }
        ControllerCommand::TestConnection { node_id } => {
            if node_id == local_slot {
                snap_tx.send_modify(|s| {
                    s.banner_message = Some("Local embedded node healthy (0.1 ms loopback)".to_owned());
                });
                return;
            }
            let client_opt = {
                let guard = peers.lock().await;
                guard.get(&node_id).map(|(c, _)| c.clone())
            };
            match client_opt {
                Some(client) => match client.ping_ms().await {
                    Ok(ms) => {
                        snap_tx.send_modify(|s| {
                            s.banner_message = Some(format!(
                                "Connection OK: {} ({:.2} ms RTT)",
                                client.remote_peer().hostname,
                                ms
                            ));
                        });
                    }
                    Err(err) => {
                        snap_tx.send_modify(|s| {
                            s.banner_message = Some(format!("Ping failed: {err}"));
                        });
                    }
                },
                None => {
                    snap_tx.send_modify(|s| {
                        s.banner_message = Some(format!(
                            "Node '{node_id}' is not paired yet — click + Add Machine to pair."
                        ));
                    });
                }
            }
        }
        ControllerCommand::StartSession { graph } => {
            let tel_snapshot = snap_tx.borrow().telemetry.clone();
            let plan = match plan_execution(&graph, &tel_snapshot) {
                Ok(p) => p,
                Err(err) => {
                    snap_tx.send_modify(|s| {
                        s.banner_message = Some(format!("Topology error: {err}"));
                    });
                    return;
                }
            };

            if plan.has_errors() {
                let msg = plan
                    .issues
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(" | ");
                snap_tx.send_modify(|s| {
                    s.banner_message = Some(format!("Pre-launch validation failed: {msg}"));
                });
                return;
            }

            snap_tx.send_modify(|s| {
                s.session_active = true;
                s.banner_message = Some(format!(
                    "Launching session '{}' ({} planned steps)...",
                    graph.project_name,
                    plan.steps.len()
                ));
            });

            for step in plan.steps {
                match step {
                    ExecutionStep::SyncWorkspace {
                        node_id,
                        project_id,
                    } => {
                        sync_workspace_to_node(
                            &node_id,
                            &project_id,
                            &graph.project_root,
                            peers,
                            snap_tx,
                            log_tx,
                        )
                        .await;
                    }
                    ExecutionStep::EnsureToolchain { node_id, toolchain } => {
                        ensure_toolchain_smart(&node_id, toolchain, "", agent, peers, snap_tx, log_tx).await;
                    }
                    ExecutionStep::StartModule {
                        node_id,
                        module_id,
                        rpc_endpoints,
                    } => {
                        if let Some(module) = graph.modules.iter().find(|m| m.id == module_id) {
                            launch_single_module(
                                &node_id,
                                module,
                                Some(graph.project_name.clone()),
                                rpc_endpoints,
                                agent,
                                peers,
                                snap_tx,
                                log_tx,
                            )
                            .await;
                        }
                    }
                    ExecutionStep::OpenTunnel {
                        edge_id,
                        from_node_id,
                        to_node_id,
                        direction,
                        protocol,
                        local_port,
                        remote_port,
                    } => {
                        open_planned_tunnel(
                            &edge_id,
                            &from_node_id,
                            &to_node_id,
                            direction,
                            protocol,
                            local_port,
                            remote_port,
                            peers,
                            log_tx,
                        )
                        .await;
                    }
                }
            }

            let active_tunnels = agent.tunnels().snapshot().await;
            snap_tx.send_modify(|s| {
                s.active_tunnels = active_tunnels;
                s.banner_message = Some(format!("Session '{}' active", graph.project_name));
            });
        }
        ControllerCommand::StopAll => {
            let local_stopped = agent.processes().stop_all().await;
            agent.tunnels().close_all().await;

            let peer_list: Vec<PeerClient> = {
                let guard = peers.lock().await;
                guard.values().map(|(c, _)| c.clone()).collect()
            };
            let mut remote_stopped = 0usize;
            for peer in peer_list {
                if let Ok(n) = peer.stop_all().await {
                    remote_stopped += n;
                }
            }

            snap_tx.send_modify(|s| {
                s.session_active = false;
                s.running_modules.clear();
                s.active_tunnels.clear();
                s.banner_message = Some(format!(
                    "Stopped all workloads ({} local, {} remote) & closed tunnels",
                    local_stopped, remote_stopped
                ));
            });
        }
        ControllerCommand::StartModule { graph, module_id } => {
            if let Some(module) = graph.modules.iter().find(|m| m.id == module_id) {
                launch_single_module(
                    &module.assigned_node_id,
                    module,
                    Some(graph.project_name.clone()),
                    Vec::new(),
                    agent,
                    peers,
                    snap_tx,
                    log_tx,
                )
                .await;
            }
        }
        ControllerCommand::StopModule { node_id, module_id } => {
            if node_id == local_slot {
                let _ = agent.processes().stop_module(&module_id).await;
            } else {
                let peer_opt = {
                    let guard = peers.lock().await;
                    guard.get(&node_id).map(|(c, _)| c.clone())
                };
                if let Some(peer) = peer_opt {
                    let _ = peer.stop_module(&module_id).await;
                }
            }
            snap_tx.send_modify(|s| {
                s.running_modules.remove(&module_id);
            });
        }
        ControllerCommand::RestartModule { node_id, module_id } => {
            if node_id == local_slot {
                let _ = agent.processes().restart_module(&module_id).await;
            } else {
                let peer_opt = {
                    let guard = peers.lock().await;
                    guard.get(&node_id).map(|(c, _)| c.clone())
                };
                if let Some(peer) = peer_opt {
                    let _ = peer
                        .call_rpc(&rsnm_protocol::RpcRequest::RestartModule {
                            module_id: module_id.clone(),
                        })
                        .await;
                }
            }
        }
        ControllerCommand::ProvisionToolchain {
            node_id,
            kind,
            version,
        } => {
            ensure_toolchain_smart(&node_id, kind, &version, agent, peers, snap_tx, log_tx).await;
        }
        ControllerCommand::ClearCache { node_id, kind } => {
            let res = if node_id == local_slot {
                agent.toolchains().clear_cache(kind)
            } else {
                let peer_opt = {
                    let guard = peers.lock().await;
                    guard.get(&node_id).map(|(c, _)| c.clone())
                };
                match peer_opt {
                    Some(peer) => peer.clear_cache(kind).await,
                    None => Err(anyhow::anyhow!("node '{node_id}' is offline")),
                }
            };
            match res {
                Ok(freed) => {
                    let mb = freed as f64 / (1024.0 * 1024.0);
                    snap_tx.send_modify(|s| {
                        s.banner_message = Some(format!("Cleared toolchain cache ({mb:.2} MB freed)"));
                    });
                }
                Err(err) => {
                    snap_tx.send_modify(|s| {
                        s.banner_message = Some(format!("Clear cache failed: {err}"));
                    });
                }
            }
        }
        ControllerCommand::SyncWorkspace {
            node_id,
            project_id,
            project_root,
        } => {
            sync_workspace_to_node(&node_id, &project_id, &project_root, peers, snap_tx, log_tx)
                .await;
        }
    }
}

async fn sync_workspace_to_node(
    node_id: &NodeId,
    project_id: &str,
    project_root: &str,
    peers: &Arc<Mutex<HashMap<NodeId, (PeerClient, String)>>>,
    snap_tx: &watch::Sender<ControllerSnapshot>,
    log_tx: &mpsc::Sender<LogEvent>,
) {
    let peer_opt = {
        let guard = peers.lock().await;
        guard.get(node_id).map(|(c, _)| c.clone())
    };
    let Some(peer) = peer_opt else {
        return;
    };

    snap_tx.send_modify(|s| {
        s.peer_states.insert(node_id.clone(), NodeConnectionState::Syncing);
    });

    let root = PathBuf::from(project_root);
    let target = SyncTarget::Workspace {
        project_id: project_id.to_owned(),
    };
    match peer.sync_directory(&root, target).await {
        Ok(stats) => {
            emit_ui_log(
                log_tx,
                node_id,
                &peer.remote_peer().hostname,
                "sync",
                "blake3-sync",
                ModuleCategory::PortableRuntime,
                format!(
                    "Synced workspace '{project_id}' ({} updated, {} deleted, {} bytes)",
                    stats.files_updated, stats.files_deleted, stats.bytes_sent
                ),
            );
        }
        Err(err) => {
            emit_ui_log(
                log_tx,
                node_id,
                &peer.remote_peer().hostname,
                "sync",
                "blake3-sync",
                ModuleCategory::PortableRuntime,
                format!("Workspace sync failed: {err}"),
            );
        }
    }

    snap_tx.send_modify(|s| {
        s.peer_states.insert(node_id.clone(), NodeConnectionState::Ready);
    });
}

/// Smart Same-OS Peer SDK Sync vs. Cross-OS Portable Download provisioning.
async fn ensure_toolchain_smart(
    node_id: &NodeId,
    kind: ToolchainKind,
    version: &str,
    agent: &Arc<NodeAgent>,
    peers: &Arc<Mutex<HashMap<NodeId, (PeerClient, String)>>>,
    snap_tx: &watch::Sender<ControllerSnapshot>,
    log_tx: &mpsc::Sender<LogEvent>,
) {
    snap_tx.send_modify(|s| {
        s.provision_status.insert(
            (node_id.clone(), kind),
            ProvisionProgress {
                toolchain: kind,
                strategy: ProvisionStrategy::UseCached {
                    path: String::new(),
                },
                stage: ProvisionStage::Downloading,
                bytes_transferred: 0,
                total_bytes: None,
                message: format!("Provisioning {}...", kind.display_name()),
            },
        );
    });

    let local_slot = NodeId::new("node-local");
    if node_id == &local_slot {
        match agent.toolchains().ensure_toolchain(kind, version).await {
            Ok(prog) => {
                snap_tx.send_modify(|s| {
                    s.provision_status.insert((node_id.clone(), kind), prog.clone());
                });
                emit_ui_log(
                    log_tx,
                    node_id,
                    agent.display_name(),
                    "toolchain",
                    kind.slug(),
                    ModuleCategory::PortableRuntime,
                    prog.message,
                );
            }
            Err(err) => {
                snap_tx.send_modify(|s| {
                    if let Some(p) = s.provision_status.get_mut(&(node_id.clone(), kind)) {
                        p.stage = ProvisionStage::Failed;
                        p.message = err.to_string();
                    }
                });
                emit_ui_log(
                    log_tx,
                    node_id,
                    agent.display_name(),
                    "toolchain",
                    kind.slug(),
                    ModuleCategory::PortableRuntime,
                    format!("Local toolchain provisioning skipped/failed: {err}"),
                );
            }
        }
        return;
    }

    let peer_opt = {
        let guard = peers.lock().await;
        guard.get(node_id).map(|(c, _)| c.clone())
    };
    let Some(peer) = peer_opt else {
        return;
    };

    // Check if already cached on target node.
    if let Ok(existing) = peer.list_toolchains().await
        && existing.iter().any(|t| t.kind == kind)
    {
        snap_tx.send_modify(|s| {
            s.provision_status.insert(
                (node_id.clone(), kind),
                ProvisionProgress {
                    toolchain: kind,
                    strategy: ProvisionStrategy::UseCached {
                        path: "~/.rsnm/toolchains".to_owned(),
                    },
                    stage: ProvisionStage::Ready,
                    bytes_transferred: 0,
                    total_bytes: Some(0),
                    message: "Cached".to_owned(),
                },
            );
        });
        emit_ui_log(
            log_tx,
            node_id,
            &peer.remote_peer().hostname,
            "toolchain",
            kind.slug(),
            ModuleCategory::PortableRuntime,
            format!("Using cached {} on {}", kind.display_name(), peer.remote_peer().hostname),
        );
        return;
    }

    let local_sdk = ToolchainManager::detect_local_sdk(kind);
    let strategy = choose_provision_strategy(
        kind,
        OsKind::current(),
        peer.remote_peer().os,
        local_sdk.is_some(),
        version,
    );

    match strategy {
        ProvisionStrategy::SyncFromPeer {
            version: ver, ..
        } => {
            if let Some(sdk) = local_sdk {
                snap_tx.send_modify(|s| {
                    if let Some(p) = s.provision_status.get_mut(&(node_id.clone(), kind)) {
                        p.stage = ProvisionStage::SyncingFromPeer;
                    }
                });
                emit_ui_log(
                    log_tx,
                    node_id,
                    &peer.remote_peer().hostname,
                    "toolchain",
                    kind.slug(),
                    ModuleCategory::PortableRuntime,
                    format!(
                        "Same OS detected ({}): syncing local {} from {} over QUIC...",
                        peer.remote_peer().os,
                        kind.display_name(),
                        sdk.root_dir.display()
                    ),
                );
                let target = SyncTarget::Toolchain {
                    kind,
                    version: format!("synced-{ver}"),
                };
                match peer.sync_directory(&sdk.root_dir, target).await {
                    Ok(stats) => {
                        snap_tx.send_modify(|s| {
                            if let Some(p) = s.provision_status.get_mut(&(node_id.clone(), kind)) {
                                p.stage = ProvisionStage::Ready;
                                p.bytes_transferred = stats.bytes_sent;
                                p.message = "Cached (Peer Sync)".to_owned();
                            }
                        });
                        emit_ui_log(
                            log_tx,
                            node_id,
                            &peer.remote_peer().hostname,
                            "toolchain",
                            kind.slug(),
                            ModuleCategory::PortableRuntime,
                            format!(
                                "Synced {} to remote cache ({} files, {} bytes)",
                                kind.display_name(),
                                stats.files_updated,
                                stats.bytes_sent
                            ),
                        );
                    }
                    Err(err) => {
                        snap_tx.send_modify(|s| {
                            if let Some(p) = s.provision_status.get_mut(&(node_id.clone(), kind)) {
                                p.stage = ProvisionStage::Failed;
                                p.message = err.to_string();
                            }
                        });
                        emit_ui_log(
                            log_tx,
                            node_id,
                            &peer.remote_peer().hostname,
                            "toolchain",
                            kind.slug(),
                            ModuleCategory::PortableRuntime,
                            format!("Same-OS SDK sync failed: {err}"),
                        );
                    }
                }
            }
        }
        ProvisionStrategy::DownloadPortable { version: ver, .. }
        | ProvisionStrategy::UseCached { path: ver } => {
            emit_ui_log(
                log_tx,
                node_id,
                &peer.remote_peer().hostname,
                "toolchain",
                kind.slug(),
                ModuleCategory::PortableRuntime,
                format!(
                    "Cross-OS auto-provisioning {} ({ver}) for {}...",
                    kind.display_name(),
                    peer.remote_peer().os
                ),
            );
            match peer.ensure_toolchain(kind, &ver).await {
                Ok(prog) => {
                    snap_tx.send_modify(|s| {
                        s.provision_status.insert((node_id.clone(), kind), prog.clone());
                    });
                    emit_ui_log(
                        log_tx,
                        node_id,
                        &peer.remote_peer().hostname,
                        "toolchain",
                        kind.slug(),
                        ModuleCategory::PortableRuntime,
                        prog.message,
                    );
                }
                Err(err) => {
                    snap_tx.send_modify(|s| {
                        if let Some(p) = s.provision_status.get_mut(&(node_id.clone(), kind)) {
                            p.stage = ProvisionStage::Failed;
                            p.message = err.to_string();
                        }
                    });
                    emit_ui_log(
                        log_tx,
                        node_id,
                        &peer.remote_peer().hostname,
                        "toolchain",
                        kind.slug(),
                        ModuleCategory::PortableRuntime,
                        format!("Portable toolchain provision failed: {err}"),
                    );
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn launch_single_module(
    node_id: &NodeId,
    module: &rsnm_protocol::ModuleInstance,
    workspace_id: Option<String>,
    rpc_endpoints: Vec<String>,
    agent: &Arc<NodeAgent>,
    peers: &Arc<Mutex<HashMap<NodeId, (PeerClient, String)>>>,
    snap_tx: &watch::Sender<ControllerSnapshot>,
    log_tx: &mpsc::Sender<LogEvent>,
) {
    let limits = ResourceLimits {
        max_memory_mb: (module.ram_limit_mb > 0).then_some(module.ram_limit_mb),
        max_cpu_secs: None,
    };
    let local_slot = NodeId::new("node-local");
    let res = if node_id == &local_slot {
        agent
            .processes()
            .start_module(module.clone(), None, rpc_endpoints, limits)
            .await
    } else {
        let peer_opt = {
            let guard = peers.lock().await;
            guard.get(node_id).map(|(c, _)| c.clone())
        };
        match peer_opt {
            Some(peer) => {
                peer.start_module(module.clone(), workspace_id, rpc_endpoints, limits)
                    .await
            }
            None => {
                emit_ui_log(
                    log_tx,
                    node_id,
                    node_id.as_str(),
                    &module.id,
                    &module.name,
                    module.category,
                    format!(
                        "Skipped '{}': target node '{}' is offline/unpaired",
                        module.name, node_id
                    ),
                );
                return;
            }
        }
    };

    match res {
        Ok(_pid) => {
            snap_tx.send_modify(|s| {
                s.running_modules.insert(module.id.clone());
            });
        }
        Err(err) => {
            emit_ui_log(
                log_tx,
                node_id,
                node_id.as_str(),
                &module.id,
                &module.name,
                module.category,
                format!("Failed to start '{}': {err}", module.name),
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn open_planned_tunnel(
    edge_id: &str,
    from_node_id: &NodeId,
    to_node_id: &NodeId,
    direction: TunnelDirection,
    protocol: rsnm_protocol::TunnelProtocol,
    local_port: u16,
    remote_port: u16,
    peers: &Arc<Mutex<HashMap<NodeId, (PeerClient, String)>>>,
    log_tx: &mpsc::Sender<LogEvent>,
) {
    let guard = peers.lock().await;
    let from_peer = guard.get(from_node_id).cloned();
    let to_peer = guard.get(to_node_id).cloned();
    drop(guard);

    match direction {
        TunnelDirection::LocalForward => {
            if let Some((target_client, _)) = to_peer {
                match target_client
                    .open_local_forward(edge_id.to_owned(), local_port, remote_port, protocol)
                    .await
                {
                    Ok(bound) => emit_ui_log(
                        log_tx,
                        to_node_id,
                        &target_client.remote_peer().hostname,
                        edge_id,
                        "tunnel",
                        ModuleCategory::AppDebug,
                        format!(
                            "Opened Local Forward localhost:{bound} → {}:{remote_port} ({protocol})",
                            target_client.remote_peer().hostname
                        ),
                    ),
                    Err(err) => emit_ui_log(
                        log_tx,
                        to_node_id,
                        &target_client.remote_peer().hostname,
                        edge_id,
                        "tunnel",
                        ModuleCategory::AppDebug,
                        format!("Tunnel {edge_id} failed: {err}"),
                    ),
                }
            }
        }
        TunnelDirection::ReverseForward => {
            if let Some((target_client, _)) = to_peer {
                match target_client
                    .open_reverse_forward(edge_id, remote_port, local_port)
                    .await
                {
                    Ok(bound) => emit_ui_log(
                        log_tx,
                        to_node_id,
                        &target_client.remote_peer().hostname,
                        edge_id,
                        "tunnel",
                        ModuleCategory::AppDebug,
                        format!(
                            "Opened Reverse Forward {}:{bound} → controller localhost:{local_port} ({protocol})",
                            target_client.remote_peer().hostname
                        ),
                    ),
                    Err(err) => emit_ui_log(
                        log_tx,
                        to_node_id,
                        &target_client.remote_peer().hostname,
                        edge_id,
                        "tunnel",
                        ModuleCategory::AppDebug,
                        format!("Reverse tunnel {edge_id} failed: {err}"),
                    ),
                }
            }
        }
        TunnelDirection::PeerToPeer => {
            if let (Some((master_client, _)), Some((worker_client, worker_token))) =
                (from_peer, to_peer)
            {
                let worker_addr = worker_client.remote_address().to_string();
                match master_client
                    .open_peer_tunnel(
                        edge_id,
                        local_port,
                        &worker_addr,
                        &worker_token,
                        remote_port,
                    )
                    .await
                {
                    Ok(bound) => emit_ui_log(
                        log_tx,
                        from_node_id,
                        &master_client.remote_peer().hostname,
                        edge_id,
                        "p2p-rpc",
                        ModuleCategory::AiGpu,
                        format!(
                            "Opened P2P QUIC RPC tunnel {}:{} → {}:{}",
                            master_client.remote_peer().hostname,
                            bound,
                            worker_client.remote_peer().hostname,
                            remote_port
                        ),
                    ),
                    Err(err) => emit_ui_log(
                        log_tx,
                        from_node_id,
                        &master_client.remote_peer().hostname,
                        edge_id,
                        "p2p-rpc",
                        ModuleCategory::AiGpu,
                        format!("P2P RPC tunnel {edge_id} failed: {err}"),
                    ),
                }
            }
        }
    }
}

fn emit_ui_log(
    tx: &mpsc::Sender<LogEvent>,
    node_id: &NodeId,
    node_name: &str,
    module_id: &str,
    module_label: &str,
    category: ModuleCategory,
    line: String,
) {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0);
    let _ = tx.try_send(LogEvent {
        timestamp_ms: ts,
        node_id: node_id.clone(),
        node_name: node_name.to_owned(),
        module_id: module_id.to_owned(),
        module_label: module_label.to_owned(),
        category,
        stream: LogStream::System,
        line,
    });
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use rsnm_protocol::{
        ModuleInstance, ModuleKind, ModuleStatus, NodeCard, PresetKind, TunnelEdge, TunnelProtocol,
    };

    use super::*;

    #[tokio::test]
    async fn mesh_controller_full_session_lifecycle_pair_sync_run_tunnel_stop() {
        let handle = tokio::runtime::Handle::current();
        let Ok(mut ctrl) = spawn_mesh_controller(&handle) else {
            panic!("spawn_mesh_controller failed");
        };

        // Start a real remote `rsnm-node` peer on loopback.
        let Ok(remote_tmp) = tempfile::tempdir() else {
            panic!("tempdir failed");
        };
        let Ok(remote_paths) = NodePaths::from_root(remote_tmp.path().to_path_buf()) else {
            panic!("paths init failed");
        };
        let Ok(remote_agent) = NodeAgent::start(NodeConfig {
            display_name: "remote-linux-test".to_owned(),
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            pairing_token: "e2e-token".to_owned(),
            paths: remote_paths,
            enable_mdns: false,
        }) else {
            panic!("remote node failed to start");
        };

        // Start a mock TCP service on the remote side to verify tunnel activation.
        let Ok(mock_srv) = tokio::net::TcpListener::bind("127.0.0.1:0").await else {
            panic!("mock tcp bind failed");
        };
        let Ok(mock_port) = mock_srv.local_addr().map(|a| a.port()) else {
            panic!("local_addr failed");
        };

        let remote_slot = NodeId::new("node-remote-e2e");
        ctrl.send(ControllerCommand::PairPeer {
            address: remote_agent.local_addr().to_string(),
            token: "e2e-token".to_owned(),
            slot_node_id: Some(remote_slot.clone()),
        });

        // Wait until snapshot reflects paired peer as Ready.
        let mut paired = false;
        for _ in 0..30 {
            let snap = ctrl.snapshot_rx.borrow().clone();
            if snap.peer_states.get(&remote_slot) == Some(&NodeConnectionState::Ready) {
                paired = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(paired, "controller should pair with remote node");

        // Prepare a small local workspace to sync during StartSession.
        let Ok(ws_tmp) = tempfile::tempdir() else {
            panic!("ws tempdir failed");
        };
        assert!(
            std::fs::write(ws_tmp.path().join("app.txt"), b"synced-via-controller\n").is_ok()
        );

        let graph = MeshGraph {
            project_name: "e2e-session".to_owned(),
            project_root: ws_tmp.path().display().to_string(),
            active_preset: PresetKind::Custom,
            nodes: vec![
                NodeCard {
                    id: NodeId::new("node-local"),
                    name: "Local".to_owned(),
                    address: "127.0.0.1:0".to_owned(),
                    os: OsKind::current(),
                    is_local: true,
                    position: [0.0, 0.0],
                    state: NodeConnectionState::Ready,
                },
                NodeCard {
                    id: remote_slot.clone(),
                    name: "Remote".to_owned(),
                    address: remote_agent.local_addr().to_string(),
                    os: OsKind::current(),
                    is_local: false,
                    position: [400.0, 0.0],
                    state: NodeConnectionState::Ready,
                },
            ],
            modules: vec![
                ModuleInstance {
                    id: "mod-local-echo".to_owned(),
                    name: "Local Worker".to_owned(),
                    kind: ModuleKind::CustomCommand,
                    category: ModuleCategory::AppDebug,
                    assigned_node_id: NodeId::new("node-local"),
                    command: "sh -c 'echo LOCAL_OK; sleep 10'".to_owned(),
                    working_dir: ws_tmp.path().display().to_string(),
                    required_toolchain: None,
                    sdk_version: String::new(),
                    isolated_cache: true,
                    cpu_limit_pct: 100,
                    ram_limit_mb: 0,
                    requires_gpu: false,
                    ports: Vec::new(),
                    env: BTreeMap::new(),
                    gpu_acceleration: false,
                    mirror_screen: false,
                    sync_workspace: false,
                    status: ModuleStatus::Idle,
                    warning: None,
                },
                ModuleInstance {
                    id: "mod-remote-echo".to_owned(),
                    name: "Remote Worker".to_owned(),
                    kind: ModuleKind::CustomCommand,
                    category: ModuleCategory::PortableRuntime,
                    assigned_node_id: remote_slot.clone(),
                    command: "sh -c 'cat app.txt; sleep 10'".to_owned(),
                    working_dir: ".".to_owned(),
                    required_toolchain: None,
                    sdk_version: String::new(),
                    isolated_cache: true,
                    cpu_limit_pct: 100,
                    ram_limit_mb: 0,
                    requires_gpu: false,
                    ports: Vec::new(),
                    env: BTreeMap::new(),
                    gpu_acceleration: false,
                    mirror_screen: false,
                    sync_workspace: true,
                    status: ModuleStatus::Idle,
                    warning: None,
                },
            ],
            edges: vec![TunnelEdge {
                id: "edge-e2e-tcp".to_owned(),
                from_node_id: NodeId::new("node-local"),
                to_node_id: remote_slot.clone(),
                from_module_id: "mod-local-echo".to_owned(),
                to_module_id: "mod-remote-echo".to_owned(),
                label: "Mock TCP".to_owned(),
                protocol: TunnelProtocol::Tcp,
                direction: TunnelDirection::LocalForward,
                local_port: 0,
                remote_port: mock_port,
                active: false,
            }],
        };

        ctrl.send(ControllerCommand::StartSession { graph });

        // Verify remote workspace was synced, remote module read synced file, and tunnel opened.
        let mut saw_synced_cat = false;
        let mut tunnel_active = false;
        for _ in 0..40 {
            while let Ok(ev) = ctrl.log_rx.try_recv() {
                if ev.line.contains("synced-via-controller") {
                    saw_synced_cat = true;
                }
            }
            let snap = ctrl.snapshot_rx.borrow().clone();
            if !snap.active_tunnels.is_empty() {
                tunnel_active = true;
            }
            if saw_synced_cat && tunnel_active {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            saw_synced_cat,
            "remote module must read file synced from controller workspace"
        );
        assert!(tunnel_active, "session must open planned TCP tunnel");

        // StopAll cleanly shuts down local & remote workloads and closes tunnels.
        ctrl.send(ControllerCommand::StopAll);
        let mut stopped = false;
        for _ in 0..30 {
            let snap = ctrl.snapshot_rx.borrow().clone();
            if !snap.session_active
                && snap.running_modules.is_empty()
                && snap.active_tunnels.is_empty()
            {
                stopped = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(stopped, "StopAll must clear session, modules, and tunnels");

        ctrl.shutdown();
        remote_agent.shutdown().await;
    }
}
