//! Bidirectional TCP port tunneling & debug bridging protocol primitives.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::auth::NodeId;

/// Direction of a tunneled TCP port across the R.S.N.M mesh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TunnelDirection {
    /// Controller binds `127.0.0.1:<local_port>` and forwards to remote node `<remote_port>`.
    #[default]
    LocalForward,
    /// Remote node binds `127.0.0.1:<remote_port>` and forwards back to controller `127.0.0.1:<local_port>`.
    ReverseForward,
    /// Source node connects peer-to-peer over QUIC to target node `<remote_port>` (e.g. llama.cpp RPC).
    PeerToPeer,
}

impl TunnelDirection {
    /// Compact arrow notation for tables and inspectors.
    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::LocalForward => "Local → Remote",
            Self::ReverseForward => "Remote → Local",
            Self::PeerToPeer => "Peer ↔ Peer",
        }
    }
}

/// Application protocol carried over a mesh tunnel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TunnelProtocol {
    Adb,
    Dap,
    VmService,
    DevTools,
    AiApi,
    LlamaRpc,
    #[default]
    Tcp,
}

impl TunnelProtocol {
    /// Concise badge label matching the Stitch design.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Adb => "ADB",
            Self::Dap => "DAP",
            Self::VmService => "VM Svc",
            Self::DevTools => "DevTools",
            Self::AiApi => "AI API",
            Self::LlamaRpc => "LLM RPC",
            Self::Tcp => "TCP",
        }
    }
}

impl fmt::Display for TunnelProtocol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Header sent at the beginning of a QUIC stream (`0x04` or `0x05`) before raw TCP piping begins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunnelStreamHeader {
    pub tunnel_id: String,
    pub target_host: String,
    pub target_port: u16,
}

/// Live runtime status for an active tunnel displayed in the bottom drawer table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveTunnelInfo {
    pub id: String,
    pub local_endpoint: String,
    pub target_node_id: NodeId,
    pub target_node_name: String,
    pub remote_port: u16,
    pub direction: TunnelDirection,
    pub protocol: TunnelProtocol,
    pub active: bool,
    pub active_connections: u32,
    pub bytes_tx: u64,
    pub bytes_rx: u64,
}
