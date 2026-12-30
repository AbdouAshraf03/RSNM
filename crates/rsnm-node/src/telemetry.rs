//! Real-time hardware and GPU telemetry collector (`sysinfo` + `nvml-wrapper` with safe fallback).

#[cfg(not(target_os = "android"))]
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
#[cfg(not(target_os = "android"))]
static NVML_INSTANCE: OnceLock<Option<nvml_wrapper::Nvml>> = OnceLock::new();

#[cfg(not(target_os = "android"))]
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
    #[cfg(not(target_os = "android"))]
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

#[cfg(target_os = "windows")]
mod windows_gpu {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    use rsnm_protocol::{GpuTelemetry, GpuVendor};
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_MEMORY_SEGMENT_GROUP_LOCAL,
        DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter1, IDXGIAdapter3, IDXGIFactory1,
    };
    use windows::Win32::System::Performance::{
        PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE,
        PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData,
        PdhGetFormattedCounterArrayW, PdhOpenQueryW,
    };
    use windows::core::{Interface, PCWSTR, w};

    struct PdhGpuCounters {
        query: isize,
        engine_counter: isize,
        vram_counter: isize,
        primed: bool,
    }

    impl Drop for PdhGpuCounters {
        fn drop(&mut self) {
            if self.query != 0 {
                // SAFETY: `self.query` is a valid PDH query handle owned exclusively by this struct.
                #[expect(unsafe_code, reason = "Closing PDH query requires Win32 FFI call")]
                unsafe {
                    let _ = PdhCloseQuery(self.query);
                }
                self.query = 0;
            }
        }
    }

    impl PdhGpuCounters {
        fn init() -> Option<Self> {
            let mut query: isize = 0;
            // SAFETY: Opening a live PDH query with null data source initializes `query`.
            #[expect(unsafe_code, reason = "PdhOpenQueryW requires Win32 FFI call")]
            let rc = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &raw mut query) };
            if rc != 0 || query == 0 {
                return None;
            }

            let mut engine_counter: isize = 0;
            let mut vram_counter: isize = 0;
            // SAFETY: Adding English wildcard GPU counters to our valid PDH query handle.
            #[expect(unsafe_code, reason = "PdhAddEnglishCounterW requires Win32 FFI call")]
            unsafe {
                let _ = PdhAddEnglishCounterW(
                    query,
                    w!("\\GPU Engine(*)\\Utilization Percentage"),
                    0,
                    &raw mut engine_counter,
                );
                let _ = PdhAddEnglishCounterW(
                    query,
                    w!("\\GPU Adapter Memory(*)\\Dedicated Usage"),
                    0,
                    &raw mut vram_counter,
                );
                // Prime rate counters so the next tick produces valid utilization samples.
                let _ = PdhCollectQueryData(query);
            }

            Some(Self {
                query,
                engine_counter,
                vram_counter,
                primed: true,
            })
        }

        /// Samples system-wide GPU utilization (%) and dedicated VRAM used (MiB) for `luid_tag`.
        fn sample(&mut self, luid_tag: &str) -> (f32, Option<u64>) {
            // SAFETY: Collecting data on our open PDH query handle.
            #[expect(unsafe_code, reason = "PdhCollectQueryData requires Win32 FFI call")]
            let rc = unsafe { PdhCollectQueryData(self.query) };
            if rc != 0 {
                return (0.0, None);
            }
            if !self.primed {
                self.primed = true;
                return (0.0, None);
            }

            let util_pct = if self.engine_counter != 0 {
                let items = read_counter_array(self.engine_counter);
                aggregate_gpu_utilization(&items, luid_tag)
            } else {
                0.0
            };

            let vram_used_mb = if self.vram_counter != 0 {
                let items = read_counter_array(self.vram_counter);
                aggregate_vram_used_mb(&items, luid_tag)
            } else {
                None
            };

            (util_pct, vram_used_mb)
        }
    }

    fn read_counter_array(counter: isize) -> Vec<(String, f64)> {
        let mut buf_size: u32 = 0;
        let mut item_count: u32 = 0;

        // SAFETY: First call queries required buffer size in bytes with `None` buffer.
        #[expect(unsafe_code, reason = "PdhGetFormattedCounterArrayW size query requires FFI")]
        let status = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_DOUBLE,
                &raw mut buf_size,
                &raw mut item_count,
                None,
            )
        };
        if status != PDH_MORE_DATA || buf_size == 0 || item_count == 0 {
            return Vec::new();
        }

        // Allocate an aligned backing buffer sized in units of `PDH_FMT_COUNTERVALUE_ITEM_W`.
        let item_size = std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        let slots = (buf_size as usize).div_ceil(item_size).max(item_count as usize);
        let mut buf: Vec<PDH_FMT_COUNTERVALUE_ITEM_W> = vec![Default::default(); slots];
        let mut actual_size = u32::try_from(slots * item_size).unwrap_or(buf_size);

        // SAFETY: `buf` is properly aligned and sized to hold at least `actual_size` bytes.
        #[expect(unsafe_code, reason = "PdhGetFormattedCounterArrayW data read requires FFI")]
        let status2 = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_DOUBLE,
                &raw mut actual_size,
                &raw mut item_count,
                Some(buf.as_mut_ptr()),
            )
        };
        if status2 != 0 {
            return Vec::new();
        }

        let count = (item_count as usize).min(buf.len());
        let mut out = Vec::with_capacity(count);
        for item in &buf[..count] {
            let cstatus = item.FmtValue.CStatus;
            if cstatus != PDH_CSTATUS_VALID_DATA && cstatus != PDH_CSTATUS_NEW_DATA {
                continue;
            }
            // SAFETY: `szName` is a NUL-terminated UTF-16 string owned by `buf` for the duration
            // of this function, and `doubleValue` is valid because we requested `PDH_FMT_DOUBLE`.
            #[expect(unsafe_code, reason = "Reading PDH counter item string and union requires unsafe")]
            let (name, val) = unsafe {
                let name = item.szName.to_string().unwrap_or_default();
                let val = item.FmtValue.Anonymous.doubleValue;
                (name, val)
            };
            if val.is_finite() && val >= 0.0 {
                out.push((name, val));
            }
        }
        out
    }

    fn aggregate_gpu_utilization(items: &[(String, f64)], luid_tag: &str) -> f32 {
        let mut by_engine: HashMap<String, f64> = HashMap::new();
        let mut matched_any_luid = false;

        for (name, val) in items {
            let lower = name.to_ascii_lowercase();
            if !lower.contains(luid_tag) {
                continue;
            }
            matched_any_luid = true;
            let eng = lower
                .split("engtype_")
                .nth(1)
                .unwrap_or("3d")
                .to_owned();
            *by_engine.entry(eng).or_insert(0.0) += *val;
        }

        // Fallback if driver instance names omit LUID formatting.
        if !matched_any_luid {
            for (name, val) in items {
                let lower = name.to_ascii_lowercase();
                let eng = lower
                    .split("engtype_")
                    .nth(1)
                    .unwrap_or("3d")
                    .to_owned();
                *by_engine.entry(eng).or_insert(0.0) += *val;
            }
        }

        let peak = by_engine.values().copied().fold(0.0_f64, f64::max);
        (peak as f32).clamp(0.0, 100.0)
    }

    fn aggregate_vram_used_mb(items: &[(String, f64)], luid_tag: &str) -> Option<u64> {
        let mut luid_bytes: f64 = 0.0;
        let mut matched_luid = false;
        let mut max_any: f64 = 0.0;

        for (name, val) in items {
            if *val > max_any {
                max_any = *val;
            }
            if name.to_ascii_lowercase().contains(luid_tag) {
                matched_luid = true;
                if *val > luid_bytes {
                    luid_bytes = *val;
                }
            }
        }

        let bytes = if matched_luid { luid_bytes } else { max_any };
        if bytes > 0.0 {
            Some((bytes as u64) / (1024 * 1024))
        } else {
            None
        }
    }

    static PDH_GPU: OnceLock<Mutex<Option<PdhGpuCounters>>> = OnceLock::new();

    /// Queries Windows GPUs (AMD RX 580/Radeon, Intel Arc/UHD, NVIDIA) natively via DXGI + PDH.
    pub fn probe_windows_gpu() -> Option<GpuTelemetry> {
        // SAFETY: `CreateDXGIFactory1` creates a COM `IDXGIFactory1` interface safely.
        #[expect(unsafe_code, reason = "DXGI factory creation requires Win32 COM FFI")]
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1().ok()? };

        let mut best: Option<(IDXGIAdapter1, String, GpuVendor, u64, String, u8)> = None;

        for index in 0..32u32 {
            // SAFETY: Enumerating DXGI adapters by index returns `DXGI_ERROR_NOT_FOUND` at end.
            #[expect(unsafe_code, reason = "DXGI adapter enumeration requires Win32 COM FFI")]
            let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
                break;
            };
            // SAFETY: `GetDesc1` reads immutable adapter metadata into a POD struct.
            #[expect(unsafe_code, reason = "DXGI GetDesc1 requires Win32 COM FFI")]
            let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
                continue;
            };

            // Skip Microsoft Basic Render Driver (software adapter).
            if (desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32)) != 0 {
                continue;
            }

            let nul_pos = desc
                .Description
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(desc.Description.len());
            let name = String::from_utf16_lossy(&desc.Description[..nul_pos])
                .trim()
                .to_owned();
            if name.is_empty() {
                continue;
            }

            let (vendor, priority) = match desc.VendorId {
                0x10DE => (GpuVendor::Nvidia, 3u8),
                0x1002 => (GpuVendor::Amd, 3u8),
                0x8086 => (GpuVendor::Intel, 1u8),
                _ => (GpuVendor::None, 0u8),
            };
            let vram_total_mb = (desc.DedicatedVideoMemory as u64) / (1024 * 1024);
            let luid_tag = format!(
                "luid_0x{:08x}_0x{:08x}",
                desc.AdapterLuid.HighPart as u32, desc.AdapterLuid.LowPart
            );

            let replace = match &best {
                None => true,
                Some((_, _, _, best_vram, _, best_prio)) => {
                    (vram_total_mb, priority) > (*best_vram, *best_prio)
                }
            };
            if replace {
                best = Some((adapter, name, vendor, vram_total_mb, luid_tag, priority));
            }
        }

        let (adapter, name, vendor, vram_total_mb, luid_tag, _) = best?;

        let (utilization_pct, pdh_vram_mb) = {
            let lock = PDH_GPU.get_or_init(|| Mutex::new(PdhGpuCounters::init()));
            match lock.lock() {
                Ok(mut guard) => guard
                    .as_mut()
                    .map_or((0.0, None), |pdh| pdh.sample(&luid_tag)),
                Err(_) => (0.0, None),
            }
        };

        // Fallback to DXGI `QueryVideoMemoryInfo` if PDH dedicated VRAM counter is unavailable.
        let vram_used_mb = pdh_vram_mb.unwrap_or_else(|| {
            if let Ok(adapter3) = adapter.cast::<IDXGIAdapter3>() {
                let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
                // SAFETY: Querying local video memory info for node 0 into a zeroed POD struct.
                #[expect(unsafe_code, reason = "DXGI QueryVideoMemoryInfo requires Win32 COM FFI")]
                let ok = unsafe {
                    adapter3.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &raw mut info)
                };
                if ok.is_ok() {
                    return info.CurrentUsage / (1024 * 1024);
                }
            }
            0
        });

        let clamped_used = if vram_total_mb > 0 {
            vram_used_mb.min(vram_total_mb)
        } else {
            vram_used_mb
        };

        Some(GpuTelemetry {
            name,
            vendor,
            utilization_pct,
            vram_used_mb: clamped_used,
            vram_total_mb,
            cuda_available: vendor == GpuVendor::Nvidia,
        })
    }
}

#[cfg(target_os = "windows")]
fn probe_os_fallback_gpu() -> Option<GpuTelemetry> {
    windows_gpu::probe_windows_gpu()
}

#[cfg(target_os = "android")]
fn probe_os_fallback_gpu() -> Option<GpuTelemetry> {
    // Best-effort read of Qualcomm Adreno sysfs (permitted on some Android builds).
    if let Ok(model) = std::fs::read_to_string("/sys/class/kgsl/kgsl-3d0/gpu_model") {
        let name = model.trim().to_owned();
        if !name.is_empty() {
            return Some(GpuTelemetry {
                name,
                vendor: GpuVendor::None,
                utilization_pct: 0.0,
                vram_used_mb: 0,
                vram_total_mb: 0,
                cuda_available: false,
            });
        }
    }
    None
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "android")))]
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
