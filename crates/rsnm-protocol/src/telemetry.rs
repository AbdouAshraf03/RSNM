//! Real-time hardware, OS, GPU, and toolchain telemetry models.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::auth::NodeId;
use crate::toolchain::ToolchainKind;

/// Operating system kind of an R.S.N.M node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OsKind {
    Windows,
    #[default]
    Linux,
    MacOs,
    Unknown,
}

impl OsKind {
    /// Returns the OS of the currently compiled target.
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "linux") {
            Self::Linux
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Unknown
        }
    }

    /// Short display label used in node badges and tables.
    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Windows => "Win",
            Self::Linux => "Linux",
            Self::MacOs => "macOS",
            Self::Unknown => "Unknown",
        }
    }
}

impl fmt::Display for OsKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.short_label())
    }
}

/// GPU vendor detected on a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    #[default]
    None,
}

/// Live GPU telemetry snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct GpuTelemetry {
    /// Human-readable GPU model (e.g. `NVIDIA GeForce RTX 4070`).
    pub name: String,
    /// Vendor classification.
    pub vendor: GpuVendor,
    /// Current GPU core utilization (0.0..=100.0).
    pub utilization_pct: f32,
    /// Used VRAM in MiB.
    pub vram_used_mb: u64,
    /// Total VRAM in MiB.
    pub vram_total_mb: u64,
    /// True if CUDA/NVML acceleration is available for AI/GPU workloads.
    pub cuda_available: bool,
}

impl GpuTelemetry {
    /// Returns true if this GPU has dedicated VRAM suitable for GPU workloads.
    #[must_use]
    pub fn is_dedicated(&self) -> bool {
        self.vram_total_mb >= 2048 || self.cuda_available
    }

    /// Compact readout matching the Stitch card telemetry strip (e.g. `4070 • 6.2G`).
    #[must_use]
    pub fn compact_label(&self) -> String {
        if self.vram_total_mb == 0 {
            return "None • 0G".to_owned();
        }
        let short_name = self
            .name
            .replace("NVIDIA GeForce ", "")
            .replace("NVIDIA ", "")
            .replace("RTX ", "")
            .replace("Intel(R) ", "")
            .replace("AMD Radeon ", "");
        let short_token = short_name
            .split_whitespace()
            .next()
            .unwrap_or("GPU");
        let used_gb = self.vram_used_mb as f64 / 1024.0;
        format!("{short_token} • {used_gb:.1}G")
    }
}

/// Summary of a portable toolchain cached in `~/.rsnm/toolchains/` on a node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledToolchain {
    pub kind: ToolchainKind,
    pub version: String,
    pub root_path: String,
    pub source: String,
    /// Total on-disk size in bytes of the cached portable toolchain directory.
    #[serde(default)]
    pub disk_size_bytes: u64,
}

/// Live hardware & mesh telemetry emitted every 2 seconds by an `rsnm-node`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HardwareTelemetry {
    pub node_id: NodeId,
    pub hostname: String,
    pub os: OsKind,
    pub os_version: String,
    pub cpu_model: String,
    pub cpu_cores: usize,
    pub cpu_usage_pct: f32,
    pub ram_used_mb: u64,
    pub ram_total_mb: u64,
    #[serde(default)]
    pub gpu: Option<GpuTelemetry>,
    /// Mesh round-trip latency in milliseconds.
    #[serde(default)]
    pub rtt_ms: f32,
    #[serde(default)]
    pub installed_toolchains: Vec<InstalledToolchain>,
    pub timestamp_ms: u64,
}

impl HardwareTelemetry {
    /// Returns true if the node has a dedicated or CUDA-capable GPU.
    #[must_use]
    pub fn has_dedicated_gpu(&self) -> bool {
        self.gpu.as_ref().is_some_and(GpuTelemetry::is_dedicated)
    }

    /// Fraction of RAM currently in use (0.0..=1.0).
    #[must_use]
    pub fn ram_ratio(&self) -> f32 {
        if self.ram_total_mb == 0 {
            0.0
        } else {
            (self.ram_used_mb as f32 / self.ram_total_mb as f32).clamp(0.0, 1.0)
        }
    }

    /// Fraction of VRAM currently in use (0.0..=1.0).
    #[must_use]
    pub fn vram_ratio(&self) -> f32 {
        let Some(gpu) = &self.gpu else {
            return 0.0;
        };
        if gpu.vram_total_mb == 0 {
            0.0
        } else {
            (gpu.vram_used_mb as f32 / gpu.vram_total_mb as f32).clamp(0.0, 1.0)
        }
    }
}
