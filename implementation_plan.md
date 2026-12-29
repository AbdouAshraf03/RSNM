# Implementation Plan — Resource Share Node Mesh (R.S.N.M)

## Goal Description

Build **Resource Share Node Mesh (R.S.N.M)** — a 100% pure-Rust, zero-external-dependency, cross-platform desktop application (Windows MSVC & Linux X11/Wayland) for distributed debugging, portable SDK/toolchain execution, incremental workspace syncing, bidirectional port tunneling, and AI/GPU workload sharing.

The application is structured as a 3-crate Cargo workspace (`rsnm-protocol`, `rsnm-node`, `rsnm-app`) with **no JavaScript, WebView, Docker, OpenSSH, `rsync`, or OpenSSL system dependencies**. Its native `eframe`/`egui` desktop UI faithfully reproduces the **NodeMesh** Google Stitch design (`projects/12739491063763570819`) — a 4-zone obsidian workbench with exact color tokens, custom typography, drag-and-drop module assignment, animated dashed cubic-bezier mesh tunnels, live hardware telemetry, contextual inspector, and collapsible logs/tunnels/toolchains drawer.

---

## User Review Required

> [!IMPORTANT]
> **1. Adapting Stitch "Docker" Labels to Zero-Dependency R.S.N.M Terminology**
> The Stitch reference screen (`NodeMesh — Distributed Workload Orchestrator`) contains a few placeholder Docker labels (`Docker Stack` preset, `CONTAINERS` sidebar group, `Docker` pill on node cards, `Containers` bottom tab). To honor your strict **No Docker** philosophy while keeping 100% visual fidelity (including the exact Cyan `#06B6D4` semantic palette and layout), we will adapt only those labels as follows:
> - Brand title: `NodeMesh` → **`R.S.N.M`**
> - Top presets: `Flutter Split` | `Multi-Service` | `Distributed AI` | `Custom`
> - Node card status pill: `Docker` → **`Mesh Ready`** (or **`Local`**, **`Syncing`**, **`Offline`**)
> - Left palette middle section (Cyan `#06B6D4`): `CONTAINERS` → **`PORTABLE RUNTIMES`** (Portable SDK/Toolchain, Isolated DB/Service, Backend API)
> - Bottom drawer 3rd tab: `Containers` → **`Toolchains & Workloads`** (shows provisioned `~/.rsnm/toolchains/` & active isolated processes with Provision/Restart/Stop actions)

> [!NOTE]
> **2. Out-of-the-Box Experience on a Single PC**
> When `rsnm-app` starts, it will automatically spawn an **embedded local `rsnm-node` agent** (reporting real live `sysinfo` CPU/RAM and `nvml-wrapper` GPU telemetry). When loading a multi-node preset (e.g., *Flutter Split* or *Distributed AI*) before remote peers are paired, unassigned remote slots appear on the canvas as pairable peer cards (`Offline — Pair Node` or bind automatically as soon as LAN `rsnm-node` agents are discovered via mDNS or paired by IP). This lets you immediately test the full 3-node Stitch layout, drag-and-drop, and validation on one machine while seamlessly scaling to real multi-PC sessions.

> [!NOTE]
> **3. Self-Contained Fonts & Vector Icons**
> The Stitch design specifies **Alata**, **Instrument Sans**, and **Spline Sans Mono**. During implementation we will bundle those open-source TTFs into `crates/rsnm-app/assets/fonts/` via `include_bytes!` (with clean fallback to built-in fonts if offline) and draw all UI icons procedurally via `egui::Painter` so the compiled binaries have zero runtime font or icon asset dependencies on Windows or Linux.

> [!NOTE]
> **4. Direct Peer-to-Peer QUIC for Multi-Node AI RPC (Mode B)**
> For `llama.cpp` distributed inference (`--rpc host1:port,host2:port`), worker RPC tunnels will connect peer-to-peer over QUIC from the master inference node directly to each worker node (using Ed25519 peer identities distributed by the controller) to avoid an extra controller hop and maximize token/s throughput, with automatic controller-relayed fallback if direct UDP connectivity is blocked.

---

## System Architecture

```mermaid
flowchart LR
    subgraph GUI["rsnm-app (eframe / egui + tokio)"]
        UI["4-Zone Stitch UI\n(TopBar, Palette, Canvas, Inspector, Drawer)"]
        CTRL["MeshController\n(Planner, Sync, Tunnels, AI Mesh)"]
        LOCAL["Embedded Local NodeAgent"]
        UI <-->|"watch / mpsc\n(non-blocking)"| CTRL
        CTRL <--> LOCAL
    end

    subgraph PROTO["rsnm-protocol (shared lib)"]
        P1["Ed25519 + mTLS (rcgen/rustls)"]
        P2["MessagePack RPC & Telemetry"]
        P3["Graph Schema & Topo Planner"]
        P4["BLAKE3 Sync & Tunnel Frames"]
    end

    subgraph NODE1["rsnm-node (Remote Linux RTX)"]
        N1_NET["QUIC Multiplexer + mDNS"]
        N1_TEL["sysinfo + nvml-wrapper"]
        N1_TC["Toolchain Manager\n(~/.rsnm/toolchains)"]
        N1_PROC["Process Isolation\n(setsid / prctl / rlimit)"]
        N1_SYNC["Workspace Sync Receiver"]
        N1_TUN["Bidirectional TCP Tunnels"]
        N1_NET --- N1_TEL & N1_TC & N1_PROC & N1_SYNC & N1_TUN
    end

    subgraph NODE2["rsnm-node (Remote Windows PC)"]
        N2_NET["QUIC Multiplexer + mDNS"]
        N2_PROC["Process Isolation\n(Win32 Job Objects)"]
        N2_NET --- N2_PROC
    end

    CTRL <==>|"QUIC (rustls/ring)\nControl + Logs + Sync + Tunnels"| N1_NET
    CTRL <==>|"QUIC (rustls/ring)"| N2_NET
    N1_NET <-.->|"Direct P2P QUIC\n(llama.cpp RPC)"| N2_NET
```

### QUIC Multiplexed Stream Protocol

Every peer connection uses a **single encrypted QUIC connection** (`quinn` + `rustls` with `ring` crypto provider — zero OpenSSL). Every opened bidirectional stream begins with a 1-byte stream kind discriminator:

| Stream Tag | Purpose | Framing |
| :--- | :--- | :--- |
| `0x01` | **Control RPC** | `u32` big-endian length + MessagePack (`RpcEnvelope`) |
| `0x02` | **Live Log Stream** | `u32` length + MessagePack (`LogEvent` pushed in real time) |
| `0x03` | **File Sync Stream** | `SyncSessionHeader` + `SyncManifest` / `FileChunk` / `DeletePath` frames |
| `0x04` | **Forward TCP Tunnel** | `TunnelOpen { target_host, target_port }` -> raw bidirectional TCP byte stream |
| `0x05` | **Reverse TCP Tunnel** | `ReverseTunnelOpen { local_target_port }` -> raw bidirectional TCP byte stream |

---

## Proposed Changes

### Workspace Root

#### [NEW] `Cargo.toml`
Defines the 3-member Cargo workspace (`crates/rsnm-protocol`, `crates/rsnm-node`, `crates/rsnm-app`) with shared `[workspace.dependencies]` (pinned compatible versions: `tokio 1`, `serde 1`, `rmp-serde 1`, `quinn 0.11`, `rustls 0.23`, `rcgen 0.13`, `ed25519-dalek 2`, `blake3 1`, `mdns-sd 0.13`, `sysinfo 0.33`, `nvml-wrapper 0.10`, `notify 7`, `ignore 0.4`, `reqwest 0.12` with `rustls-tls`, `flate2 1`, `tar 0.4`, `zip 2`, `eframe 0.31`, `egui 0.31`, `toml 0.8`, `uuid 1`, `chrono 0.4`, `tracing 0.1`, `thiserror 2`, `anyhow 1`).

#### [NEW] `presets/flutter_split.toml`
#### [NEW] `presets/multi_service.toml`
#### [NEW] `presets/distributed_ai.toml`
Canonical declarative topology presets (also embedded at compile time via `include_str!` so binaries remain single-file standalone executables).

#### [NEW] `README.md`
Standalone build, cross-platform dependency, and run instructions for **Windows (MSVC)** and **Linux (X11/Wayland)**, plus quickstart for pairing `rsnm-node` peers and running all 3 built-in presets.

---

### Crate 1: `rsnm-protocol` (Shared Library)

#### [NEW] `crates/rsnm-protocol/Cargo.toml`
Lightweight shared library crate with zero GUI dependencies.

#### [NEW] `crates/rsnm-protocol/src/auth.rs`
- `NodeIdentity`: Ed25519 keypair (`ed25519-dalek`), hex-encoded `NodeId` (first 16 bytes of BLAKE3(pubkey)), load/save from `~/.rsnm/identity.key`.
- `build_mtls_cert(&NodeIdentity)`: Uses `rcgen` to generate a self-signed Ed25519 X.509 certificate embedding `node_id.rsnm.local` in SAN.
- `RsnmCertVerifier`: Custom `rustls::client::danger::ServerCertVerifier` & `ClientCertVerifier` validating Ed25519 certificate signatures and extracting the peer's verified Ed25519 public key.
- `PairingToken` & challenge-response proof (`blake3::keyed_hash`) verified on the first `Hello` RPC handshake so unauthorized LAN devices cannot join the mesh.

#### [NEW] `crates/rsnm-protocol/src/telemetry.rs`
- `OsKind` (`Windows`, `Linux`, `MacOs`, `Unknown`), `GpuVendor` (`Nvidia`, `Amd`, `Intel`, `None`).
- `GpuTelemetry { name: String, vendor: GpuVendor, utilization_pct: f32, vram_used_mb: u64, vram_total_mb: u64, cuda_available: bool }`.
- `HardwareTelemetry { node_id, hostname, os, os_version, cpu_model, cpu_cores, cpu_usage_pct, ram_used_mb, ram_total_mb, gpu: Option<GpuTelemetry>, rtt_ms: f32, installed_toolchains: Vec<InstalledToolchain>, timestamp_ms: u64 }`.

#### [NEW] `crates/rsnm-protocol/src/toolchain.rs`
- `ToolchainKind`: `FlutterSdk`, `DartSdk`, `AndroidCmdlineTools`, `NodeJs`, `PythonStandalone`, `RustCargo`, `LlamaCpp`.
- `ProvisionStrategy`:
  - `UseCached { path }` — already cached under `~/.rsnm/toolchains/<kind>/<version>/`.
  - `SyncFromPeer { source_os, version }` — **Same-OS fast path (`PC A OS == PC B OS`)**: incrementally syncs PC A's local SDK directory directly over the encrypted QUIC mesh (reusing the BLAKE3 chunk sync protocol) into `~/.rsnm/toolchains/<kind>/synced-<version>/` on PC B with zero internet download.
  - `DownloadPortable { target_os, version, url }` — **Cross-OS path (`Windows ↔ Linux`)**: matches PC A's detected SDK version and downloads/extracts the corresponding portable archive for PC B's OS into `~/.rsnm/toolchains/<kind>/<version>/`.
- `ToolchainSpec`: OS/arch-aware download URL templates (official `.tar.gz`/`.zip` archives for Windows `x86_64` and Linux `x86_64`), local SDK detector rules (`FLUTTER_ROOT`, `which`/`where`), expected binary paths, and sandboxed cache environment mappings (`HOME`/`USERPROFILE`, `TEMP`, `PUB_CACHE`, `GRADLE_USER_HOME`, `CARGO_HOME`, `PIP_CACHE_DIR`, `HF_HOME`, `ANDROID_HOME`).
- `ProvisionProgress { toolchain, strategy, stage: ProvisionStage, bytes_transferred, total_bytes, message }`.

#### [NEW] `crates/rsnm-protocol/src/graph.rs`
- `MeshGraph`: `project_name`, `project_root`, `active_preset`, `nodes: Vec<NodeCard>`, `modules: Vec<ModuleInstance>`, `edges: Vec<TunnelEdge>`.
- `ModuleCategory` (`AppDebug`, `PortableRuntime`, `AiGpu`), `ModuleKind` (`IdeEditor`, `BuildCompiler`, `AndroidEmulator`, `DevToolsProfiler`, `PortableService`, `BackendServer`, `RemoteLlmServer`, `GpuRpcWorker`, `PythonMlTask`, `CustomCommand`).
- `ModuleInstance`: `id`, `name`, `kind`, `category`, `assigned_node_id`, `command`, `working_dir`, `required_toolchain: Option<ToolchainKind>`, `requires_gpu: bool`, `ports: Vec<PortMapping>`, `env: BTreeMap<String, String>`, `gpu_acceleration: bool`, `mirror_screen: bool`, `sync_workspace: bool`, `status: ModuleStatus`, `warning: Option<String>`.
- `TunnelEdge`: `id`, `from_node_id`, `to_node_id`, `from_module_id`, `to_module_id`, `label`, `protocol` (`Adb`, `Dap`, `VmService`, `DevTools`, `AiApi`, `LlamaRpc`, `Tcp`), `direction` (`LocalForward`, `ReverseForward`, `PeerToPeer`), `local_port`, `remote_port`, `active`.
- **Topological Execution Planner & Validator** (`plan_execution(&MeshGraph, &HashMap<NodeId, HardwareTelemetry>) -> ExecutionPlan`):
  - Pre-launch validation: flags errors/warnings such as GPU-required module on CPU-only node (`No GPU`), offline target node, port collisions on the same host, or missing workspace root.
  - Topological ordering (Kahn's algorithm on dependency edges):
    1. Sync workspaces to assigned remote nodes
    2. Provision missing portable toolchains
    3. Start worker/dependency services (e.g., `GpuRpcWorker`, DB/Backend services, `AndroidEmulator`)
    4. Open forward/reverse/P2P tunnels (ADB `:5555`, VM Service `:8888`, RPC `:50052`, AI API `:11434`)
    5. Start dependent orchestrators/clients (e.g., master `llama-server --rpc ...`, `Flutter IDE / Build`, `DevTools`).

#### [NEW] `crates/rsnm-protocol/src/rpc.rs`
- Length-prefixed async MessagePack reader/writer (`write_frame`, `read_frame`).
- `RpcRequest` / `RpcResponse`:
  - `Authenticate { node_id, pairing_proof, peer_info }`
  - `Ping { sent_at_ms }` / `Pong`
  - `GetTelemetry` / `TelemetrySnapshot`
  - `EnsureToolchain { kind, version }` / `ListToolchains`
  - `StartModule { module, workspace_id, extra_env, resource_limits }`
  - `StopModule { module_id }` / `RestartModule { module_id }` / `StopAllModules`
  - `OpenReverseTunnel { tunnel_id, bind_port, target_controller_port }` / `CloseTunnel { tunnel_id }`
  - `OpenPeerTunnel { tunnel_id, local_bind_port, peer_addr, peer_node_id, remote_port }` (for Mode B P2P `llama.cpp` RPC)
  - `SubscribeLogs`
- `LogEvent { timestamp_ms, node_name, module_id, module_label, category, stream: Stdout|Stderr|System, line: String }`.

#### [NEW] `crates/rsnm-protocol/src/sync.rs`
- `SyncTarget`: `Workspace { project_id }` (`~/.rsnm/workspaces/<project_id>`) or `Toolchain { kind, version }` (`~/.rsnm/toolchains/<kind>/<version>` — used for Same-OS PC A → PC B SDK syncing!).
- `SyncManifest { target: SyncTarget, entries: BTreeMap<String, FileDigest> }`
- `FileDigest { size: u64, blake3: [u8; 32], mtime_secs: i64, executable: bool, chunk_hashes: Vec<[u8; 32]> }`
- `compute_delta(local: &SyncManifest, remote: &SyncManifest) -> SyncDelta` (changed files, changed 256 KiB chunk indices, deleted relative paths) — pure Rust, unit-testable.

#### [NEW] `crates/rsnm-protocol/src/tunnel.rs`
- `TunnelStreamHeader` serialization (`Forward { target_host, target_port }`, `Reverse { target_port }`) and `ActiveTunnelInfo` metrics (`bytes_tx`, `bytes_rx`, `active_conns`).

---

### Crate 2: `rsnm-node` (Headless Single-Binary Agent + Embeddable Library)

#### [NEW] `crates/rsnm-node/Cargo.toml`
- Platform-specific dependencies:
  - `[target.'cfg(windows)'.dependencies]`: `windows-sys = { version = "0.59", features = ["Win32_Foundation", "Win32_System_JobObjects", "Win32_System_Threading"] }`
  - `[target.'cfg(unix)'.dependencies]`: `libc = "0.2"`

#### [NEW] `crates/rsnm-node/src/config.rs`
- Resolves `~/.rsnm/` (`dirs::home_dir()`), creates `toolchains/`, `caches/{pub,gradle,cargo,pip,hf}/`, `workspaces/`, persists `identity.key` and `node.toml`.

#### [NEW] `crates/rsnm-node/src/discovery.rs`
- `MdnsDiscovery`: Uses `mdns-sd::ServiceDaemon` to register `_rsnm._udp.local.` on the node's QUIC UDP port with TXT records (`id`, `os`, `gpu`, `vram_mb`), and simultaneously browse for LAN peers (returning a `watch::Receiver<Vec<DiscoveredPeer>>`).

#### [NEW] `crates/rsnm-node/src/transport.rs`
- `MeshTransport`: Wraps `quinn::Endpoint` (dual server + client on a single UDP socket, default port `47470`, or ephemeral for embedded clients).
- Uses `rustls::crypto::ring::default_provider()` — zero OpenSSL.
- Accepts incoming QUIC connections, routes streams by 1-byte tag (`0x01`..`0x05`) to the RPC dispatcher, log broadcaster, sync receiver, and tunnel handler.
- Exposes `connect_peer(addr, expected_node_id, pairing_token)` with keepalive (`5s`) and live `connection.rtt()`.

#### [NEW] `crates/rsnm-node/src/telemetry.rs`
- Background Tokio task sampling every `2s` via `sysinfo::System` (CPU %, RAM used/total, hostname, OS).
- NVIDIA GPU probe via `nvml_wrapper::Nvml::init()` cached in `OnceLock` (device name, utilization %, VRAM used/total). Graceful fallback on non-NVIDIA systems: inspects `/sys/class/drm` (Linux) or reports integrated/no dedicated GPU (`None • 0G`) without erroring.

#### [NEW] `crates/rsnm-node/src/toolchain.rs`
- `ToolchainManager` (**Strict Portable Env Sandbox**):
  - **Local SDK Discovery & Version Detection**: Detects installed SDK roots and versions on the controller (e.g. `FLUTTER_ROOT` / `flutter --version`, `node -v`, `cargo -V`) so remote provisioning always targets a matching version.
  - **Smart Provisioning Decision**:
    1. If `~/.rsnm/toolchains/<kind>/<version>/` already exists on PC B → use cached portable toolchain immediately.
    2. **Same OS (`PC A OS == PC B OS`)** and PC A has a local SDK folder → stream PC A's SDK folder incrementally over QUIC (`SyncTarget::Toolchain`) into `~/.rsnm/toolchains/<kind>/<version>/` on PC B (skipping transient caches, preserving executable bits).
    3. **Different OS (`Windows ↔ Linux`)** or no local SDK on PC A → download & extract the matching OS/version portable archive natively in pure Rust (`reqwest` with `rustls-tls` + `flate2`/`tar`/`zip`) into a temp staging dir and atomically move into `~/.rsnm/toolchains/<kind>/<version>/`.
  - **Strict Sandboxed Environment Builder**: Starts from `Command::env_clear()` plus minimal OS-essential system vars (`SystemRoot`/`SYSTEMDRIVE` on Windows; `TERM`/`LANG` + minimal `/usr/bin:/bin` fallback on Linux), sets per-module sandbox dirs (`HOME`/`USERPROFILE` → `~/.rsnm/sandboxes/<module_id>/home`, `TEMP`/`TMP` → `~/.rsnm/sandboxes/<module_id>/tmp`), prepends `~/.rsnm/toolchains/<kind>/<version>/bin` to `PATH`, and binds persistent isolated caches (`PUB_CACHE`, `GRADLE_USER_HOME`, `CARGO_HOME`, `RUSTUP_HOME`, `PIP_CACHE_DIR`, `HF_HOME`, `ANDROID_HOME`) inside `~/.rsnm/caches/`. Never pollutes the remote host OS.

#### [NEW] `crates/rsnm-node/src/process.rs`
- `ProcessManager`: Tracks running modules by `module_id`.
- **Windows Isolation (`#[cfg(windows)]`)**:
  - Creates Win32 Job Object (`CreateJobObjectW`), configures `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (and optional `ProcessMemoryLimit` when configured), spawns child via `tokio::process::Command`, calls `AssignProcessToJobObject(job, child.raw_handle())`.
  - On stop/drop: calls `TerminateJobObject(job, 1)` and `CloseHandle(job)` — zero orphaned gradle/dart/llama/emulator child trees!
- **Linux Isolation (`#[cfg(unix)]`)**:
  - Uses `Command::pre_exec` to call `libc::setsid()`, `libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM)`, and optional `libc::setrlimit(RLIMIT_AS / RLIMIT_CPU)`.
  - On stop: sends `kill(-pid, SIGTERM)`, awaits exit up to 3s, then `kill(-pid, SIGKILL)`.
- Streams `stdout` and `stderr` lines concurrently into a bounded broadcast channel (`tokio::sync::broadcast`) tagged with node/module metadata.

#### [NEW] `crates/rsnm-node/src/sync_engine.rs`
- `scan_workspace(root)` using `ignore::WalkBuilder` (respects `.gitignore`, auto-skips `build/`, `target/`, `node_modules/`, `.git/`, `.dart_tool/`) + parallel `blake3` hashing.
- `SyncSender`: Opens QUIC `0x03` stream, exchanges `SyncManifest`, computes `SyncDelta`, streams only changed 256 KiB blocks + deletions.
- `SyncReceiver`: Receives chunks and writes atomically under `~/.rsnm/workspaces/<project_id>` (rejecting path traversal `..` for safety).
- `WorkspaceWatcher`: `notify::RecommendedWatcher` with 150ms debounce triggering incremental syncs on file save.

#### [NEW] `crates/rsnm-node/src/tunnel_engine.rs`
- `TunnelManager`:
  - **Local Forward**: Spawns `TcpListener::bind(("127.0.0.1", local_port))`, opens QUIC `0x04` stream per connection, pumps bytes via `tokio::io::copy_bidirectional`, updates atomic byte/connection counters.
  - **Reverse Forward**: Remote node binds `127.0.0.1:<bind_port>` on RPC request; each accepted connection opens QUIC `0x05` stream back to controller -> controller connects to local `127.0.0.1:<local_target_port>` (e.g., local USB phone ADB `:5555` or Dart VM Service `:8888`) and runs `copy_bidirectional`.
  - **Peer-to-Peer Forward**: Remote node connects directly to another peer node over QUIC for low-latency `llama.cpp` RPC workers.

#### [NEW] `crates/rsnm-node/src/ai_mesh.rs`
- **Mode A (Remote AI API Offloading)**: Resolves `llama-server` (portable or host) / Ollama / Python GPU command, injects `CUDA_VISIBLE_DEVICES`, binds `127.0.0.1:11434`, and registers the Local Forward tunnel to `127.0.0.1:11434`.
- **Mode B (Multi-Node Distributed Inference)**: Coordinates `rpc-server -H 127.0.0.1 -p <port>` on all assigned `GpuRpcWorker` nodes, wires P2P tunnels on the master node to `127.0.0.1:<local_rpc_port_i>`, and constructs `--rpc 127.0.0.1:<p1>,127.0.0.1:<p2>` flags for the master `llama-server`.

#### [NEW] `crates/rsnm-node/src/lib.rs` & `crates/rsnm-node/src/main.rs`
- `NodeAgent::start(NodeConfig)` reusable in both standalone CLI (`rsnm-node`) and embedded inside `rsnm-app`.
- Standalone `main.rs` prints startup banner with Node ID, LAN IP, QUIC port, pairing token, hardware/GPU summary, and runs cleanly until `Ctrl+C` (gracefully terminating all Job Objects / process groups).

---

### Crate 3: `rsnm-app` (Native Pure-Rust Desktop GUI — `eframe` / `egui`)

#### [NEW] `crates/rsnm-app/Cargo.toml`
Uses `eframe = { version = "0.31", default-features = false, features = ["default_fonts", "glow", "x11", "wayland"] }` (clean cross-platform OpenGL/glow rendering on Windows MSVC & Linux X11/Wayland) + `rsnm-protocol` + `rsnm-node` + `tokio`.

#### [NEW] `crates/rsnm-app/src/theme.rs`
Exact 1:1 translation of the Stitch **NodeMesh Design System** tokens into `egui::Color32`, `egui::Visuals`, custom `FontDefinitions`, and `Spacing`:

| Token | Hex | Usage in `egui` |
| :--- | :--- | :--- |
| `background` | `#0D0E14` | Root window fill |
| `surface-container-lowest` | `#0B0C11` | Dot-grid topology canvas, text inputs, log terminal background |
| `surface-container-low` | `#16171F` | Top bar (48px), Left palette (256px), Right inspector (320px), Bottom drawer (216px), telemetry strip |
| `surface-container` | `#1B1C25` | Machine cards, palette module cards, floating canvas pills |
| `surface-container-high` | `#22232E` | Assigned module rows inside cards, secondary buttons, active preset/inspector tab |
| `surface-container-highest` | `#2C2D3A` | Progress bar tracks, numeric count pills |
| `outline-variant` | `#2C2D3A` | Crisp 1px borders everywhere |
| `primary` | `#5E6AD2` | `Start Session` button, selected card/module border ring, CPU bar, active tab underline |
| `status-running` / container | `#10B981` / `#064E3B` / `#6EE7B7` | Online dots, `Mesh Ready` pill, ADB tunnel, latency readouts |
| `status-gpu` / container | `#A855F7` / `#3B0764` / `#D8B4FE` | GPU badges, VRAM bar, AI/LLM tunnels & rows |
| `status-docker` (Runtime) | `#06B6D4` / `#083344` / `#67E8F9` | RAM bar, Portable Runtimes / DB services & tunnels |
| `status-warning` / container | `#F59E0B` / `#451A03` / `#FCD34D` | `No GPU` warning pill, syncing state, RPC warning edge |
| `status-error` / container | `#EF4444` / `#450A0A` / `#FCA5A5` | `Stop All` button, failed module state |
| `on-surface` / `variant` | `#E4E1EB` / `#A5A4B3` | Primary & muted text |

Typography roles via `egui::FontFamily`:
- `FontFamily::Name("headline")` → **Alata** (20px / 16px / 14px)
- `FontFamily::Proportional` → **Instrument Sans** (13px / 12px)
- `FontFamily::Monospace` → **Spline Sans Mono** (12px tabular numeric metrics, IPs, ports, logs)

#### [NEW] `crates/rsnm-app/src/icons.rs`
Crisp HiDPI procedural vector icons drawn with `egui::Painter`:
- R.S.N.M 3-node triangle mesh logo, Windows 4-pane glyph, Linux terminal glyph, Mini PC chassis glyph, Play/Stop/Refresh/Plus/Minus/FitScreen/Search/DragGrip/WarningTriangle/Copy/Chevron glyphs.

#### [NEW] `crates/rsnm-app/src/controller.rs`
Async Tokio orchestrator communicating with `RsnmApp` via bounded channels (`tokio::sync::watch` for telemetry/node snapshots & active tunnels, `tokio::sync::mpsc` for commands & log lines — zero blocking of the `egui` render thread):
- Manages embedded local `NodeAgent` + connected remote QUIC peers + mDNS discovered peers.
- Executes topological `Start Session`, `Stop All`, single-module start/stop/restart, on-demand toolchain provisioning, live file sync watchers, and `Test Connection` RTT checks.

#### [NEW] `crates/rsnm-app/src/ui/` (4-Zone Workbench)
- `top_bar.rs` (**48px**): R.S.N.M logo badge, Project selector dropdown (with project root picker), Preset segmented pills (`Flutter Split`, `Multi-Service`, `Distributed AI`, `Custom`), Cluster Summary pill (`N Nodes | RAM used/total | VRAM used/total | avg RTT ms`), `+ Add Machine`, `Stop All`, and primary indigo `▶ Start Session` button.
- `palette.rs` (**256px**): `Project Modules` + numeric badge, search filter input, collapsible sections (`APP & DEBUG`, `PORTABLE RUNTIMES`, `AI & GPU`), draggable module cards with category icon, CPU/GPU/Runtime micro-badge, port tag, and bottom `+ Custom Command` button.
- `canvas.rs` (**Fluid Center**):
  - `#0B0C11` dot-grid (`20px` spacing scaled with zoom), pan (drag background / middle-click) + zoom (wheel + floating top-right `- 100% + | Fit` controls) + top-left `● Mesh Active  N Tunnels` pill.
  - **Machine Cards** (288px wide, draggable by header): OS badge, title, `Mesh Ready` / `Offline` pill, IP + RTT ms, live CPU/RAM/GPU progress bar strip (`#16171F`), and **Assigned Modules Drop Zone** highlighting with an indigo border when dragging a module over the card!
  - **Module Rows** inside each card: 6-dot drag grip (drag between cards to reassign!), status dot, name, port badge OR amber `⚠ No GPU` warning pill, and per-module Play/Stop button.
  - **Animated Tunnel Edges**: Smooth cubic-bezier curves between connected node cards with live animated dashed flow (`dash_offset` driven by `ctx.input(|i| i.time)`), color-coded by protocol (Emerald ADB, Purple AI API, Cyan Service, Amber RPC), with clickable midpoint pills computed dynamically on the curve so they **never overlap node cards**.
- `inspector.rs` (**320px**):
  - Header with uppercase `INSPECTOR`, live status pill, dynamic selection title, and `Module` / `Host Machine` segmented switcher.
  - **Module tab**: Editable Command / Binary, Working Directory, Portable Toolchain selector + "Provision Now" button, Port Forwarding list (`5555 → localhost:5555  ADB`) with `+ Add Port` & direction toggle (Local/Reverse), editable Environment Variables key-value rows, and toggles (`GPU / VRAM Acceleration`, `Auto-Sync Workspace`, `Mirror Screen`).
  - **Host Machine tab**: Hostname, CPU model/cores, GPU model/VRAM, OS version, Connection Type toggle (`LAN Direct` / `Manual IP`), Path Mapping (`<local_root> → ~/.rsnm/workspaces/<project_id>`), Provisioned Toolchains list, and `Test Connection` button.
- `drawer.rs` (**216px collapsible**):
  - Tab bar with count pills: `Unified Logs`, `Active Tunnels & Endpoints`, `Toolchains & Workloads`, plus log category filter pills (`All`, `ADB`, `AI / GPU`, `Runtime`) and collapse chevron button.
  - Panel 1: Color-tagged monospace real-time stdout/stderr log stream (`HH:MM:SS.mmm  [node-pill]  [module]  message`) with auto-scroll & clear button.
  - Panel 2: Compact table (`Local URL / Port`, `Target Machine`, `Remote Port`, `Direction`, `Protocol`, `Traffic`, `Status`, `Copy` button).
  - Panel 3: Provisioned portable toolchains & active isolated workloads across nodes with progress bars and `Provision` / `Restart` / `Stop` buttons.
- `modals.rs`:
  - **Add Machine Modal**: Shows auto-discovered LAN peers from `mdns-sd` with one-click `Pair`, plus manual `IP:Port` + `Pairing Token` input fields and copyable local node pairing command (`rsnm-node --token ...`).
  - **Custom Command Modal**: Lets the user define a custom module (name, command, port, CPU/GPU flag, optional portable toolchain) and add it to the palette.
  - **Pre-Launch Validation Banner/Dialog**: Surfaces topological planner warnings (e.g., GPU module on CPU-only node) before launching a session.

---

## Verification Plan

### Automated Tests
After implementation, we will run the full Rust verification suite across all 3 crates:
```bash
# 1. Workspace static check & strict lints
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings

# 2. Unit & integration tests
cargo test --workspace
```

Specific automated tests we will write and verify:
1. **`rsnm-protocol` unit tests**:
   - Ed25519 identity generation, `rcgen` mTLS certificate generation, and pairing-token HMAC verification (valid & tampered token rejection).
   - MessagePack RPC frame round-trip serialization.
   - `blake3` incremental `SyncManifest` & `compute_delta` correctness (new files, modified 256 KiB chunks, deleted files).
   - Topological execution planner & validator (valid DAG ordering, cycle detection, GPU-on-CPU-only warning detection, port collision detection).
   - Embedded TOML preset parsing (`flutter_split.toml`, `multi_service.toml`, `distributed_ai.toml`).
2. **`rsnm-node` integration tests (real loopback networking & OS isolation)**:
   - End-to-end **QUIC mTLS + Pairing Token handshake** between two live `MeshTransport` instances on `127.0.0.1` (and rejection of invalid token).
   - End-to-end **Incremental File Sync** over QUIC: sync a temp workspace directory, modify 1 file, delete 1 file, verify remote workspace matches byte-for-byte with only the delta transferred.
   - End-to-end **Bidirectional Port Tunneling** over QUIC: test both **Local Forward** and **Reverse Forward** against a real Tokio TCP echo server and verify round-trip payload integrity.
   - **OS Process Isolation & Clean Teardown**: spawn a child process (with grandchild subprocess), stream real-time stdout/stderr lines, stop the module, and verify the process tree terminates cleanly with zero zombies/orphans.
   - **Strict Portable Env Sandbox & Same-OS SDK Sync**: verify `env_clear()` + scoped `HOME`/`TEMP`/`PATH`/`PUB_CACHE`/`CARGO_HOME`/`HF_HOME` isolation (confirming host vars don't leak), Same-OS peer SDK sync over QUIC (`SyncTarget::Toolchain`) with executable-bit preservation, and local `.tar.gz`/`.zip` archive extraction into a temp `~/.rsnm/toolchains/` directory.
   - **Telemetry Sampling**: verify `sysinfo` + safe `nvml-wrapper` fallback returns valid CPU/RAM/OS telemetry without panicking on GPU-less hosts.
3. **`rsnm-app` build & logic tests**:
   - Verify full native binary compilation (`cargo build --release --workspace`).
   - Unit test canvas coordinate transforms (pan/zoom/fit), bezier midpoint calculation, drag-and-drop reassignment state transitions, and preset switching.

### Manual Verification
1. Launch standalone agent in terminal 1:
   ```bash
   cargo run -p rsnm-node -- --name linux-worker --port 47471 --token devmesh123
   ```
2. Launch desktop GUI in terminal 2:
   ```bash
   cargo run -p rsnm-app
   ```
3. Visually verify against the Stitch **NodeMesh** design:
   - Exact 4-zone dark obsidian layout (`#0D0E14` / `#0B0C11` dot-grid / `#16171F` panels / `#1B1C25` cards / `#5E6AD2` primary indigo).
   - Drag a module from Left Palette onto a Machine Card and drag an assigned module between cards; confirm `⚠ No GPU` warning appears when placing a GPU module on a CPU-only node.
   - Pair the running `rsnm-node` via mDNS discovery or manual `127.0.0.1:47471` + token `devmesh123` in `+ Add Machine`; verify live 2s telemetry updates and RTT ms.
   - Click **Start Session** on a preset or custom command; confirm live color-tagged logs in **Unified Logs**, active endpoints in **Active Tunnels & Endpoints**, and clean termination on **Stop All**.
