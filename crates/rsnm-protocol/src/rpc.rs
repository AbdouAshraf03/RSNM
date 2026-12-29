//! Multiplexed QUIC stream framing and MessagePack RPC messages.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::auth::NodeId;
use crate::error::ProtocolError;
use crate::graph::{ModuleCategory, ModuleInstance};
use crate::telemetry::{HardwareTelemetry, InstalledToolchain, OsKind};
use crate::toolchain::{ProvisionProgress, ToolchainKind};

/// Maximum control/sync frame payload size (32 MiB) to protect against malformed frames.
pub const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;

/// Single-byte discriminator written at the start of every QUIC bidirectional stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum StreamKind {
    ControlRpc = 0x01,
    LogStream = 0x02,
    FileSync = 0x03,
    ForwardTunnel = 0x04,
    ReverseTunnel = 0x05,
}

impl TryFrom<u8> for StreamKind {
    type Error = ProtocolError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0x01 => Ok(Self::ControlRpc),
            0x02 => Ok(Self::LogStream),
            0x03 => Ok(Self::FileSync),
            0x04 => Ok(Self::ForwardTunnel),
            0x05 => Ok(Self::ReverseTunnel),
            other => Err(ProtocolError::UnknownStreamKind(other)),
        }
    }
}

/// Optional OS-level resource limits enforced on spawned workloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ResourceLimits {
    /// Optional memory cap in MiB (Win32 Job Object memory limit / Linux `RLIMIT_AS`).
    pub max_memory_mb: Option<u64>,
    /// Optional CPU time cap in seconds (Linux `RLIMIT_CPU`).
    pub max_cpu_secs: Option<u64>,
}

/// Compact peer identity exchanged during authentication.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerSummary {
    pub node_id: NodeId,
    pub hostname: String,
    pub os: OsKind,
    pub quic_port: u16,
}

/// Source stream for a real-time log event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogStream {
    Stdout,
    Stderr,
    System,
}

/// Color-tagged real-time log line streamed from a node to the GUI Logs drawer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEvent {
    pub timestamp_ms: u64,
    pub node_id: NodeId,
    pub node_name: String,
    pub module_id: String,
    pub module_label: String,
    pub category: ModuleCategory,
    pub stream: LogStream,
    pub line: String,
}

/// Control-plane RPC request sent over QUIC stream `0x01`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RpcRequest {
    /// Authenticates the peer using its Ed25519 public key and BLAKE3 pairing-token proof.
    Authenticate {
        node_id: NodeId,
        public_key: [u8; 32],
        pairing_proof: [u8; 32],
        peer: PeerSummary,
    },
    /// Lightweight latency probe.
    Ping { sent_at_ms: u64 },
    /// Requests the node's latest hardware, GPU, and toolchain snapshot.
    GetTelemetry,
    /// Lists portable toolchains currently installed in `~/.rsnm/toolchains/`.
    ListToolchains,
    /// Ensures a portable toolchain is available (using cache or downloading for target OS).
    EnsureToolchain {
        kind: ToolchainKind,
        version: String,
    },
    /// Clears cached files for a portable toolchain (or all caches if `kind` is `None`).
    ClearCache {
        kind: Option<ToolchainKind>,
    },
    /// Launches an isolated workload inside the Strict Portable Env Sandbox.
    StartModule {
        module: Box<ModuleInstance>,
        workspace_id: Option<String>,
        rpc_endpoints: Vec<String>,
        limits: ResourceLimits,
    },
    /// Cleanly terminates a running workload (Job Object / process group teardown).
    StopModule { module_id: String },
    /// Stops and relaunches a module.
    RestartModule { module_id: String },
    /// Terminates every running workload on this node.
    StopAllModules,
    /// Opens a Reverse Forward listener on the remote node forwarding back to the controller.
    OpenReverseTunnel {
        tunnel_id: String,
        remote_bind_port: u16,
        controller_target_port: u16,
    },
    /// Opens a Peer-to-Peer listener on this node forwarding over QUIC to another peer node.
    OpenPeerTunnel {
        tunnel_id: String,
        local_bind_port: u16,
        peer_addr: String,
        pairing_token: String,
        remote_port: u16,
    },
    /// Closes an active reverse or peer tunnel by ID.
    CloseTunnel { tunnel_id: String },
}

/// Control-plane RPC response returned over QUIC stream `0x01`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RpcResponse {
    Authenticated { peer: PeerSummary },
    Pong { sent_at_ms: u64, server_time_ms: u64 },
    Telemetry(Box<HardwareTelemetry>),
    Toolchains(Vec<InstalledToolchain>),
    ToolchainReady(ProvisionProgress),
    CacheCleared { freed_bytes: u64 },
    ModuleStarted { module_id: String, pid: u32 },
    ModuleStopped { module_id: String },
    AllStopped { count: usize },
    TunnelOpened { tunnel_id: String, bound_port: u16 },
    TunnelClosed { tunnel_id: String },
    Error { code: String, message: String },
}

/// Writes a length-prefixed MessagePack frame to any async writer.
pub async fn write_frame<W, T>(writer: &mut W, value: &T) -> Result<(), ProtocolError>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let bytes = rmp_serde::to_vec_named(value)?;
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(ProtocolError::FrameTooLarge {
            size: bytes.len(),
            max: MAX_FRAME_BYTES,
        });
    }
    let len = u32::try_from(bytes.len()).map_err(|_| ProtocolError::FrameTooLarge {
        size: bytes.len(),
        max: MAX_FRAME_BYTES,
    })?;
    writer.write_all(&len.to_be_bytes()).await?;
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}

/// Reads a length-prefixed MessagePack frame from any async reader.
pub async fn read_frame<R, T>(reader: &mut R) -> Result<T, ProtocolError>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > MAX_FRAME_BYTES {
        return Err(ProtocolError::FrameTooLarge {
            size: len,
            max: MAX_FRAME_BYTES,
        });
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload).await?;
    let decoded = rmp_serde::from_slice(&payload)?;
    Ok(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn messagepack_frame_roundtrips_rpc_messages() {
        let req = RpcRequest::Ping { sent_at_ms: 42_000 };
        let mut buf = Vec::new();
        let write_res = write_frame(&mut buf, &req).await;
        assert!(write_res.is_ok());

        let mut cursor = std::io::Cursor::new(buf);
        let decoded: Result<RpcRequest, ProtocolError> = read_frame(&mut cursor).await;
        assert_eq!(decoded.ok(), Some(req));
    }
}
