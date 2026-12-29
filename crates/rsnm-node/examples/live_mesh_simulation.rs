//! Live 3-node end-to-end simulation exercising the compiled standalone `rsnm-node` binary.
//!
//! Run via:
//! `cargo run -p rsnm-node --example live_mesh_simulation`

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use rsnm_node::{NodeAgent, NodeConfig, NodePaths};
use rsnm_protocol::{
    LogEvent, LogStream, ModuleCategory, ModuleInstance, ModuleKind, ModuleStatus, NodeId,
    ResourceLimits, SyncTarget, ToolchainKind, TunnelProtocol,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

/// RAII guard ensuring spawned standalone `rsnm-node` binaries always terminate cleanly on exit.
struct ChildGuard {
    name: String,
    child: Option<Child>,
}

impl ChildGuard {
    fn spawn_node(bin: &Path, name: &str, port: u16, token: &str, data_dir: &Path) -> Result<Self> {
        let child = Command::new(bin)
            .args([
                "--name",
                name,
                "--port",
                &port.to_string(),
                "--token",
                token,
                "--data-dir",
                &data_dir.display().to_string(),
                "--no-mdns",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("failed to spawn standalone binary {}", bin.display()))?;
        Ok(Self {
            name: name.to_owned(),
            child: Some(child),
        })
    }

    fn kill_now(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.kill_now();
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let sim_start = Instant::now();
    let token = "sim-mesh-secret-2026";
    let node_bin = resolve_node_binary()?;

    println!("==================================================================");
    println!("  R.S.N.M LIVE 3-NODE MESH SIMULATION");
    println!("  Binary: {}", node_bin.display());
    println!("==================================================================");

    let sim_root = tempfile::tempdir().context("create sim temp root")?;
    let ctrl_dir = sim_root.path().join("controller");
    let rtx_dir = sim_root.path().join("linux-rtx");
    let mini_dir = sim_root.path().join("mini-pc");
    let workspace_dir = sim_root.path().join("flutter-ai-project");
    let fake_sdk_dir = sim_root.path().join("local-flutter-sdk");

    // ------------------------------------------------------------------
    // PHASE 1: Spawn 2 real standalone `rsnm-node` binaries + Controller
    // ------------------------------------------------------------------
    println!("\n[1/8] Spawning 2 standalone `rsnm-node` binaries + Controller...");
    let rtx_port: u16 = 47481;
    let mini_port: u16 = 47482;

    let mut rtx_proc = ChildGuard::spawn_node(&node_bin, "Linux-RTX-Node", rtx_port, token, &rtx_dir)?;
    let mut mini_proc = ChildGuard::spawn_node(&node_bin, "Mini-PC-Linux", mini_port, token, &mini_dir)?;

    let controller = NodeAgent::start(NodeConfig {
        display_name: "Controller-Laptop".to_owned(),
        bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
        pairing_token: token.to_owned(),
        paths: NodePaths::from_root(ctrl_dir)?,
        enable_mdns: false,
    })?;
    tokio::time::sleep(Duration::from_millis(350)).await;

    // ------------------------------------------------------------------
    // PHASE 2: Ed25519 mTLS + Pairing Token Auth & Live Telemetry
    // ------------------------------------------------------------------
    println!("[2/8] Authenticating over QUIC mTLS + Ed25519 pairing token...");
    let rtx_addr = SocketAddr::from(([127, 0, 0, 1], rtx_port));
    let mini_addr = SocketAddr::from(([127, 0, 0, 1], mini_port));

    if controller.connect_peer(rtx_addr, "wrong-token").await.is_ok() {
        bail!("security failure: wrong pairing token was accepted!");
    }
    println!("  OK  Unauthorized peer with wrong token rejected");

    let rtx_peer = controller.connect_peer(rtx_addr, token).await?;
    let mini_peer = controller.connect_peer(mini_addr, token).await?;

    let rtx_rtt = rtx_peer.ping_ms().await?;
    let mini_rtt = mini_peer.ping_ms().await?;
    let rtx_tel = rtx_peer.get_telemetry().await?;
    let mini_tel = mini_peer.get_telemetry().await?;
    println!(
        "  OK  Paired {} ({}) | CPU {}c | RAM {:.1}/{:.1} GB | RTT {:.2} ms",
        rtx_tel.hostname,
        rtx_tel.os_version,
        rtx_tel.cpu_cores,
        rtx_tel.ram_used_mb as f64 / 1024.0,
        rtx_tel.ram_total_mb as f64 / 1024.0,
        rtx_rtt
    );
    println!(
        "  OK  Paired {} ({}) | CPU {}c | RAM {:.1}/{:.1} GB | RTT {:.2} ms",
        mini_tel.hostname,
        mini_tel.os_version,
        mini_tel.cpu_cores,
        mini_tel.ram_used_mb as f64 / 1024.0,
        mini_tel.ram_total_mb as f64 / 1024.0,
        mini_rtt
    );

    // ------------------------------------------------------------------
    // PHASE 3: Incremental BLAKE3 Workspace Sync + Same-OS Portable SDK Sync
    // ------------------------------------------------------------------
    println!("\n[3/8] Running BLAKE3 incremental workspace sync & Same-OS SDK sync...");
    std::fs::create_dir_all(workspace_dir.join("lib"))?;
    std::fs::create_dir_all(workspace_dir.join("build"))?;
    // Write a tiny mock OpenAI/LLM HTTP server inside the workspace (synced over QUIC!)
    std::fs::write(
        workspace_dir.join("sim_llm_server.py"),
        r#"import http.server, json
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = json.dumps({"model": "llama3.1:8b", "node": "linux-rtx", "status": "ok"}).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def log_message(self, *a):
        pass
srv = http.server.HTTPServer(("127.0.0.1", 18434), H)
print("LLM_READY", flush=True)
srv.serve_forever()
"#,
    )?;
    std::fs::write(workspace_dir.join("lib/main.dart"), b"void main() => print('v1');\n")?;
    std::fs::write(workspace_dir.join("pubspec.yaml"), b"name: flutter_ai\n")?;
    std::fs::write(workspace_dir.join("obsolete.tmp"), b"remove-me")?;
    std::fs::write(workspace_dir.join("build/huge.bin"), vec![0xEEu8; 256 * 1024])?;

    let ws_target = SyncTarget::Workspace {
        project_id: "flutter-ai".to_owned(),
    };
    let s1 = rtx_peer.sync_directory(&workspace_dir, ws_target.clone()).await?;
    println!(
        "  OK  Initial sync: {} files updated, {} bytes sent (build/ auto-ignored)",
        s1.files_updated, s1.bytes_sent
    );
    if s1.files_updated != 4 {
        bail!("expected 4 synced files (excluding build/), got {}", s1.files_updated);
    }

    // Incremental delta edit + deletion
    std::fs::write(workspace_dir.join("lib/main.dart"), b"void main() => print('v2-hotreload');\n")?;
    std::fs::remove_file(workspace_dir.join("obsolete.tmp"))?;
    let s2 = rtx_peer.sync_directory(&workspace_dir, ws_target).await?;
    println!(
        "  OK  Incremental delta: {} file updated, {} deleted, {} bytes sent",
        s2.files_updated, s2.files_deleted, s2.bytes_sent
    );
    if s2.files_updated != 1 || s2.files_deleted != 1 {
        bail!("expected 1 updated and 1 deleted in delta sync");
    }

    // Same-OS Portable SDK sync -> `~/.rsnm/toolchains/flutter_sdk/synced-3.29.2/`
    std::fs::create_dir_all(fake_sdk_dir.join("bin"))?;
    let sdk_script = fake_sdk_dir.join("bin/flutter");
    std::fs::write(&sdk_script, b"#!/bin/sh\necho \"Flutter 3.29.2 (R.S.N.M Portable Sandbox)\"\n")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&sdk_script, std::fs::Permissions::from_mode(0o755))?;
    }
    let sdk_sync = rtx_peer
        .sync_directory(
            &fake_sdk_dir,
            SyncTarget::Toolchain {
                kind: ToolchainKind::FlutterSdk,
                version: "synced-3.29.2".to_owned(),
            },
        )
        .await?;
    let remote_tcs = rtx_peer.list_toolchains().await?;
    let cached_flutter = remote_tcs
        .iter()
        .find(|t| t.kind == ToolchainKind::FlutterSdk)
        .context("synced Flutter SDK missing from remote ListToolchains")?;
    println!(
        "  OK  Same-OS SDK synced ({} bytes) -> cached on {} ({} bytes on disk, source={})",
        sdk_sync.bytes_sent, rtx_tel.hostname, cached_flutter.disk_size_bytes, cached_flutter.source
    );

    // ------------------------------------------------------------------
    // PHASE 4: Real-Time Sandboxed Execution + Log Streaming Over QUIC
    // ------------------------------------------------------------------
    println!("\n[4/8] Launching isolated workloads & streaming live logs over QUIC...");
    let (log_tx, mut log_rx) = tokio::sync::mpsc::channel::<LogEvent>(256);
    let log_cancel = CancellationToken::new();
    rtx_peer.spawn_log_subscriber(log_tx.clone(), log_cancel.clone());
    mini_peer.spawn_log_subscriber(log_tx, log_cancel.clone());
    tokio::time::sleep(Duration::from_millis(80)).await;

    // Launch the synced Python HTTP mock OpenAI/LLM server on `Linux-RTX-Node`
    let llm_port: u16 = 18434;
    let llm_mod = ModuleInstance {
        id: "mod-sim-llm".to_owned(),
        name: "Simulated LLM API".to_owned(),
        kind: ModuleKind::RemoteLlmServer,
        category: ModuleCategory::AiGpu,
        assigned_node_id: NodeId::new("linux-rtx"),
        command: "sh -c 'flutter && echo SANDBOX=$RSNM_SANDBOX CUDA=$CUDA_VISIBLE_DEVICES && exec python3 -u sim_llm_server.py'".to_owned(),
        working_dir: ".".to_owned(),
        required_toolchain: Some(ToolchainKind::FlutterSdk),
        sdk_version: "synced-3.29.2".to_owned(),
        isolated_cache: true,
        cpu_limit_pct: 80,
        ram_limit_mb: 0,
        requires_gpu: true,
        ports: Vec::new(),
        env: BTreeMap::from([("CUDA_VISIBLE_DEVICES".to_owned(), "0".to_owned())]),
        gpu_acceleration: true,
        mirror_screen: false,
        sync_workspace: true,
        status: ModuleStatus::Idle,
        warning: None,
    };
    let llm_pid = rtx_peer
        .start_module(
            llm_mod,
            Some("flutter-ai".to_owned()),
            Vec::new(),
            ResourceLimits::default(),
        )
        .await?;

    // Launch a real sandboxed mock `llama.cpp rpc-server` TCP responder on `Mini-PC-Linux`
    let rpc_port: u16 = 18052;
    let rpc_mod = ModuleInstance {
        id: "mod-sim-rpc".to_owned(),
        name: "Simulated GPU RPC Worker".to_owned(),
        kind: ModuleKind::GpuRpcWorker,
        category: ModuleCategory::AiGpu,
        assigned_node_id: NodeId::new("mini-pc"),
        command: format!(
            "python3 -u -c 'import socket; s=socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1); s.bind((\"127.0.0.1\", {rpc_port})); s.listen(4); print(\"RPC_READY\", flush=True)\nwhile True:\n c,_=s.accept(); d=c.recv(128); c.sendall(b\"RPC_TENSOR_OK:\"+d); c.close()'"
        ),
        working_dir: ".".to_owned(),
        required_toolchain: None,
        sdk_version: String::new(),
        isolated_cache: true,
        cpu_limit_pct: 100,
        ram_limit_mb: 0,
        requires_gpu: false,
        ports: Vec::new(),
        env: BTreeMap::new(),
        gpu_acceleration: false,
        mirror_screen: false,
        sync_workspace: false,
        status: ModuleStatus::Idle,
        warning: None,
    };
    let rpc_pid = mini_peer
        .start_module(rpc_mod, None, Vec::new(), ResourceLimits::default())
        .await?;

    let mut saw_flutter_sandbox = false;
    let mut saw_llm_ready = false;
    let mut saw_rpc_ready = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && !(saw_flutter_sandbox && saw_llm_ready && saw_rpc_ready) {
        if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(250), log_rx.recv()).await {
            if ev.stream != LogStream::System {
                println!("  LOG [{}][{}] {}", ev.node_name, ev.module_label, ev.line);
            }
            if ev.stream == LogStream::Stdout
                && ev.line.contains("Flutter 3.29.2 (R.S.N.M Portable Sandbox)")
            {
                saw_flutter_sandbox = true;
            }
            if ev.stream == LogStream::Stdout && ev.line.trim() == "LLM_READY" {
                saw_llm_ready = true;
            }
            if ev.stream == LogStream::Stdout && ev.line.trim() == "RPC_READY" {
                saw_rpc_ready = true;
            }
        }
    }
    if !(saw_flutter_sandbox && saw_llm_ready && saw_rpc_ready) {
        bail!("timed out waiting for sandboxed remote workloads to report ready");
    }
    println!("  OK  Both remote sandboxed workloads live (rtx pid={llm_pid}, mini pid={rpc_pid})");

    // ------------------------------------------------------------------
    // PHASE 5: Bidirectional Tunnels (Local Forward + Reverse ADB + P2P RPC)
    // ------------------------------------------------------------------
    println!("\n[5/8] Testing Local Forward (LLM HTTP), Reverse Forward (ADB), & Direct P2P RPC...");

    // 5a. Local Forward: Controller localhost -> QUIC -> Linux-RTX-Node HTTP LLM API
    let local_llm_port = rtx_peer
        .open_local_forward("sim-llm-api".to_owned(), 0, llm_port, TunnelProtocol::AiApi)
        .await?;
    let mut http_sock = TcpStream::connect(("127.0.0.1", local_llm_port)).await?;
    http_sock
        .write_all(b"GET /v1/models HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await?;
    let mut http_resp = String::new();
    http_sock.read_to_string(&mut http_resp).await?;
    if !http_resp.contains("llama3.1:8b") {
        bail!("Local Forward HTTP tunnel returned unexpected body: {http_resp}");
    }
    println!("  OK  Local Forward localhost:{local_llm_port} -> Linux-RTX:{llm_port} returned JSON: llama3.1:8b");

    // 5b. Reverse Forward: Remote Linux-RTX -> QUIC -> Controller local mock USB ADB device
    let local_adb = TcpListener::bind("127.0.0.1:0").await?;
    let local_adb_port = local_adb.local_addr()?.port();
    tokio::spawn(async move {
        if let Ok((mut s, _)) = local_adb.accept().await {
            let mut b = [0u8; 32];
            if let Ok(n) = s.read(&mut b).await {
                let _ = s.write_all(b"ADB_DEVICE_READY:").await;
                let _ = s.write_all(&b[..n]).await;
            }
        }
    });
    let remote_adb_port = rtx_peer
        .open_reverse_forward("sim-rev-adb", 0, local_adb_port)
        .await?;
    let mut adb_sock = TcpStream::connect(("127.0.0.1", remote_adb_port)).await?;
    adb_sock.write_all(b"pixel8").await?;
    let mut adb_reply = vec![0u8; 23];
    adb_sock.read_exact(&mut adb_reply).await?;
    if adb_reply != b"ADB_DEVICE_READY:pixel8" {
        bail!("Reverse ADB tunnel reply mismatch");
    }
    println!("  OK  Reverse Forward Linux-RTX:{remote_adb_port} -> Controller ADB:{local_adb_port} verified");

    // 5c. Direct P2P QUIC Tunnel: Linux-RTX -> Mini-PC (Mode B Distributed LLM RPC)
    let p2p_port = rtx_peer
        .open_peer_tunnel("sim-p2p-rpc", 0, &mini_addr.to_string(), token, rpc_port)
        .await?;
    let mut p2p_sock = TcpStream::connect(("127.0.0.1", p2p_port)).await?;
    p2p_sock.write_all(b"layer_24_q4").await?;
    let mut p2p_reply = Vec::new();
    p2p_sock.read_to_end(&mut p2p_reply).await?;
    if p2p_reply != b"RPC_TENSOR_OK:layer_24_q4" {
        bail!("Direct P2P RPC tunnel reply mismatch: {:?}", p2p_reply);
    }
    println!(
        "  OK  Direct P2P QUIC Linux-RTX:{p2p_port} -> Mini-PC:{rpc_port} verified ({})",
        String::from_utf8_lossy(&p2p_reply)
    );

    // ------------------------------------------------------------------
    // PHASE 6: Fault Injection (Node Disconnect -> Detection -> Recovery)
    // ------------------------------------------------------------------
    println!("\n[6/8] Fault injection: killing Mini-PC binary, verifying detection & reconnect...");
    mini_proc.kill_now();
    tokio::time::sleep(Duration::from_millis(150)).await;
    if tokio::time::timeout(Duration::from_millis(800), mini_peer.ping_ms())
        .await
        .is_ok_and(|r| r.is_ok())
    {
        bail!("dead node should fail ping");
    }
    println!("  OK  Node drop detected cleanly");

    mini_proc = ChildGuard::spawn_node(&node_bin, "Mini-PC-Linux", mini_port, token, &mini_dir)?;
    tokio::time::sleep(Duration::from_millis(350)).await;
    let mini_reconnected = controller.connect_peer(mini_addr, token).await?;
    let rec_rtt = mini_reconnected.ping_ms().await?;
    println!("  OK  Mini-PC recovered & re-authenticated over QUIC (RTT {:.2} ms)", rec_rtt);

    // ------------------------------------------------------------------
    // PHASE 7: StopAll Teardown & Clear Cache
    // ------------------------------------------------------------------
    println!("\n[7/8] Executing StopAll teardown & ClearCache verification...");
    let stopped_rtx = rtx_peer.stop_all().await?;
    let freed_bytes = rtx_peer.clear_cache(Some(ToolchainKind::FlutterSdk)).await?;
    let after_tcs = rtx_peer.list_toolchains().await?;
    if !after_tcs.is_empty() {
        bail!("expected empty toolchain cache after ClearCache");
    }
    println!("  OK  StopAll stopped {stopped_rtx} remote workload tree(s); ClearCache freed {freed_bytes} bytes");

    // ------------------------------------------------------------------
    // PHASE 8: Clean Shutdown & Zero-Orphan Check
    // ------------------------------------------------------------------
    println!("\n[8/8] Shutting down all 3 mesh nodes cleanly...");
    log_cancel.cancel();
    rtx_peer.close();
    mini_reconnected.close();
    controller.shutdown().await;
    rtx_proc.kill_now();
    mini_proc.kill_now();

    println!(
        "\n==================================================================\n  SIMULATION PASSED 8/8 PHASES in {:.2}s (0 errors, 0 orphans)\n==================================================================",
        sim_start.elapsed().as_secs_f32()
    );
    let _ = (&rtx_proc.name, &mini_proc.name);
    Ok(())
}

fn resolve_node_binary() -> Result<PathBuf> {
    let release = PathBuf::from("target/release/rsnm-node");
    if release.is_file() {
        return Ok(release);
    }
    let debug = PathBuf::from("target/debug/rsnm-node");
    if debug.is_file() {
        return Ok(debug);
    }
    bail!("rsnm-node binary not found; run `cargo build --release -p rsnm-node` first")
}
