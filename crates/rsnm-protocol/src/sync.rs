//! Pure-Rust incremental BLAKE3 file-sync protocol for workspaces and same-OS SDK folders.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::ProtocolError;
use crate::toolchain::ToolchainKind;

/// Chunk size used for block-level delta transfers (256 KiB).
pub const SYNC_CHUNK_SIZE: usize = 256 * 1024;

/// Destination directory category on the receiving node.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncTarget {
    /// Project workspace synced into `~/.rsnm/workspaces/<project_id>`.
    Workspace { project_id: String },
    /// Same-OS SDK folder synced into `~/.rsnm/toolchains/<kind>/<version>`.
    Toolchain {
        kind: ToolchainKind,
        version: String,
    },
}

/// Content digest metadata for a single relative file path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileDigest {
    pub size: u64,
    pub blake3: [u8; 32],
    pub mtime_secs: i64,
    pub executable: bool,
    /// Per-chunk BLAKE3 digests for files larger than [`SYNC_CHUNK_SIZE`].
    #[serde(default)]
    pub chunk_hashes: Vec<[u8; 32]>,
}

/// Complete manifest of files inside a sync root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncManifest {
    pub target: SyncTarget,
    pub entries: BTreeMap<String, FileDigest>,
}

/// Minimal chunk transfer instruction for a single changed file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileDelta {
    pub rel_path: String,
    pub size: u64,
    pub executable: bool,
    /// Indices of 256 KiB chunks that must be sent (empty when file is 0 bytes).
    pub needed_chunks: Vec<u32>,
}

/// Computed difference between a local source manifest and a remote destination manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SyncDelta {
    pub files_to_transfer: Vec<FileDelta>,
    pub files_to_delete: Vec<String>,
}

impl SyncDelta {
    /// Returns true if no files need to be transferred or deleted.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.files_to_transfer.is_empty() && self.files_to_delete.is_empty()
    }
}

/// Wire frames exchanged on QUIC stream `0x03` (File Sync).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyncFrame {
    /// Sender announces target directory and asks receiver for its current manifest.
    RequestManifest { target: SyncTarget },
    /// Receiver replies with its existing manifest.
    Manifest(SyncManifest),
    /// Sender transfers a single chunk of a file.
    FileChunk {
        rel_path: String,
        chunk_index: u32,
        total_size: u64,
        executable: bool,
        data: Vec<u8>,
    },
    /// Sender instructs receiver to delete a stale path.
    DeletePath { rel_path: String },
    /// Sender signals end of delta batch.
    Commit {
        files_updated: u64,
        files_deleted: u64,
        bytes_sent: u64,
    },
    /// Receiver confirms commit applied atomically.
    Ack {
        files_updated: u64,
        files_deleted: u64,
    },
}

/// Validates that a relative sync path cannot escape the sync root via traversal.
pub fn validate_rel_path(rel_path: &str) -> Result<(), ProtocolError> {
    if rel_path.is_empty()
        || rel_path.starts_with('/')
        || rel_path.starts_with('\\')
        || rel_path.contains('\0')
    {
        return Err(ProtocolError::UnsafeSyncPath(rel_path.to_owned()));
    }
    for segment in rel_path.split(['/', '\\']) {
        if segment == ".." || segment.contains(':') {
            return Err(ProtocolError::UnsafeSyncPath(rel_path.to_owned()));
        }
    }
    Ok(())
}

/// Computes the minimal incremental delta required to make `remote` match `local`.
#[must_use]
pub fn compute_delta(local: &SyncManifest, remote: &SyncManifest) -> SyncDelta {
    let mut files_to_transfer = Vec::new();
    let mut files_to_delete = Vec::new();

    for (rel_path, local_digest) in &local.entries {
        match remote.entries.get(rel_path) {
            Some(remote_digest)
                if remote_digest.blake3 == local_digest.blake3
                    && remote_digest.size == local_digest.size
                    && remote_digest.executable == local_digest.executable =>
            {
                // Identical file already present on remote node.
            }
            Some(remote_digest)
                if !local_digest.chunk_hashes.is_empty()
                    && !remote_digest.chunk_hashes.is_empty() =>
            {
                let mut needed_chunks = Vec::new();
                for (idx, chunk_hash) in local_digest.chunk_hashes.iter().enumerate() {
                    let remote_matches = remote_digest
                        .chunk_hashes
                        .get(idx)
                        .is_some_and(|rh| rh == chunk_hash);
                    if !remote_matches
                        && let Ok(chunk_idx) = u32::try_from(idx)
                    {
                        needed_chunks.push(chunk_idx);
                    }
                }
                if needed_chunks.is_empty() && local_digest.size != remote_digest.size {
                    // Metadata/truncation update even if existing chunks matched.
                    needed_chunks.push(0);
                }
                files_to_transfer.push(FileDelta {
                    rel_path: rel_path.clone(),
                    size: local_digest.size,
                    executable: local_digest.executable,
                    needed_chunks,
                });
            }
            _ => {
                let total_chunks = if local_digest.size == 0 {
                    0
                } else {
                    local_digest.size.div_ceil(SYNC_CHUNK_SIZE as u64)
                };
                let needed_chunks = (0..total_chunks)
                    .filter_map(|i| u32::try_from(i).ok())
                    .collect();
                files_to_transfer.push(FileDelta {
                    rel_path: rel_path.clone(),
                    size: local_digest.size,
                    executable: local_digest.executable,
                    needed_chunks,
                });
            }
        }
    }

    for remote_path in remote.entries.keys() {
        if !local.entries.contains_key(remote_path) {
            files_to_delete.push(remote_path.clone());
        }
    }

    SyncDelta {
        files_to_transfer,
        files_to_delete,
    }
}

/// Computes a full file BLAKE3 hash and per-chunk BLAKE3 hashes for a byte slice.
#[must_use]
pub fn digest_bytes(data: &[u8], mtime_secs: i64, executable: bool) -> FileDigest {
    let full_hash = *blake3::hash(data).as_bytes();
    let chunk_hashes = if data.len() > SYNC_CHUNK_SIZE {
        data.chunks(SYNC_CHUNK_SIZE)
            .map(|chunk| *blake3::hash(chunk).as_bytes())
            .collect()
    } else {
        Vec::new()
    };

    FileDigest {
        size: data.len() as u64,
        blake3: full_hash,
        mtime_secs,
        executable,
        chunk_hashes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_transfers_only_changed_chunks_and_marks_deletions() {
        let target = SyncTarget::Workspace {
            project_id: "demo".to_owned(),
        };

        let mut big_v1 = vec![0xAAu8; SYNC_CHUNK_SIZE * 2 + 100];
        let mut big_v2 = big_v1.clone();
        // Mutate only chunk index 1.
        big_v2[SYNC_CHUNK_SIZE + 10] = 0xBB;

        let mut remote_entries = BTreeMap::new();
        remote_entries.insert("same.txt".to_owned(), digest_bytes(b"hello", 1, false));
        remote_entries.insert("stale.txt".to_owned(), digest_bytes(b"remove me", 1, false));
        remote_entries.insert("big.bin".to_owned(), digest_bytes(&big_v1, 1, false));

        let mut local_entries = BTreeMap::new();
        local_entries.insert("same.txt".to_owned(), digest_bytes(b"hello", 1, false));
        local_entries.insert("new.txt".to_owned(), digest_bytes(b"brand new", 2, true));
        local_entries.insert("big.bin".to_owned(), digest_bytes(&big_v2, 2, false));

        // Ensure big_v1 stays immutable-checked
        big_v1[0] = 0xAA;

        let delta = compute_delta(
            &SyncManifest {
                target: target.clone(),
                entries: local_entries,
            },
            &SyncManifest {
                target,
                entries: remote_entries,
            },
        );

        assert_eq!(delta.files_to_delete, vec!["stale.txt".to_owned()]);
        assert_eq!(delta.files_to_transfer.len(), 2);

        let big_delta = delta
            .files_to_transfer
            .iter()
            .find(|f| f.rel_path == "big.bin");
        assert!(big_delta.is_some());
        if let Some(d) = big_delta {
            assert_eq!(d.needed_chunks, vec![1]);
        }
    }

    #[test]
    fn rejects_path_traversal() {
        assert!(validate_rel_path("../secret").is_err());
        assert!(validate_rel_path("/etc/passwd").is_err());
        assert!(validate_rel_path("C:\\Windows\\win.ini").is_err());
        assert!(validate_rel_path("lib/main.dart").is_ok());
    }
}
