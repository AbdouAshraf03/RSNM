<p align="center">
  <img src="assets/rsnm-banner.jpg" alt="Resource Share Node Mesh (R.S.N.M)" width="100%" />
</p>

# Resource Share Node Mesh (R.S.N.M)

> [!CAUTION]
> **IMPORTANT — APP NOT WORKING YET (EARLY PROTOTYPE / WORK IN PROGRESS)**
>
> **R.S.N.M is currently an experimental work-in-progress prototype and is NOT fully working or ready for daily/production use yet.**
> Core networking, UI workflows, portable toolchain provisioning, GPU offloading, and cross-platform packaging are still under active development. Expect incomplete features, rough edges, breaking changes, and bugs.

**Resource Share Node Mesh (R.S.N.M)** is a 100% pure-Rust, self-contained, cross-platform distributed workbench (Linux, Windows, and Android) for sharing CPU, RAM, GPU, SDK toolchains, debug ports, and AI inference workloads across machines on your LAN — with **zero external runtime dependencies** (no Docker, no OpenSSH server, no `rsync`, no OpenSSL, and no WebView).

---

## Core Philosophy & Capabilities

- **Zero External Daemons:** Peer discovery, encrypted transport, incremental file sync, bidirectional TCP port tunneling, portable SDK management, and OS process isolation are all compiled natively into single standalone Rust executables.
- **Encrypted Multiplexed QUIC Mesh:** Uses `mdns-sd` for zero-config LAN discovery (`_rsnm._udp.local.`) and `quinn` (QUIC over `rustls`/`ring`) authenticated via Ed25519 self-signed mTLS certificates + BLAKE3 pairing-token proofs. Control RPCs, real-time logs, file deltas, and TCP tunnels multiplex over a single UDP port (`47470`).
- **Live Hardware & GPU Telemetry (Every 2s):**
  - CPU cores & usage %, RAM used/total, OS version, hostname, and live QUIC round-trip latency (`ms`).
  - **NVIDIA GPUs** via `nvml-wrapper` (`libnvidia-ml` / `nvml.dll`).
  - **Windows AMD / Intel / NVIDIA GPUs** (e.g. AMD Radeon RX 580) natively via Win32 **DXGI + PDH** (true 64-bit VRAM and system-wide GPU utilization, zero subprocesses).
  - **Linux AMD / Intel GPUs** via lightweight `/sys/class/drm` reads.
- **Strict Portable Env Sandbox (Replaces Docker):**
  - Stores portable toolchains under `~/.rsnm/toolchains/` and persistent caches (`PUB_CACHE`, `GRADLE_USER_HOME`, `CARGO_HOME`, `RUSTUP_HOME`, `PIP_CACHE_DIR`, `HF_HOME`) under `~/.rsnm/caches/`.
  - Spawns isolated module processes with `env_clear()`, minimal OS variables, and scoped sandbox directories so the host OS is never polluted.
  - **Smart Provisioning:** Same-OS nodes sync local SDKs directly peer-to-peer over QUIC; cross-OS nodes (`Windows ↔ Linux`) download & extract portable archives in pure Rust (`reqwest` + `flate2`/`tar`/`zip`).
- **Native OS Process Isolation & Clean Teardown:**
  - **Windows:** Win32 Job Objects (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` + memory caps) so child trees never orphan.
  - **Linux / Android:** Dedicated sessions/process groups (`setsid`), `prctl(PR_SET_PDEATHSIG, SIGTERM)`, optional `rlimit` caps, and `SIGTERM` → `SIGKILL` cleanup.
- **Native Incremental File Sync (Replaces `rsync`):** Watches workspaces with `notify`, respects `.gitignore` (skipping `build/`, `target/`, `node_modules/`), hashes with `blake3`, and streams only changed file deltas to `~/.rsnm/workspaces/<project_id>`.
- **Bidirectional Port Tunneling & Distributed AI Mesh:**
  - Supports **Local Forward**, **Reverse Forward**, and **Peer-to-Peer** TCP tunnels over QUIC (for ADB `:5555`, Dart VM Service `:8888`, DevTools `:9100`, backend services, or LLM APIs `:11434`).
  - Orchestrates `llama.cpp` single-node GPU API offloading (Mode A) and multi-node distributed RPC workers (`--rpc host:port`, Mode B).
- **Persistent Visual Mesh Workbench (`eframe` / `egui`):**
  - Custom Stitch dark-mode 4-zone desktop UI (and responsive mobile layout `< 760dp` on Android) with zoom-invariant static Machine Cards, animated dashed Bezier tunnel edges, persistent TOML mesh saving (`~/.rsnm/meshes/`), and direct card/module deletion.

---

## Workspace Structure

| Crate | Description |
| :--- | :--- |
| [`crates/rsnm-protocol`](crates/rsnm-protocol) | Shared types & wire protocol: Ed25519 mTLS auth, BLAKE3 pairing proof, MessagePack RPC framing, telemetry models, incremental chunk sync protocol, tunnel headers, and Kahn's topological execution planner + pre-launch validator. |
| [`crates/rsnm-node`](crates/rsnm-node) | Standalone single-binary headless mesh agent (also embeddable as a library): mDNS discovery, QUIC transport, telemetry sampler (NVML + Windows DXGI/PDH + Linux DRM), portable toolchain manager, OS process isolation, incremental sync engine, and TCP tunnel engine. |
| [`crates/rsnm-app`](crates/rsnm-app) | Pure-Rust `eframe`/`egui` + `tokio` desktop GUI (Linux & Windows) and shared mobile UI with embedded local `rsnm-node`, TOML mesh persistence (`~/.rsnm/meshes/`), and embedded Stitch fonts (`Alata`, `Instrument Sans`, `Spline Sans Mono`). |
| [`crates/rsnm-android`](crates/rsnm-android) | Pure-Rust Android `NativeActivity` `cdylib` wrapper packaged into a signed ARM64 APK via `scripts/build-android.sh`. |

---

## Installation & Building

### Prerequisites

- **Rust toolchain:** `rustup` with Rust **1.88+** (Edition 2024).
- **No OpenSSL required:** TLS/QUIC uses pure-Rust `rustls` + `ring`.

### 1. Linux (X11 & Wayland)

Install windowing/OpenGL system libraries:

- **Arch Linux:**
  ```bash
  sudo pacman -S rust base-devel libxkbcommon wayland libglvnd
  ```
- **Ubuntu / Debian:**
  ```bash
  sudo apt install build-essential libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libgl1-mesa-dev libwayland-dev
  ```

Build release binaries:
```bash
cargo build --release --workspace
```

Outputs:
- `target/release/rsnm-app` — Native desktop GUI (includes an embedded local node agent)
- `target/release/rsnm-node` — Standalone headless worker node agent

### 2. Windows (x86_64 MSVC)

**Option A — Native build on Windows:**
1. Install [Rustup](https://rustup.rs/) with `x86_64-pc-windows-msvc` and Visual Studio C++ Build Tools.
2. Run:
   ```powershell
   cargo build --release --workspace
   ```

**Option B — Cross-compile Windows `.exe` binaries from Linux (`cargo-xwin`):**
```bash
rustup target add x86_64-pc-windows-msvc
cargo install cargo-xwin --locked
cargo xwin build --release --workspace --target x86_64-pc-windows-msvc
```

Outputs (standalone, no DLLs required):
- `target/x86_64-pc-windows-msvc/release/rsnm-app.exe` — Native Windows GUI (`windows_subsystem = "windows"`)
- `target/x86_64-pc-windows-msvc/release/rsnm-node.exe` — Headless Windows worker agent

### 3. Android (ARM64 APK + Standalone CLI Node)

Requires the Android SDK (`build-tools`, `platforms/android-34+`, and `ndk`) plus the `aarch64-linux-android` Rust target:

```bash
rustup target add aarch64-linux-android
./scripts/build-android.sh
```

Outputs:
- `target/android/rsnm-android-arm64.apk` — Signed, 4KB-aligned ARM64 Android APK (`adb install -r target/android/rsnm-android-arm64.apk`)
- `target/aarch64-linux-android/release/rsnm-node` — Standalone ARM64 CLI worker for Termux or `adb push`

---

## Usage Guide

### Step 1: Allow Mesh UDP Port Through Your Firewall

R.S.N.M multiplexes all traffic over a single encrypted QUIC UDP port (default **`47470`**), plus optional mDNS discovery on UDP **`5353`**.

- **Linux (`ufw`):**
  ```bash
  sudo ufw allow 47470/udp
  ```
- **Windows (PowerShell as Administrator):**
  ```powershell
  New-NetFirewallRule -DisplayName "RSNM QUIC Mesh" -Direction Inbound -Protocol UDP -LocalPort 47470 -Action Allow
  ```

### Step 2: Start a Remote Worker Node (`rsnm-node`)

Copy the single `rsnm-node` / `rsnm-node.exe` binary onto your second PC (Windows or Linux) and run it — no installation or configuration files required:

```bash
# Linux
./rsnm-node --name workstation-gpu --port 47470 --token my-secret-token
```

```powershell
# Windows
.\rsnm-node.exe --name win-rx580 --port 47470 --token my-secret-token
```

Common CLI options:
| Flag | Default | Description |
| :--- | :--- | :--- |
| `--name <NAME>` | Hostname | Display name advertised over mDNS & QUIC |
| `--port <PORT>` | `47470` | UDP port for the QUIC listener (`0.0.0.0:<port>`) |
| `--token <TOKEN>` | `rsnm-local-mesh` | Shared secret pairing token (also reads `RSNM_TOKEN`) |
| `--data-dir <PATH>` | `~/.rsnm` | Custom root for identity key, toolchains, caches, and workspaces |
| `--no-mdns` | `false` | Disable automatic LAN mDNS advertisement/discovery |

### Step 3: Launch the Desktop Controller (`rsnm-app`) & Pair Nodes

1. Launch `./target/release/rsnm-app` (Linux) or `rsnm-app.exe` (Windows).
2. Click **`+ Add Machine`** in the top bar:
   - **Auto-Discovery:** Pick any peer listed under *Auto-Discovered LAN Nodes (mDNS)*, enter its pairing token, and click **Pair**.
   - **Manual IP Pairing:** Enter `<REMOTE_IP>:47470` and the pairing token, then click **Connect & Pair**.
3. Once paired, the remote machine card turns **Emerald (`Mesh Ready`)** and streams live CPU, RAM, GPU/VRAM, and LAN ping (`ms`) every 2 seconds.

### Step 4: Build, Configure, Save & Clean Up Your Mesh

- **Assign Modules:** Drag any module from the left **Project Modules** palette (or click **`+ Custom Command`**) and drop it onto a Machine Card. Reassign modules anytime by dragging them between cards.
- **Inspect & Configure:** Click any Machine Card, Module Row, or Tunnel Edge to edit commands, working directories, portable toolchains, port forwards (`local → remote`), environment variables, and CPU/RAM resource limits in the right **Inspector**.
- **Delete Machines or Modules:** Click the **`×`** button on any remote Machine Card header or Module Row, use the **Remove** button in the Inspector, or press the **`Delete`** key (your local host card is protected from deletion).
- **Save & Switch Meshes:** Click **`Save Mesh`** (or press **`Ctrl+S`**) to persist your topology to `~/.rsnm/meshes/<name>.toml`. Use the top-left mesh switcher dropdown to create a **`+ New Blank Mesh...`**, **`Save Mesh As...`**, switch between saved meshes, or delete a mesh.
- **Run & Monitor:** Click **`▶ Start Session`** to validate the graph, sync workspaces, provision toolchains, launch modules in topological order, and open port tunnels. Monitor color-tagged live output in the bottom **Unified Logs**, **Active Tunnels & Endpoints** (with **Copy URL**), and **Toolchains & Workloads** tabs. Click **`■ Stop All`** to cleanly terminate all remote process trees and close tunnels.

---

## Testing & Verification

```bash
# Static analysis (zero warnings enforced)
cargo clippy --workspace --all-targets -- -D warnings

# Full unit, UI matrix, and QUIC loopback integration suite
cargo test --workspace

# Local 3-node multi-binary live simulation
cargo run -p rsnm-node --example live_mesh_simulation

# Real cross-PC LAN test suite (auto-discovers a live rsnm-node on your LAN)
cargo run -p rsnm-node --example real_remote_test
# Or target an explicit peer:
cargo run -p rsnm-node --example real_remote_test -- --peer 192.168.1.17:47470 --token rsnm-local-mesh
```

---

## Current Status & Known Limitations

Because R.S.N.M is **not working end-to-end as a finished product yet**, keep these limitations in mind:

- **Experimental / Unfinished Flows:** End-to-end portable SDK provisioning (e.g. full Flutter/Android Emulator/llama.cpp workflows) and error recovery are still being stabilized.
- **LAN-Only Networking:** Designed for trusted local networks; NAT traversal / WAN relay is not implemented yet.
- **No Persistent Auth Store:** Pairing tokens are not saved to disk inside mesh `.toml` files yet, so saved remote nodes require re-pairing after restart.
- **Unsigned Binaries:** Windows executables and Android APKs are currently self-signed/unsigned development builds.

---

## License

MIT
