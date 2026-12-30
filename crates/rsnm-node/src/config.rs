//! Node configuration and `~/.rsnm/` directory layout management.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// Default UDP port for the R.S.N.M QUIC mesh transport.
pub const DEFAULT_QUIC_PORT: u16 = 47470;

/// Default development pairing token when none is specified via CLI or environment.
pub const DEFAULT_PAIRING_TOKEN: &str = "rsnm-local-mesh";

/// Persistent `~/.rsnm/` filesystem layout owned by an `rsnm-node` instance.
#[derive(Debug, Clone)]
pub struct NodePaths {
    pub root: PathBuf,
    pub identity_key: PathBuf,
    pub toolchains_dir: PathBuf,
    pub caches_dir: PathBuf,
    pub workspaces_dir: PathBuf,
    pub sandboxes_dir: PathBuf,
}

impl NodePaths {
    /// Resolves the default `~/.rsnm/` layout for the current user.
    ///
    /// Honors `RSNM_DATA_DIR` first (used on Android internal storage and custom deployments),
    /// then falls back to `~/.rsnm`, and finally `<temp_dir>/rsnm` when `HOME` is unset.
    pub fn default_home() -> Result<Self> {
        if let Some(override_dir) = std::env::var_os("RSNM_DATA_DIR")
            && !override_dir.is_empty()
        {
            return Self::from_root(PathBuf::from(override_dir));
        }
        let root = dirs::home_dir()
            .map(|h| h.join(".rsnm"))
            .unwrap_or_else(|| std::env::temp_dir().join("rsnm"));
        Self::from_root(root)
    }

    /// Creates a [`NodePaths`] layout anchored at `root` and ensures subdirectories exist.
    pub fn from_root(root: PathBuf) -> Result<Self> {
        let paths = Self {
            identity_key: root.join("identity.key"),
            toolchains_dir: root.join("toolchains"),
            caches_dir: root.join("caches"),
            workspaces_dir: root.join("workspaces"),
            sandboxes_dir: root.join("sandboxes"),
            root,
        };
        paths.ensure_dirs()?;
        Ok(paths)
    }

    /// Creates all required `~/.rsnm/` subdirectories and persistent toolchain cache folders.
    pub fn ensure_dirs(&self) -> Result<()> {
        for dir in [
            &self.root,
            &self.toolchains_dir,
            &self.caches_dir,
            &self.workspaces_dir,
            &self.sandboxes_dir,
        ] {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("failed to create directory {}", dir.display()))?;
        }

        for cache_sub in ["pub", "gradle", "cargo", "rustup", "pip", "hf", "pgdata"] {
            let sub = self.caches_dir.join(cache_sub);
            std::fs::create_dir_all(&sub)
                .with_context(|| format!("failed to create cache dir {}", sub.display()))?;
        }
        Ok(())
    }

    /// Returns the workspace sync directory `~/.rsnm/workspaces/<project_id>`.
    #[must_use]
    pub fn workspace_dir(&self, project_id: &str) -> PathBuf {
        let safe_id = sanitize_dir_segment(project_id);
        self.workspaces_dir.join(safe_id)
    }

    /// Returns the per-module sandbox directory `~/.rsnm/sandboxes/<module_id>`.
    #[must_use]
    pub fn sandbox_dir(&self, module_id: &str) -> PathBuf {
        let safe_id = sanitize_dir_segment(module_id);
        self.sandboxes_dir.join(safe_id)
    }

    /// Returns the portable toolchain directory `~/.rsnm/toolchains/<slug>/<version>`.
    #[must_use]
    pub fn toolchain_dir(&self, slug: &str, version: &str) -> PathBuf {
        self.toolchains_dir
            .join(sanitize_dir_segment(slug))
            .join(sanitize_dir_segment(version))
    }

    /// Returns the root path slice.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }
}

/// Configuration for launching a standalone or embedded [`crate::NodeAgent`].
#[derive(Debug, Clone)]
pub struct NodeConfig {
    pub display_name: String,
    pub bind_addr: SocketAddr,
    pub pairing_token: String,
    pub paths: NodePaths,
    pub enable_mdns: bool,
}

impl NodeConfig {
    /// Creates a sensible default configuration bound to `0.0.0.0:47470`.
    pub fn default_standalone() -> Result<Self> {
        let hostname = sysinfo::System::host_name().unwrap_or_else(|| "rsnm-node".to_owned());
        Ok(Self {
            display_name: hostname,
            bind_addr: SocketAddr::from(([0, 0, 0, 0], DEFAULT_QUIC_PORT)),
            pairing_token: DEFAULT_PAIRING_TOKEN.to_owned(),
            paths: NodePaths::default_home()?,
            enable_mdns: true,
        })
    }
}

fn sanitize_dir_segment(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "default".to_owned()
    } else {
        cleaned
    }
}
