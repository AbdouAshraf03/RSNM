//! Shared protocol definitions for Resource Share Node Mesh (R.S.N.M).
//!
//! Contains Ed25519/mTLS authentication primitives, hardware & GPU telemetry models,
//! portable toolchain specs, BLAKE3 incremental sync frames, bidirectional tunnel headers,
//! MessagePack RPC framing, and the topological topology-to-execution planner.

#![forbid(unsafe_code)]

pub mod auth;
pub mod error;
pub mod graph;
pub mod rpc;
pub mod sync;
pub mod telemetry;
pub mod toolchain;
pub mod tunnel;

pub use auth::{
    NodeId, NodeIdentity, build_quic_client_tls, build_quic_server_tls, compute_pairing_proof,
    verify_pairing_proof,
};
pub use error::ProtocolError;
pub use graph::{
    ExecutionPlan, ExecutionStep, MeshGraph, ModuleCategory, ModuleInstance, ModuleKind,
    ModuleStatus, NodeCard, NodeConnectionState, PortMapping, PresetKind, TunnelEdge,
    ValidationIssue, ValidationSeverity, load_builtin_preset, plan_execution,
};
pub use rpc::{
    LogEvent, LogStream, MAX_FRAME_BYTES, PeerSummary, ResourceLimits, RpcRequest, RpcResponse,
    StreamKind, read_frame, write_frame,
};
pub use sync::{
    FileDelta, FileDigest, SYNC_CHUNK_SIZE, SyncDelta, SyncFrame, SyncManifest, SyncTarget,
    compute_delta, digest_bytes, validate_rel_path,
};
pub use telemetry::{GpuTelemetry, GpuVendor, HardwareTelemetry, InstalledToolchain, OsKind};
pub use toolchain::{
    ArchiveFormat, ProvisionProgress, ProvisionStage, ProvisionStrategy, ToolchainArchiveSpec,
    ToolchainKind, choose_provision_strategy,
};
pub use tunnel::{ActiveTunnelInfo, TunnelDirection, TunnelProtocol, TunnelStreamHeader};
