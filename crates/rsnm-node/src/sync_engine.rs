//! Pure-Rust incremental file sync engine (`notify` + `ignore` + `blake3`).
//!
//! Synchronizes project workspaces (`~/.rsnm/workspaces/<project_id>`) and same-OS portable
//! SDK directories (`~/.rsnm/toolchains/<kind>/<version>`) over QUIC stream `0x03`, sending
//! only changed 256 KiB BLAKE3 blocks and deletions.

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use ignore::WalkBuilder;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use rsnm_protocol::{
    FileDigest, SYNC_CHUNK_SIZE, SyncFrame, SyncManifest, SyncTarget, compute_delta, digest_bytes,
    read_frame, validate_rel_path, write_frame,
};
use tokio::io::{AsyncRead, AsyncSeekExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::config::NodePaths;

/// Directories always skipped during workspace sync for speed and hygiene.
const DEFAULT_IGNORED_DIRS: &[&str] = &[
    ".git",
    "target",
    "build",
    "node_modules",
    ".dart_tool",
    ".gradle",
    "__pycache__",
];

/// Summary statistics for a completed incremental sync pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SyncStats {
    pub files_updated: u64,
    pub files_deleted: u64,
    pub bytes_sent: u64,
}

/// Scans `root` respecting `.gitignore` (for workspaces) and computes BLAKE3 file/chunk digests.
pub fn scan_directory(root: &Path, target: SyncTarget) -> Result<SyncManifest> {
    let mut entries = BTreeMap::new();
    if !root.exists() {
        return Ok(SyncManifest { target, entries });
    }

    let respect_gitignore = matches!(target, SyncTarget::Workspace { .. });
    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(false)
        .git_ignore(respect_gitignore)
        .git_global(false)
        .git_exclude(respect_gitignore)
        .filter_entry(move |entry| {
            let name = entry.file_name().to_string_lossy();
            if entry.file_type().is_some_and(|ft| ft.is_dir()) {
                if respect_gitignore {
                    return !DEFAULT_IGNORED_DIRS.contains(&name.as_ref());
                }
                return name != ".git";
            }
            true
        });

    for entry in builder.build().flatten() {
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        let path = entry.path();
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if validate_rel_path(&rel_str).is_err() {
            continue;
        }

        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        let mtime_secs = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .and_then(|d| i64::try_from(d.as_secs()).ok())
            .unwrap_or(0);
        let executable = is_executable(&meta);
        let digest = hash_file(path, mtime_secs, executable)?;
        entries.insert(rel_str, digest);
    }

    Ok(SyncManifest { target, entries })
}

fn hash_file(path: &Path, mtime_secs: i64, executable: bool) -> Result<FileDigest> {
    let mut file = std::fs::File::open(path)
        .with_context(|| format!("failed to open {} for hashing", path.display()))?;
    let size = file.metadata()?.len();

    // Small files can be hashed in one pass.
    if size <= SYNC_CHUNK_SIZE as u64 {
        let mut buf = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
        file.read_to_end(&mut buf)?;
        return Ok(digest_bytes(&buf, mtime_secs, executable));
    }

    let mut full_hasher = blake3::Hasher::new();
    let mut chunk_hashes = Vec::with_capacity(
        usize::try_from(size.div_ceil(SYNC_CHUNK_SIZE as u64)).unwrap_or(1),
    );
    let mut buf = vec![0u8; SYNC_CHUNK_SIZE];

    loop {
        let n = read_full_chunk(&mut file, &mut buf)?;
        if n == 0 {
            break;
        }
        let slice = &buf[..n];
        full_hasher.update(slice);
        chunk_hashes.push(*blake3::hash(slice).as_bytes());
    }

    Ok(FileDigest {
        size,
        blake3: *full_hasher.finalize().as_bytes(),
        mtime_secs,
        executable,
        chunk_hashes,
    })
}

fn read_full_chunk(file: &mut std::fs::File, buf: &mut [u8]) -> Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        let n = file.read(&mut buf[filled..])?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    Ok(filled)
}

#[cfg(unix)]
fn is_executable(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    (meta.permissions().mode() & 0o111) != 0
}

#[cfg(not(unix))]
fn is_executable(_meta: &std::fs::Metadata) -> bool {
    false
}

/// Resolves the target destination directory inside `~/.rsnm/` for a [`SyncTarget`].
#[must_use]
pub fn resolve_sync_destination(paths: &NodePaths, target: &SyncTarget) -> PathBuf {
    match target {
        SyncTarget::Workspace { project_id } => paths.workspace_dir(project_id),
        SyncTarget::Toolchain { kind, version } => paths.toolchain_dir(kind.slug(), version),
    }
}

/// Runs the sender side of an incremental BLAKE3 delta sync over an already-tagged QUIC stream.
pub async fn send_incremental_sync<W, R>(
    send: &mut W,
    recv: &mut R,
    local_root: &Path,
    target: SyncTarget,
) -> Result<SyncStats>
where
    W: AsyncWrite + Unpin,
    R: AsyncRead + Unpin,
{
    let root_owned = local_root.to_path_buf();
    let target_clone = target.clone();
    let local_manifest = tokio::task::spawn_blocking(move || scan_directory(&root_owned, target_clone))
        .await
        .context("sync scanner task panicked")??;

    write_frame(send, &SyncFrame::RequestManifest { target }).await?;
    let remote_manifest = match read_frame::<_, SyncFrame>(recv).await? {
        SyncFrame::Manifest(m) => m,
        other => bail!("expected Manifest from sync receiver, got {other:?}"),
    };

    let delta = compute_delta(&local_manifest, &remote_manifest);
    let mut bytes_sent: u64 = 0;
    let files_updated = delta.files_to_transfer.len() as u64;
    let files_deleted = delta.files_to_delete.len() as u64;

    for file_delta in &delta.files_to_transfer {
        let full_path = local_root.join(&file_delta.rel_path);
        if file_delta.needed_chunks.is_empty() {
            // Empty (0-byte) file creation/update.
            write_frame(
                send,
                &SyncFrame::FileChunk {
                    rel_path: file_delta.rel_path.clone(),
                    chunk_index: 0,
                    total_size: 0,
                    executable: file_delta.executable,
                    data: Vec::new(),
                },
            )
            .await?;
            continue;
        }

        let mut file = std::fs::File::open(&full_path)
            .with_context(|| format!("failed to open {} for chunk send", full_path.display()))?;
        let mut buf = vec![0u8; SYNC_CHUNK_SIZE];

        for &chunk_idx in &file_delta.needed_chunks {
            let offset = u64::from(chunk_idx).saturating_mul(SYNC_CHUNK_SIZE as u64);
            file.seek(SeekFrom::Start(offset))?;
            let n = read_full_chunk(&mut file, &mut buf)?;
            bytes_sent = bytes_sent.saturating_add(n as u64);

            write_frame(
                send,
                &SyncFrame::FileChunk {
                    rel_path: file_delta.rel_path.clone(),
                    chunk_index: chunk_idx,
                    total_size: file_delta.size,
                    executable: file_delta.executable,
                    data: buf[..n].to_vec(),
                },
            )
            .await?;
        }
    }

    for del_path in &delta.files_to_delete {
        write_frame(
            send,
            &SyncFrame::DeletePath {
                rel_path: del_path.clone(),
            },
        )
        .await?;
    }

    write_frame(
        send,
        &SyncFrame::Commit {
            files_updated,
            files_deleted,
            bytes_sent,
        },
    )
    .await?;

    match read_frame::<_, SyncFrame>(recv).await? {
        SyncFrame::Ack { .. } => Ok(SyncStats {
            files_updated,
            files_deleted,
            bytes_sent,
        }),
        other => bail!("expected Ack from sync receiver, got {other:?}"),
    }
}

/// Runs the receiver side of an incremental BLAKE3 delta sync on a remote `rsnm-node`.
pub async fn handle_sync_stream<W, R>(
    send: &mut W,
    recv: &mut R,
    paths: &NodePaths,
) -> Result<SyncStats>
where
    W: AsyncWrite + Unpin,
    R: AsyncRead + Unpin,
{
    let target = match read_frame::<_, SyncFrame>(recv).await? {
        SyncFrame::RequestManifest { target } => target,
        other => bail!("expected RequestManifest on sync stream, got {other:?}"),
    };

    let dest_root = resolve_sync_destination(paths, &target);
    tokio::fs::create_dir_all(&dest_root).await?;

    let dest_clone = dest_root.clone();
    let target_clone = target.clone();
    let manifest = tokio::task::spawn_blocking(move || scan_directory(&dest_clone, target_clone))
        .await
        .context("remote manifest scan panicked")??;

    write_frame(send, &SyncFrame::Manifest(manifest)).await?;

    loop {
        match read_frame::<_, SyncFrame>(recv).await? {
            SyncFrame::FileChunk {
                rel_path,
                chunk_index,
                total_size,
                executable,
                data,
            } => {
                validate_rel_path(&rel_path)?;
                let out_path = dest_root.join(&rel_path);
                if let Some(parent) = out_path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }

                let mut file = tokio::fs::OpenOptions::new()
                    .create(true)
                    .write(true)
                    .read(true)
                    .truncate(false)
                    .open(&out_path)
                    .await
                    .with_context(|| format!("failed to open {} for write", out_path.display()))?;

                let offset = u64::from(chunk_index).saturating_mul(SYNC_CHUNK_SIZE as u64);
                file.seek(SeekFrom::Start(offset)).await?;
                file.write_all(&data).await?;
                file.set_len(total_size).await?;
                file.flush().await?;
                drop(file);

                #[cfg(unix)]
                if executable {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = tokio::fs::set_permissions(
                        &out_path,
                        std::fs::Permissions::from_mode(0o755),
                    )
                    .await;
                }
                #[cfg(not(unix))]
                let _ = executable;
            }
            SyncFrame::DeletePath { rel_path } => {
                validate_rel_path(&rel_path)?;
                let target_path = dest_root.join(&rel_path);
                if target_path.is_file() {
                    let _ = tokio::fs::remove_file(&target_path).await;
                }
            }
            SyncFrame::Commit {
                files_updated,
                files_deleted,
                bytes_sent,
            } => {
                write_frame(
                    send,
                    &SyncFrame::Ack {
                        files_updated,
                        files_deleted,
                    },
                )
                .await?;
                return Ok(SyncStats {
                    files_updated,
                    files_deleted,
                    bytes_sent,
                });
            }
            other => bail!("unexpected frame on sync stream: {other:?}"),
        }
    }
}

/// Spawns a debounced `notify` file watcher that fires on local workspace changes.
pub fn spawn_workspace_watcher(
    root: &Path,
    cancel: CancellationToken,
) -> Result<mpsc::Receiver<()>> {
    let (raw_tx, mut raw_rx) = mpsc::channel::<()>(32);
    let (debounced_tx, debounced_rx) = mpsc::channel::<()>(8);
    let root_owned = root.to_path_buf();

    let mut watcher: RecommendedWatcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
        if let Ok(ev) = res {
            // Only react to create/modify/remove events, never read/open access events.
            if matches!(ev.kind, notify::EventKind::Access(_) | notify::EventKind::Other)
                || ev.paths.is_empty()
            {
                return;
            }
            let ignored = ev.paths.iter().all(|p| {
                let rel = p.strip_prefix(&root_owned).unwrap_or(p.as_path());
                rel.components().any(|c| {
                    let s = c.as_os_str().to_string_lossy();
                    DEFAULT_IGNORED_DIRS.contains(&s.as_ref())
                })
            });
            if !ignored {
                let _ = raw_tx.try_send(());
            }
        }
    })
    .context("failed to initialize OS file watcher")?;

    watcher
        .watch(root, RecursiveMode::Recursive)
        .with_context(|| format!("failed to watch {}", root.display()))?;

    tokio::spawn(async move {
        let _keep_watcher_alive = watcher;
        loop {
            tokio::select! {
                () = cancel.cancelled() => break,
                maybe = raw_rx.recv() => {
                    if maybe.is_none() {
                        break;
                    }
                    // Debounce rapid bursts of saves (150ms).
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    while raw_rx.try_recv().is_ok() {}
                    let _ = debounced_tx.try_send(());
                }
            }
        }
    });

    Ok(debounced_rx)
}
