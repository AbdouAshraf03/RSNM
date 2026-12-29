//! Portable toolchain definitions, provisioning strategies, and sandbox environment specs.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::telemetry::OsKind;

/// Supported portable SDKs and runtimes managed under `~/.rsnm/toolchains/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolchainKind {
    FlutterSdk,
    DartSdk,
    AndroidCmdlineTools,
    NodeJs,
    PythonStandalone,
    RustCargo,
    LlamaCpp,
}

impl ToolchainKind {
    /// All supported portable toolchain variants.
    pub const ALL: [Self; 7] = [
        Self::FlutterSdk,
        Self::DartSdk,
        Self::AndroidCmdlineTools,
        Self::NodeJs,
        Self::PythonStandalone,
        Self::RustCargo,
        Self::LlamaCpp,
    ];

    /// Directory slug used under `~/.rsnm/toolchains/<slug>/`.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::FlutterSdk => "flutter_sdk",
            Self::DartSdk => "dart_sdk",
            Self::AndroidCmdlineTools => "android_cmdline_tools",
            Self::NodeJs => "node_js",
            Self::PythonStandalone => "python_standalone",
            Self::RustCargo => "rust_cargo",
            Self::LlamaCpp => "llama_cpp",
        }
    }

    /// Human-readable display name.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::FlutterSdk => "Flutter SDK",
            Self::DartSdk => "Dart SDK",
            Self::AndroidCmdlineTools => "Android Cmdline Tools",
            Self::NodeJs => "Node.js",
            Self::PythonStandalone => "Python Standalone",
            Self::RustCargo => "Rust / Cargo",
            Self::LlamaCpp => "llama.cpp Binaries",
        }
    }

    /// Primary executable name (without `.exe` suffix) used to locate a local SDK.
    #[must_use]
    pub const fn probe_binary(self) -> &'static str {
        match self {
            Self::FlutterSdk => "flutter",
            Self::DartSdk => "dart",
            Self::AndroidCmdlineTools => "sdkmanager",
            Self::NodeJs => "node",
            Self::PythonStandalone => "python3",
            Self::RustCargo => "cargo",
            Self::LlamaCpp => "llama-server",
        }
    }

    /// Default portable version pinned when auto-downloading for a mismatched OS.
    #[must_use]
    pub const fn default_version(self) -> &'static str {
        match self {
            Self::FlutterSdk => "3.29.2",
            Self::DartSdk => "3.7.2",
            Self::AndroidCmdlineTools => "11076708",
            Self::NodeJs => "22.14.0",
            Self::PythonStandalone => "3.12.9",
            Self::RustCargo => "1.86.0",
            Self::LlamaCpp => "b4950",
        }
    }

    /// Relative binary subdirectories inside an extracted toolchain root.
    #[must_use]
    pub const fn bin_subdirs(self) -> &'static [&'static str] {
        match self {
            Self::FlutterSdk => &["flutter/bin", "bin"],
            Self::DartSdk => &["dart-sdk/bin", "bin"],
            Self::AndroidCmdlineTools => &["cmdline-tools/bin", "bin"],
            Self::NodeJs => &["bin", "."],
            Self::PythonStandalone => &["python/bin", "bin", "."],
            Self::RustCargo => &["bin", "cargo/bin"],
            Self::LlamaCpp => &[".", "build/bin", "bin"],
        }
    }

    /// Resolves the official portable `.tar.gz` or `.zip` archive download URL for `(self, os, version)`.
    #[must_use]
    pub fn archive_spec(self, target_os: OsKind, version: &str) -> Option<ToolchainArchiveSpec> {
        let ver = if version.is_empty() {
            self.default_version()
        } else {
            version
        };

        match (self, target_os) {
            (Self::FlutterSdk, OsKind::Windows) => Some(ToolchainArchiveSpec {
                url: format!(
                    "https://storage.googleapis.com/flutter_infra_release/releases/stable/windows/flutter_windows_{ver}-stable.zip"
                ),
                format: ArchiveFormat::Zip,
            }),
            (Self::FlutterSdk, OsKind::Linux) => Some(ToolchainArchiveSpec {
                url: format!(
                    "https://storage.googleapis.com/flutter_infra_release/releases/stable/linux/flutter_linux_{ver}-stable.tar.xz"
                ),
                format: ArchiveFormat::TarGz,
            }),
            (Self::DartSdk, OsKind::Windows) => Some(ToolchainArchiveSpec {
                url: format!(
                    "https://storage.googleapis.com/dart-archive/channels/stable/release/{ver}/sdk/dartsdk-windows-x64-release.zip"
                ),
                format: ArchiveFormat::Zip,
            }),
            (Self::DartSdk, OsKind::Linux) => Some(ToolchainArchiveSpec {
                url: format!(
                    "https://storage.googleapis.com/dart-archive/channels/stable/release/{ver}/sdk/dartsdk-linux-x64-release.zip"
                ),
                format: ArchiveFormat::Zip,
            }),
            (Self::AndroidCmdlineTools, OsKind::Windows) => Some(ToolchainArchiveSpec {
                url: format!(
                    "https://dl.google.com/android/repository/commandlinetools-win-{ver}_latest.zip"
                ),
                format: ArchiveFormat::Zip,
            }),
            (Self::AndroidCmdlineTools, OsKind::Linux) => Some(ToolchainArchiveSpec {
                url: format!(
                    "https://dl.google.com/android/repository/commandlinetools-linux-{ver}_latest.zip"
                ),
                format: ArchiveFormat::Zip,
            }),
            (Self::NodeJs, OsKind::Windows) => Some(ToolchainArchiveSpec {
                url: format!("https://nodejs.org/dist/v{ver}/node-v{ver}-win-x64.zip"),
                format: ArchiveFormat::Zip,
            }),
            (Self::NodeJs, OsKind::Linux) => Some(ToolchainArchiveSpec {
                url: format!("https://nodejs.org/dist/v{ver}/node-v{ver}-linux-x64.tar.gz"),
                format: ArchiveFormat::TarGz,
            }),
            (Self::PythonStandalone, OsKind::Windows) => Some(ToolchainArchiveSpec {
                url: format!(
                    "https://github.com/astral-sh/python-build-standalone/releases/download/20250317/cpython-{ver}+20250317-x86_64-pc-windows-msvc-install_only.tar.gz"
                ),
                format: ArchiveFormat::TarGz,
            }),
            (Self::PythonStandalone, OsKind::Linux) => Some(ToolchainArchiveSpec {
                url: format!(
                    "https://github.com/astral-sh/python-build-standalone/releases/download/20250317/cpython-{ver}+20250317-x86_64-unknown-linux-gnu-install_only.tar.gz"
                ),
                format: ArchiveFormat::TarGz,
            }),
            (Self::RustCargo, OsKind::Windows) => Some(ToolchainArchiveSpec {
                url: format!(
                    "https://static.rust-lang.org/dist/rust-{ver}-x86_64-pc-windows-msvc.tar.gz"
                ),
                format: ArchiveFormat::TarGz,
            }),
            (Self::RustCargo, OsKind::Linux) => Some(ToolchainArchiveSpec {
                url: format!(
                    "https://static.rust-lang.org/dist/rust-{ver}-x86_64-unknown-linux-gnu.tar.gz"
                ),
                format: ArchiveFormat::TarGz,
            }),
            (Self::LlamaCpp, OsKind::Windows) => Some(ToolchainArchiveSpec {
                url: format!(
                    "https://github.com/ggml-org/llama.cpp/releases/download/{ver}/llama-{ver}-bin-win-avx2-x64.zip"
                ),
                format: ArchiveFormat::Zip,
            }),
            (Self::LlamaCpp, OsKind::Linux) => Some(ToolchainArchiveSpec {
                url: format!(
                    "https://github.com/ggml-org/llama.cpp/releases/download/{ver}/llama-{ver}-bin-ubuntu-x64.zip"
                ),
                format: ArchiveFormat::Zip,
            }),
            _ => None,
        }
    }
}

impl fmt::Display for ToolchainKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

/// Pure-Rust supported archive formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveFormat {
    Zip,
    TarGz,
}

/// Resolved download specification for a portable toolchain archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolchainArchiveSpec {
    pub url: String,
    pub format: ArchiveFormat,
}

/// How R.S.N.M chooses to provision a toolchain onto a target node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProvisionStrategy {
    /// Already cached in `~/.rsnm/toolchains/<kind>/<version>/`.
    UseCached { path: String },
    /// Same OS (`PC A OS == PC B OS`): sync local SDK directory directly over QUIC.
    SyncFromPeer { source_os: OsKind, version: String },
    /// Different OS (`Windows <-> Linux`) or no local SDK: download matching portable archive.
    DownloadPortable {
        target_os: OsKind,
        version: String,
        url: String,
    },
}

/// Determines the optimal provisioning strategy given controller and target node OS.
#[must_use]
pub fn choose_provision_strategy(
    kind: ToolchainKind,
    controller_os: OsKind,
    target_os: OsKind,
    controller_has_local_sdk: bool,
    version: &str,
) -> ProvisionStrategy {
    let ver = if version.is_empty() {
        kind.default_version().to_owned()
    } else {
        version.to_owned()
    };

    if controller_os == target_os && controller_has_local_sdk {
        return ProvisionStrategy::SyncFromPeer {
            source_os: controller_os,
            version: ver,
        };
    }

    let url = kind
        .archive_spec(target_os, &ver)
        .map(|spec| spec.url)
        .unwrap_or_default();

    ProvisionStrategy::DownloadPortable {
        target_os,
        version: ver,
        url,
    }
}

/// Lifecycle stage of a toolchain provisioning operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProvisionStage {
    Checking,
    SyncingFromPeer,
    Downloading,
    Extracting,
    Ready,
    Failed,
}

/// Progress update reported while provisioning a portable toolchain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvisionProgress {
    pub toolchain: ToolchainKind,
    pub strategy: ProvisionStrategy,
    pub stage: ProvisionStage,
    pub bytes_transferred: u64,
    pub total_bytes: Option<u64>,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chooses_peer_sync_when_os_matches_and_local_sdk_exists() {
        let strategy = choose_provision_strategy(
            ToolchainKind::FlutterSdk,
            OsKind::Linux,
            OsKind::Linux,
            true,
            "3.29.2",
        );
        assert!(matches!(strategy, ProvisionStrategy::SyncFromPeer { .. }));
    }

    #[test]
    fn chooses_portable_download_when_os_differs() {
        let strategy = choose_provision_strategy(
            ToolchainKind::FlutterSdk,
            OsKind::Windows,
            OsKind::Linux,
            true,
            "3.29.2",
        );
        assert!(matches!(
            strategy,
            ProvisionStrategy::DownloadPortable {
                target_os: OsKind::Linux,
                ..
            }
        ));
    }
}
