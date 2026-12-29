//! Strict Portable Env Sandbox & on-demand pure-Rust toolchain manager.
//!
//! Stores portable SDKs under `~/.rsnm/toolchains/` and persistent caches under
//! `~/.rsnm/caches/`. Supports:
//! - Same-OS peer SDK syncing (`PC A -> PC B` over QUIC BLAKE3 sync)
//! - Cross-OS automatic portable download & pure-Rust extraction (`.tar.gz` / `.zip`)
//! - Strict `env_clear()` per-module sandboxing without host OS pollution.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use flate2::read::GzDecoder;
use rsnm_protocol::{
    ArchiveFormat, InstalledToolchain, OsKind, ProvisionProgress, ProvisionStage,
    ProvisionStrategy, ToolchainKind, validate_rel_path,
};
use tar::Archive;
use tokio::io::AsyncWriteExt;

use crate::config::NodePaths;

/// Detected local SDK installation on the controller machine (eligible for Same-OS peer sync).
#[derive(Debug, Clone)]
pub struct LocalSdkInfo {
    pub kind: ToolchainKind,
    pub root_dir: PathBuf,
    pub version: String,
}

/// Manages portable toolchains, pure-Rust archive extraction, and sandboxed process environments.
#[derive(Debug, Clone)]
pub struct ToolchainManager {
    paths: NodePaths,
}

impl ToolchainManager {
    /// Creates a new [`ToolchainManager`] backed by `paths`.
    #[must_use]
    pub fn new(paths: NodePaths) -> Self {
        Self { paths }
    }

    /// Lists all portable toolchains currently cached inside `~/.rsnm/toolchains/`.
    #[must_use]
    pub fn list_installed(&self) -> Vec<InstalledToolchain> {
        let mut out = Vec::new();
        for kind in ToolchainKind::ALL {
            let kind_dir = self.paths.toolchains_dir.join(kind.slug());
            let Ok(entries) = std::fs::read_dir(&kind_dir) else {
                continue;
            };
            for entry in entries.flatten() {
                if !entry.path().is_dir() {
                    continue;
                }
                let version = entry.file_name().to_string_lossy().to_string();
                if version.starts_with(".tmp-") {
                    continue;
                }
                let source = if version.starts_with("synced-") {
                    "Peer Sync".to_owned()
                } else {
                    "Portable".to_owned()
                };
                let path = entry.path();
                let disk_size_bytes = dir_size_bytes(&path);
                out.push(InstalledToolchain {
                    kind,
                    version,
                    root_path: path.display().to_string(),
                    source,
                    disk_size_bytes,
                });
            }
        }
        out
    }

    /// Clears a cached portable toolchain directory (or all toolchains if `kind` is `None`)
    /// and returns total bytes reclaimed.
    pub fn clear_cache(&self, kind: Option<ToolchainKind>) -> Result<u64> {
        let mut freed = 0u64;
        let targets: Vec<PathBuf> = match kind {
            Some(k) => vec![self.paths.toolchains_dir.join(k.slug())],
            None => ToolchainKind::ALL
                .iter()
                .map(|k| self.paths.toolchains_dir.join(k.slug()))
                .collect(),
        };
        for dir in targets {
            if dir.exists() {
                freed = freed.saturating_add(dir_size_bytes(&dir));
                std::fs::remove_dir_all(&dir)
                    .with_context(|| format!("failed to remove cached dir {}", dir.display()))?;
            }
        }
        Ok(freed)
    }

    /// Finds an already cached portable root for `kind` (matching `version` if non-empty, or any cached version).
    #[must_use]
    pub fn find_cached(&self, kind: ToolchainKind, version: &str) -> Option<PathBuf> {
        if !version.is_empty() {
            let exact = self.paths.toolchain_dir(kind.slug(), version);
            if exact.is_dir() {
                return Some(exact);
            }
            let synced = self
                .paths
                .toolchain_dir(kind.slug(), &format!("synced-{version}"));
            if synced.is_dir() {
                return Some(synced);
            }
        }

        let kind_dir = self.paths.toolchains_dir.join(kind.slug());
        let entries = std::fs::read_dir(&kind_dir).ok()?;
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if path.is_dir() && !name.starts_with(".tmp-") {
                return Some(path);
            }
        }
        None
    }

    /// Detects whether the current host already has a local SDK folder suitable for Same-OS peer syncing.
    #[must_use]
    pub fn detect_local_sdk(kind: ToolchainKind) -> Option<LocalSdkInfo> {
        // 1. Check standard SDK environment variables first.
        let env_root = match kind {
            ToolchainKind::FlutterSdk => std::env::var_os("FLUTTER_ROOT").map(PathBuf::from),
            ToolchainKind::AndroidCmdlineTools => std::env::var_os("ANDROID_HOME")
                .or_else(|| std::env::var_os("ANDROID_SDK_ROOT"))
                .map(PathBuf::from),
            ToolchainKind::RustCargo => std::env::var_os("CARGO_HOME").map(PathBuf::from),
            _ => None,
        };

        if let Some(root) = env_root
            && root.is_dir()
        {
            return Some(LocalSdkInfo {
                kind,
                root_dir: root,
                version: kind.default_version().to_owned(),
            });
        }

        // 2. Probe PATH for the primary executable and walk up from its `bin/` folder.
        let binary_name = if cfg!(windows) {
            format!("{}.exe", kind.probe_binary())
        } else {
            kind.probe_binary().to_owned()
        };

        let path_var = std::env::var_os("PATH")?;
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(&binary_name);
            if candidate.is_file() {
                let root_dir = if dir
                    .file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case("bin"))
                {
                    dir.parent().unwrap_or(&dir).to_path_buf()
                } else {
                    dir
                };
                // Avoid syncing system-wide `/usr` or `C:\Windows\System32` directories.
                if is_system_dir(&root_dir) {
                    continue;
                }
                return Some(LocalSdkInfo {
                    kind,
                    root_dir,
                    version: kind.default_version().to_owned(),
                });
            }
        }
        None
    }

    /// Ensures a portable toolchain is cached under `~/.rsnm/toolchains/`, downloading & extracting
    /// in pure Rust (`reqwest` + `rustls-tls` + `flate2`/`tar`/`zip`) when absent.
    pub async fn ensure_toolchain(
        &self,
        kind: ToolchainKind,
        version: &str,
    ) -> Result<ProvisionProgress> {
        let ver = if version.is_empty() {
            kind.default_version()
        } else {
            version
        };

        if let Some(existing) = self.find_cached(kind, ver) {
            return Ok(ProvisionProgress {
                toolchain: kind,
                strategy: ProvisionStrategy::UseCached {
                    path: existing.display().to_string(),
                },
                stage: ProvisionStage::Ready,
                bytes_transferred: 0,
                total_bytes: Some(0),
                message: format!("Using cached {} at {}", kind.display_name(), existing.display()),
            });
        }

        let target_os = OsKind::current();
        let spec = kind.archive_spec(target_os, ver).with_context(|| {
            format!(
                "no portable archive spec available for {} on {}",
                kind.display_name(),
                target_os
            )
        })?;

        let strategy = ProvisionStrategy::DownloadPortable {
            target_os,
            version: ver.to_owned(),
            url: spec.url.clone(),
        };

        let kind_dir = self.paths.toolchains_dir.join(kind.slug());
        tokio::fs::create_dir_all(&kind_dir).await?;

        let staging_dir = kind_dir.join(format!(".tmp-{ver}-staging"));
        let archive_path = kind_dir.join(format!(".tmp-{ver}.archive"));
        let final_dir = self.paths.toolchain_dir(kind.slug(), ver);

        if staging_dir.exists() {
            let _ = tokio::fs::remove_dir_all(&staging_dir).await;
        }
        tokio::fs::create_dir_all(&staging_dir).await?;

        let client = reqwest::Client::builder()
            .user_agent("rsnm-node/0.1")
            .build()
            .context("failed to build rustls http client")?;

        let mut resp = client
            .get(&spec.url)
            .send()
            .await
            .with_context(|| format!("failed to download {}", spec.url))?;

        if !resp.status().is_success() {
            bail!(
                "portable toolchain download failed with HTTP {} for {}",
                resp.status(),
                spec.url
            );
        }

        let total_bytes = resp.content_length();
        let mut out_file = tokio::fs::File::create(&archive_path)
            .await
            .with_context(|| format!("failed to create {}", archive_path.display()))?;

        let mut downloaded: u64 = 0;
        while let Some(chunk) = resp.chunk().await? {
            out_file.write_all(&chunk).await?;
            downloaded = downloaded.saturating_add(chunk.len() as u64);
        }
        out_file.flush().await?;
        drop(out_file);

        let archive_clone = archive_path.clone();
        let staging_clone = staging_dir.clone();
        let format = spec.format;
        tokio::task::spawn_blocking(move || extract_archive(&archive_clone, &staging_clone, format))
            .await
            .context("extraction task panicked")??;

        let _ = tokio::fs::remove_file(&archive_path).await;
        if final_dir.exists() {
            let _ = tokio::fs::remove_dir_all(&final_dir).await;
        }
        tokio::fs::rename(&staging_dir, &final_dir)
            .await
            .with_context(|| {
                format!(
                    "failed to move extracted toolchain to {}",
                    final_dir.display()
                )
            })?;

        Ok(ProvisionProgress {
            toolchain: kind,
            strategy,
            stage: ProvisionStage::Ready,
            bytes_transferred: downloaded,
            total_bytes,
            message: format!(
                "Provisioned {} ({ver}) to {}",
                kind.display_name(),
                final_dir.display()
            ),
        })
    }

    /// Builds the **Strict Portable Env Sandbox** environment variables for a module.
    ///
    /// Processes start from `Command::env_clear()` with only minimal OS system variables,
    /// isolated `HOME`/`USERPROFILE`/`TEMP`, prepended `~/.rsnm/toolchains/` binary directories,
    /// and persistent `~/.rsnm/caches/` directories so the host OS is never polluted.
    pub fn build_sandbox_env(
        &self,
        module_id: &str,
        required_toolchain: Option<ToolchainKind>,
        extra_env: &BTreeMap<String, String>,
    ) -> Result<BTreeMap<String, String>> {
        let sandbox_root = self.paths.sandbox_dir(module_id);
        let sandbox_home = sandbox_root.join("home");
        let sandbox_tmp = sandbox_root.join("tmp");
        std::fs::create_dir_all(&sandbox_home)?;
        std::fs::create_dir_all(&sandbox_tmp)?;

        let mut env = BTreeMap::new();

        // Minimal OS-required runtime environment (never leaking host user SDK vars).
        #[cfg(windows)]
        {
            for key in ["SystemRoot", "SYSTEMDRIVE", "COMSPEC", "PATHEXT", "WINDIR"] {
                if let Ok(val) = std::env::var(key) {
                    env.insert(key.to_owned(), val);
                }
            }
            env.insert(
                "USERPROFILE".to_owned(),
                sandbox_home.display().to_string(),
            );
            env.insert(
                "LOCALAPPDATA".to_owned(),
                sandbox_home.join("AppData").join("Local").display().to_string(),
            );
            env.insert(
                "APPDATA".to_owned(),
                sandbox_home.join("AppData").join("Roaming").display().to_string(),
            );
        }

        #[cfg(unix)]
        {
            env.insert("HOME".to_owned(), sandbox_home.display().to_string());
            env.insert("TERM".to_owned(), "xterm-256color".to_owned());
            env.insert("LANG".to_owned(), "C.UTF-8".to_owned());
            if let Ok(display) = std::env::var("DISPLAY") {
                env.insert("DISPLAY".to_owned(), display);
            }
            if let Ok(wayland) = std::env::var("WAYLAND_DISPLAY") {
                env.insert("WAYLAND_DISPLAY".to_owned(), wayland);
            }
            if let Ok(xdg_runtime) = std::env::var("XDG_RUNTIME_DIR") {
                env.insert("XDG_RUNTIME_DIR".to_owned(), xdg_runtime);
            }
        }

        env.insert("TMPDIR".to_owned(), sandbox_tmp.display().to_string());
        env.insert("TEMP".to_owned(), sandbox_tmp.display().to_string());
        env.insert("TMP".to_owned(), sandbox_tmp.display().to_string());

        // Scoped persistent caches inside `~/.rsnm/caches/`.
        env.insert(
            "PUB_CACHE".to_owned(),
            self.paths.caches_dir.join("pub").display().to_string(),
        );
        env.insert(
            "GRADLE_USER_HOME".to_owned(),
            self.paths.caches_dir.join("gradle").display().to_string(),
        );
        env.insert(
            "CARGO_HOME".to_owned(),
            self.paths.caches_dir.join("cargo").display().to_string(),
        );
        env.insert(
            "RUSTUP_HOME".to_owned(),
            self.paths.caches_dir.join("rustup").display().to_string(),
        );
        env.insert(
            "PIP_CACHE_DIR".to_owned(),
            self.paths.caches_dir.join("pip").display().to_string(),
        );
        env.insert(
            "HF_HOME".to_owned(),
            self.paths.caches_dir.join("hf").display().to_string(),
        );

        // Build clean PATH with portable toolchain bins prepended.
        let mut path_entries: Vec<PathBuf> = Vec::new();
        if let Some(kind) = required_toolchain
            && let Some(root) = self.find_cached(kind, "")
        {
            for sub in kind.bin_subdirs() {
                let candidate = if *sub == "." {
                    root.clone()
                } else {
                    root.join(sub)
                };
                if candidate.is_dir() {
                    path_entries.push(candidate);
                }
            }
            match kind {
                ToolchainKind::FlutterSdk => {
                    env.insert("FLUTTER_ROOT".to_owned(), root.display().to_string());
                }
                ToolchainKind::AndroidCmdlineTools => {
                    env.insert("ANDROID_HOME".to_owned(), root.display().to_string());
                }
                _ => {}
            }
        }

        // Minimal base OS binaries so standard tools (sh, cmd, coreutils) still resolve.
        #[cfg(unix)]
        {
            for sys_bin in ["/usr/local/bin", "/usr/bin", "/bin"] {
                path_entries.push(PathBuf::from(sys_bin));
            }
        }
        #[cfg(windows)]
        {
            if let Ok(sys_root) = std::env::var("SystemRoot") {
                path_entries.push(PathBuf::from(&sys_root).join("System32"));
                path_entries.push(PathBuf::from(sys_root));
            }
        }

        let joined_path = std::env::join_paths(&path_entries)
            .context("failed to assemble sandboxed PATH")?
            .to_string_lossy()
            .into_owned();
        env.insert("PATH".to_owned(), joined_path);
        env.insert("RSNM_SANDBOX".to_owned(), "1".to_owned());

        // User-specified per-module env overrides take final precedence.
        for (k, v) in extra_env {
            env.insert(k.clone(), v.clone());
        }

        Ok(env)
    }
}

/// Pure-Rust archive extractor supporting `.tar.gz` and `.zip` with path-traversal protection.
pub fn extract_archive(archive_path: &Path, dest_dir: &Path, format: ArchiveFormat) -> Result<()> {
    std::fs::create_dir_all(dest_dir)?;
    match format {
        ArchiveFormat::TarGz => {
            let file = File::open(archive_path)
                .with_context(|| format!("failed to open {}", archive_path.display()))?;
            let gz = GzDecoder::new(BufReader::new(file));
            let mut archive = Archive::new(gz);
            for entry in archive.entries()? {
                let mut entry = entry?;
                let rel = entry.path()?.to_string_lossy().replace('\\', "/");
                if rel.is_empty() || rel == "." {
                    continue;
                }
                validate_rel_path(&rel).context("unsafe path inside tar.gz archive")?;
                let out_path = dest_dir.join(&rel);
                if let Some(parent) = out_path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                entry.unpack(&out_path)?;
            }
        }
        ArchiveFormat::Zip => {
            let file = File::open(archive_path)
                .with_context(|| format!("failed to open {}", archive_path.display()))?;
            let mut zip = zip::ZipArchive::new(BufReader::new(file))
                .context("failed to open zip archive")?;
            for i in 0..zip.len() {
                let mut entry = zip.by_index(i)?;
                let rel = entry.name().replace('\\', "/");
                if rel.is_empty() || rel == "." {
                    continue;
                }
                validate_rel_path(&rel).context("unsafe path inside zip archive")?;
                let out_path = dest_dir.join(&rel);
                if entry.is_dir() {
                    std::fs::create_dir_all(&out_path)?;
                } else {
                    if let Some(parent) = out_path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    let mut out = File::create(&out_path)?;
                    std::io::copy(&mut entry, &mut out)?;
                    #[cfg(unix)]
                    if let Some(mode) = entry.unix_mode() {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = std::fs::set_permissions(
                            &out_path,
                            std::fs::Permissions::from_mode(mode),
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

fn is_system_dir(path: &Path) -> bool {
    let s = path.to_string_lossy().to_lowercase();
    matches!(
        s.as_str(),
        "/" | "/usr" | "/usr/local" | "/bin" | "/sbin" | "c:\\windows" | "c:\\windows\\system32"
    )
}

fn dir_size_bytes(dir: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            total = total.saturating_add(dir_size_bytes(&path));
        } else if let Ok(meta) = entry.metadata() {
            total = total.saturating_add(meta.len());
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::GzEncoder;

    use super::*;

    #[test]
    fn sandbox_env_isolates_caches_and_prepends_portable_toolchain_bin() {
        let Ok(tmp) = tempfile::tempdir() else {
            panic!("tempdir failed");
        };
        let Ok(paths) = NodePaths::from_root(tmp.path().to_path_buf()) else {
            panic!("paths init failed");
        };
        let fake_bin = paths.toolchain_dir("flutter_sdk", "3.29.2").join("flutter/bin");
        assert!(std::fs::create_dir_all(&fake_bin).is_ok());

        let mgr = ToolchainManager::new(paths.clone());
        let env = mgr.build_sandbox_env(
            "mod-flutter",
            Some(ToolchainKind::FlutterSdk),
            &BTreeMap::from([("CUSTOM_FLAG".to_owned(), "1".to_owned())]),
        );
        assert!(env.is_ok());
        if let Ok(env) = env {
            assert_eq!(env.get("RSNM_SANDBOX").map(String::as_str), Some("1"));
            assert_eq!(env.get("CUSTOM_FLAG").map(String::as_str), Some("1"));
            assert!(
                env.get("PUB_CACHE")
                    .is_some_and(|v| v.contains("caches"))
            );
            assert!(
                env.get("PATH")
                    .is_some_and(|p| p.contains(&fake_bin.display().to_string()))
            );
        }
    }

    #[test]
    fn pure_rust_extract_archive_handles_targz_and_zip() {
        let Ok(tmp) = tempfile::tempdir() else {
            panic!("tempdir failed");
        };

        // 1. Build and extract a .tar.gz archive
        let tgz_path = tmp.path().join("sdk.tar.gz");
        {
            let Ok(f) = File::create(&tgz_path) else {
                panic!("create tgz failed");
            };
            let enc = GzEncoder::new(f, Compression::default());
            let mut builder = tar::Builder::new(enc);
            let data = b"#!/bin/sh\necho flutter-ok\n";
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            assert!(builder.append_data(&mut header, "bin/flutter", &data[..]).is_ok());
            assert!(builder.finish().is_ok());
        }
        let tgz_out = tmp.path().join("out_tgz");
        assert!(extract_archive(&tgz_path, &tgz_out, ArchiveFormat::TarGz).is_ok());
        assert!(tgz_out.join("bin/flutter").is_file());

        // 2. Build and extract a .zip archive
        let zip_path = tmp.path().join("sdk.zip");
        {
            let Ok(f) = File::create(&zip_path) else {
                panic!("create zip failed");
            };
            let mut writer = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            assert!(writer.start_file("bin/llama-server", opts).is_ok());
            assert!(writer.write_all(b"binary-bytes").is_ok());
            assert!(writer.finish().is_ok());
        }
        let zip_out = tmp.path().join("out_zip");
        assert!(extract_archive(&zip_path, &zip_out, ArchiveFormat::Zip).is_ok());
        assert!(zip_out.join("bin/llama-server").is_file());
    }
}
