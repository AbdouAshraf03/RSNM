//! Protocol-level error types for R.S.N.M.

use thiserror::Error;

/// Errors returned by `rsnm-protocol` operations.
#[derive(Debug, Error)]
pub enum ProtocolError {
    /// I/O error reading or writing frames or identity files.
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),

    /// MessagePack serialization failed.
    #[error("failed to encode messagepack frame: {0}")]
    Encode(#[from] rmp_serde::encode::Error),

    /// MessagePack deserialization failed.
    #[error("failed to decode messagepack frame: {0}")]
    Decode(#[from] rmp_serde::decode::Error),

    /// Frame size exceeded the configured safety limit.
    #[error("frame size {size} exceeds maximum allowed {max}")]
    FrameTooLarge { size: usize, max: usize },

    /// Unknown stream discriminator byte on a QUIC stream.
    #[error("unknown stream kind byte: 0x{0:02x}")]
    UnknownStreamKind(u8),

    /// Ed25519 key or TLS certificate generation/verification failure.
    #[error("cryptographic auth error: {0}")]
    Crypto(String),

    /// Pairing token verification failed.
    #[error("invalid pairing token or authentication proof")]
    AuthRejected,

    /// Graph or preset parsing failure.
    #[error("failed to parse preset or topology: {0}")]
    PresetParse(String),

    /// Invalid or unsafe relative path inside a sync manifest.
    #[error("unsafe sync path rejected: {0}")]
    UnsafeSyncPath(String),

    /// Cyclic dependency detected in execution graph.
    #[error("dependency cycle detected in topology graph involving: {0}")]
    CycleDetected(String),
}
