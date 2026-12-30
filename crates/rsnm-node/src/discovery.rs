//! Zero-config automatic LAN peer discovery via pure-Rust `mdns-sd`.

use std::collections::HashMap;
use std::net::SocketAddr;

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use rsnm_protocol::{NodeId, OsKind};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

/// mDNS service type advertised by every R.S.N.M node on the LAN.
pub const MDNS_SERVICE_TYPE: &str = "_rsnm._udp.local.";

/// Peer discovered automatically over LAN mDNS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredPeer {
    pub node_id: NodeId,
    pub hostname: String,
    pub address: SocketAddr,
    pub os: OsKind,
    pub gpu_label: String,
}

/// Handle to the running mDNS announcer & browser.
pub struct MdnsDiscovery {
    daemon: Option<ServiceDaemon>,
    peers_rx: watch::Receiver<Vec<DiscoveredPeer>>,
    cancel: CancellationToken,
}

impl std::fmt::Debug for MdnsDiscovery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MdnsDiscovery")
            .field("active", &self.daemon.is_some())
            .finish()
    }
}

impl MdnsDiscovery {
    /// Starts advertising this node over mDNS and browsing for LAN peers.
    ///
    /// Degrades gracefully to an empty peer list if multicast sockets are restricted.
    #[must_use]
    pub fn start(
        self_node_id: NodeId,
        hostname: &str,
        quic_port: u16,
        gpu_label: &str,
        cancel: CancellationToken,
    ) -> Self {
        let (tx, rx) = watch::channel(Vec::new());

        let Ok(daemon) = ServiceDaemon::new() else {
            tracing::warn!("mdns-sd daemon unavailable; falling back to manual IP pairing");
            return Self {
                daemon: None,
                peers_rx: rx,
                cancel,
            };
        };

        let instance_name = format!("rsnm-{}", &self_node_id.as_str()[..8.min(self_node_id.as_str().len())]);
        let host_fqdn = format!("{hostname}.local.");
        let properties = [
            ("id", self_node_id.as_str()),
            ("host", hostname),
            ("os", OsKind::current().short_label()),
            ("gpu", gpu_label),
        ];

        if let Ok(info) = ServiceInfo::new(
            MDNS_SERVICE_TYPE,
            &instance_name,
            &host_fqdn,
            "",
            quic_port,
            &properties[..],
        ) {
            let info = info.enable_addr_auto();
            if let Err(err) = daemon.register(info) {
                tracing::warn!(error = %err, "failed to register mDNS service");
            }
        }

        if let Ok(receiver) = daemon.browse(MDNS_SERVICE_TYPE) {
            let cancel_thread = cancel.clone();
            let _ = std::thread::Builder::new()
                .name("rsnm-mdns".to_owned())
                .spawn(move || {
                    let mut map: HashMap<String, DiscoveredPeer> = HashMap::new();
                    while !cancel_thread.is_cancelled() {
                    match receiver.recv_timeout(std::time::Duration::from_millis(500)) {
                        Ok(ServiceEvent::ServiceResolved(info)) => {
                            let props = info.get_properties();
                            let peer_id = props
                                .get_property_val_str("id")
                                .map(NodeId::new)
                                .unwrap_or_else(|| NodeId::new(info.get_fullname()));
                            if peer_id == self_node_id {
                                continue;
                            }
                            let Some(ip) = info
                                .get_addresses()
                                .iter()
                                .find(|ip| ip.is_ipv4())
                                .or_else(|| info.get_addresses().iter().next())
                            else {
                                continue;
                            };
                            let peer_host = props
                                .get_property_val_str("host")
                                .unwrap_or_else(|| info.get_hostname().trim_end_matches('.'))
                                .to_owned();
                            let os = match props.get_property_val_str("os").unwrap_or_default() {
                                "Win" => OsKind::Windows,
                                "Linux" => OsKind::Linux,
                                "macOS" => OsKind::MacOs,
                                "Android" => OsKind::Android,
                                _ => OsKind::Unknown,
                            };
                            let gpu_label = props
                                .get_property_val_str("gpu")
                                .unwrap_or("No GPU")
                                .to_owned();

                            map.insert(
                                info.get_fullname().to_owned(),
                                DiscoveredPeer {
                                    node_id: peer_id,
                                    hostname: peer_host,
                                    address: SocketAddr::new(*ip, info.get_port()),
                                    os,
                                    gpu_label,
                                },
                            );
                            let mut peers: Vec<DiscoveredPeer> = map.values().cloned().collect();
                            peers.sort_by(|a, b| a.hostname.cmp(&b.hostname));
                            let _ = tx.send(peers);
                        }
                        Ok(ServiceEvent::ServiceRemoved(_, fullname)) => {
                            if map.remove(&fullname).is_some() {
                                let mut peers: Vec<DiscoveredPeer> =
                                    map.values().cloned().collect();
                                peers.sort_by(|a, b| a.hostname.cmp(&b.hostname));
                                let _ = tx.send(peers);
                            }
                        }
                        Ok(_) => {}
                        Err(_) => {
                            // Recv timeout — loop checks cancellation token.
                        }
                    }
                }
            });
        }

        Self {
            daemon: Some(daemon),
            peers_rx: rx,
            cancel,
        }
    }

    /// Returns a non-blocking receiver for the latest LAN peer list.
    #[must_use]
    pub fn peers_receiver(&self) -> watch::Receiver<Vec<DiscoveredPeer>> {
        self.peers_rx.clone()
    }
}

impl Drop for MdnsDiscovery {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(daemon) = self.daemon.take() {
            let _ = daemon.shutdown();
        }
    }
}
