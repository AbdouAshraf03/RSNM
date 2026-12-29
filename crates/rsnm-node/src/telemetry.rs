//! Real-time hardware and GPU telemetry collector (`sysinfo` + `nvml-wrapper` with safe fallback).

use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rsnm_protocol::{
    GpuTelemetry, GpuVendor, HardwareTelemetry, NodeId, OsKind,
};
use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::config::NodePaths;
use crate::toolchain::ToolchainManager;

/// Cached NVML initialization attempt (dynamically loads `libnvidia-ml` / `nvml.dll` at runtime).
static NVML_INSTANCE: OnceLock<Option<nvml_wrapper::Nvml>> = OnceLock::new();

fn nvml() -> Option<&'static nvml_wrapper::Nvml> {
    NVML_INSTANCE
        .get_or_init(|| nvml_wrapper::Nvml::init().ok())
        .as_ref()
}

/// Captures a single synchronous hardware & GPU telemetry snapshot.
#[must_use]
pub fn sample_hardware_once(
    sys: &mut System,
    node_id: &NodeId,
    display_name: &str,
    paths: &NodePaths,
) -> HardwareTelemetry {
    sys.refresh_cpu_usage();
    sys.refresh_memory();

    let cpu_usage_pct = sys.global_cpu_usage();
    let cpu_cores = sys.cpus().len().max(1);
    let cpu_model = sys
        .cpus()
        .first()
        .map(|c| c.brand().trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown CPU".to_owned());

    let ram_total_mb = sys.total_memory() / (1024 * 1024);
    let ram_used_mb = sys.used_memory() / (1024 * 1024);
    let hostname = if display_name.is_empty() {
        System::host_name().unwrap_or_else(|| "rsnm-node".to_owned())
    } else {
        display_name.to_owned()
    };

    let os_name = System::name().unwrap_or_else(|| OsKind::current().short_label().to_owned());
    let os_ver = System::os_version().unwrap_or_default();
    let os_version = if os_ver.is_empty() {
        os_name
    } else {
        format!("{os_name} {os_ver}")
    };

    let gpu = probe_gpu();
    let installed_toolchains = ToolchainManager::new(paths.clone()).list_installed();
    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0);

    HardwareTelemetry {
        node_id: node_id.clone(),
        hostname,
        os: OsKind::current(),
        os_version,
        cpu_model,
        cpu_cores,
        cpu_usage_pct,
        ram_used_mb,
        ram_total_mb,
        gpu,
        rtt_ms: 0.0,
        installed_toolchains,
        timestamp_ms,
    }
}

/// Spawns a background 2-second hardware telemetry sampler returning a non-blocking `watch::Receiver`.
pub fn spawn_telemetry_sampler(
    node_id: NodeId,
    display_name: String,
    paths: NodePaths,
    cancel: CancellationToken,
) -> watch::Receiver<HardwareTelemetry> {
    let mut sys = System::new_with_specifics(
        RefreshKind::nothing()
            .with_cpu(CpuRefreshKind::everything())
            .with_memory(MemoryRefreshKind::everything()),
    );
    let initial = sample_hardware_once(&mut sys, &node_id, &display_name, &paths);
    let (tx, rx) = watch::channel(initial);

    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(2));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                () = cancel.cancelled() => break,
                _ = interval.tick() => {
                    let snapshot = sample_hardware_once(&mut sys, &node_id, &display_name, &paths);
                    if tx.send(snapshot).is_err() {
                        break;
                    }
                }
            }
        }
    });

    rx
}

/// Queries NVIDIA GPUs via NVML with graceful fallback to OS-level detection or `None`.
#[must_use]
pub fn probe_gpu() -> Option<GpuTelemetry> {
    if let Some(nvml) = nvml()
        && let Ok(device) = nvml.device_by_index(0)
    {
        let name = device
            .name()
            .unwrap_or_else(|_| "NVIDIA GPU".to_owned());
        let utilization_pct = device
            .utilization_rates()
            .map(|u| u.gpu as f32)
            .unwrap_or(0.0);
        let (vram_used_mb, vram_total_mb) = device
            .memory_info()
            .map(|m| (m.used / (1024 * 1024), m.total / (1024 * 1024)))
            .unwrap_or((0, 0));

        return Some(GpuTelemetry {
            name,
            vendor: GpuVendor::Nvidia,
            utilization_pct,
            vram_used_mb,
            vram_total_mb,
            cuda_available: true,
        });
    }

    probe_os_fallback_gpu()
}

#[cfg(target_os = "linux")]
fn probe_os_fallback_gpu() -> Option<GpuTelemetry> {
    // Lightweight sysfs check for AMD/Intel DRM GPUs without spawning subprocesses.
    let drm = std::path::Path::new("/sys/class/drm");
    let entries = std::fs::read_dir(drm).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if !name_str.starts_with("card") || name_str.contains('-') {
            continue;
        }
        let dev_dir = entry.path().join("device");
        let vendor_hex = std::fs::read_to_string(dev_dir.join("vendor"))
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        let (vendor, label) = match vendor_hex.as_str() {
            "0x1002" => (GpuVendor::Amd, "AMD Radeon GPU".to_owned()),
            "0x8086" => (GpuVendor::Intel, "Intel Integrated GPU".to_owned()),
            "0x10de" => (GpuVendor::Nvidia, "NVIDIA GPU (No NVML)".to_owned()),
            _ => continue,
        };
        let vram_total_mb = std::fs::read_to_string(dev_dir.join("mem_info_vram_total"))
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .map(|b| b / (1024 * 1024))
            .unwrap_or(0);
        let vram_used_mb = std::fs::read_to_string(dev_dir.join("mem_info_vram_used"))
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .map(|b| b / (1024 * 1024))
            .unwrap_or(0);
        let utilization_pct = std::fs::read_to_string(dev_dir.join("gpu_busy_percent"))
            .ok()
            .and_then(|s| s.trim().parse::<f32>().ok())
            .unwrap_or(0.0);

        return Some(GpuTelemetry {
            name: label,
            vendor,
            utilization_pct,
            vram_used_mb,
            vram_total_mb,
            cuda_available: false,
        });
    }
    None
}

#[cfg(not(target_os = "linux"))]
fn probe_os_fallback_gpu() -> Option<GpuTelemetry> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_hardware_returns_valid_metrics_without_panicking() {
        let Ok(tmp) = tempfile::tempdir() else {
            panic!("tempdir should succeed");
        };
        let Ok(paths) = NodePaths::from_root(tmp.path().to_path_buf()) else {
            panic!("paths should initialize");
        };
        let mut sys = System::new_all();
        let snap = sample_hardware_once(&mut sys, &NodeId::new("test-node"), "test-host", &paths);
        assert!(snap.cpu_cores >= 1);
        assert!(snap.ram_total_mb > 0);
        assert_eq!(snap.hostname, "test-host");
    }
}
