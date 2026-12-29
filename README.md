# Resource Share Node Mesh (R.S.N.M)

**100% pure Rust, zero-external-dependency, cross-platform desktop application (Windows & Linux)** for distributed debugging, portable SDK/toolchain sandboxing, incremental file sync, bidirectional port tunneling, and AI GPU workload sharing.

## Architecture (Zero Docker, Zero OpenSSH, Zero `rsync`, Zero WebView)

| Crate | Purpose |
| :--- | :--- |
| `crates/rsnm-protocol` | Shared library: Ed25519 identity + self-signed `rcgen`/`rustls` mTLS credentials, BLAKE3 pairing-token auth, MessagePack RPC framing, hardware/GPU telemetry models, BLAKE3 incremental chunk sync protocol, bidirectional tunnel headers, embedded TOML presets, and Kahn's topological execution planner + pre-launch validator. |
| `crates/rsnm-node` | Single-binary headless mesh agent (and embeddable library): `mdns-sd` zero-config LAN discovery, `quinn` QUIC multiplexed transport (`rustls`/`ring`), `sysinfo` + `nvml-wrapper` telemetry (graceful non-NVIDIA fallback), Strict Portable Env Sandbox (`~/.rsnm/toolchains/` + `~/.rsnm/caches/` + same-OS peer SDK sync + cross-OS pure-Rust `reqwest`/`flate2`/`tar`/`zip` downloader), OS-native process isolation (Win32 Job Objects on Windows; `setsid` + `prctl(PR_SET_PDEATHSIG)` + `rlimit` on Linux), `notify`+`ignore`+`blake3` incremental sync, bidirectional TCP tunnels, and `llama.cpp` Mode A / Mode B RPC orchestration. |
| `crates/rsnm-app` | Native pure-Rust `eframe` / `egui` + `tokio` desktop GUI reproducing the 4-zone dark-mode Stitch design with embedded `Alata` / `Instrument Sans` / `Spline Sans Mono` fonts, procedural vector icons, drag-and-drop module assignment, animated dashed cubic-bezier mesh tunnels, contextual inspector, and collapsible logs/tunnels/toolchains drawer. |

---

## Building Standalone Executables

### Linux (X11 & Wayland)

Install OpenGL / windowing development headers (no OpenSSL required — TLS uses pure-Rust `rustls` + `ring`):

- **Arch Linux**: `sudo pacman -S rust base-devel libxkbcommon wayland libglvnd`
- **Ubuntu / Debian**: `sudo apt install build-essential libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libgl1-mesa-dev libwayland-dev`

Build release binaries:
```bash
cargo build --release --workspace
```
Outputs:
- `target/release/rsnm-app` — Standalone desktop GUI (with embedded local node agent)
- `target/release/rsnm-node` — Standalone zero-setup headless node agent

### Windows (MSVC)

1. Install [Rustup](https://rustup.rs/) with the `x86_64-pc-windows-msvc` toolchain and Visual Studio C++ Build Tools.
2. Build standalone `.exe` binaries (zero OpenSSL, Docker, or OpenSSH dependencies):
```powershell
cargo build --release --workspace
```
Outputs:
- `target\release\rsnm-app.exe`
- `target\release\rsnm-node.exe`

---

## Quickstart (Multi-PC Mesh)

1. **On Remote PC B (Windows or Linux)** — copy and run the single binary:
   ```bash
   ./rsnm-node --name linux-rtx --port 47470 --token my-mesh-secret
   ```
2. **On Controller PC A** — launch the desktop GUI:
   ```bash
   ./rsnm-app
   ```
3. Click **`+ Add Machine`** in the top bar:
   - Pair automatically via the **Auto-Discovered LAN Nodes (`_rsnm._udp.local`)** list, or enter `<PC_B_IP>:47470` + `my-mesh-secret`.
4. Choose a preset (**Flutter Split**, **Multi-Service**, **Distributed AI**, or **Custom**), drag modules onto any Machine Card, inspect ports/toolchains/env vars on the right, and click **`▶ Start Session`**.

---

## Verification

```bash
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```
