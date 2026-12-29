//! End-to-end loopback QUIC integration tests for R.S.N.M mesh auth, sync, tunnels,
//! process-tree isolation, 3-node P2P AI RPC, and debounced file watching.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::time::Duration;

use rsnm_node::{NodeAgent, NodeConfig, NodePaths, spawn_workspace_watcher};
use rsnm_protocol::{
    LogEvent, LogStream, ModuleCategory, ModuleInstance, ModuleKind, ModuleStatus, NodeId,
    ResourceLimits, SyncTarget, ToolchainKind, TunnelProtocol,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

async fn spawn_test_node(name: &str, token: &str) -> (NodeAgent, tempfile::TempDir) {
    let Ok(tmp) = tempfile::tempdir() else {
        panic!("tempdir should succeed");
    };
    let Ok(paths) = NodePaths::from_root(tmp.path().to_path_buf()) else {
        panic!("paths should init");
    };
    let cfg = NodeConfig {
        display_name: name.to_owned(),
        bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
        pairing_token: token.to_owned(),
        paths,
        enable_mdns: false,
    };
    let Ok(agent) = NodeAgent::start(cfg) else {
        panic!("node agent should start");
    };
    (agent, tmp)
}

#[tokio::test]
async fn quic_mtls_pairing_auth_and_telemetry_roundtrip() {
    let (node_a, _tmp_a) = spawn_test_node("controller-pc", "mesh-secret-42").await;
    let (node_b, _tmp_b) = spawn_test_node("worker-pc", "mesh-secret-42").await;

    // Invalid token must be rejected.
    let bad = node_a.connect_peer(node_b.local_addr(), "wrong-token").await;
    assert!(bad.is_err(), "wrong pairing token must fail auth");

    // Valid token succeeds and returns live hardware telemetry.
    let Ok(peer) = node_a
        .connect_peer(node_b.local_addr(), "mesh-secret-42")
        .await
    else {
        panic!("valid pairing token must authenticate");
    };
    assert_eq!(peer.remote_peer().hostname, "worker-pc");

    let Ok(rtt) = peer.ping_ms().await else {
        panic!("ping rpc should succeed");
    };
    assert!(rtt >= 0.0);

    let Ok(tel) = peer.get_telemetry().await else {
        panic!("telemetry rpc should succeed");
    };
    assert_eq!(tel.hostname, "worker-pc");
    assert!(tel.cpu_cores >= 1);
    assert!(tel.ram_total_mb > 0);

    peer.close();
    node_a.shutdown().await;
    node_b.shutdown().await;
}

#[tokio::test]
async fn incremental_workspace_and_same_os_sdk_sync_over_quic() {
    let (node_a, _tmp_a) = spawn_test_node("pc-a", "sync-token").await;
    let (node_b, tmp_b) = spawn_test_node("pc-b", "sync-token").await;

    let Ok(peer) = node_a.connect_peer(node_b.local_addr(), "sync-token").await else {
        panic!("peer connect failed");
    };

    // 1. Workspace incremental sync: initial + modify + delete.
    let Ok(ws_src) = tempfile::tempdir() else {
        panic!("ws tempdir failed");
    };
    assert!(std::fs::create_dir_all(ws_src.path().join("lib")).is_ok());
    assert!(std::fs::write(ws_src.path().join("lib/main.dart"), b"void main() {}").is_ok());
    assert!(std::fs::write(ws_src.path().join("README.md"), b"v1").is_ok());
    assert!(std::fs::write(ws_src.path().join("stale.txt"), b"delete-me").is_ok());

    let target = SyncTarget::Workspace {
        project_id: "flutter-ai".to_owned(),
    };
    let Ok(stats1) = peer.sync_directory(ws_src.path(), target.clone()).await else {
        panic!("initial sync failed");
    };
    assert_eq!(stats1.files_updated, 3);
    assert_eq!(stats1.files_deleted, 0);

    // Mutate 1 file, delete 1 file, leave main.dart unchanged.
    assert!(std::fs::write(ws_src.path().join("README.md"), b"v2-updated").is_ok());
    assert!(std::fs::remove_file(ws_src.path().join("stale.txt")).is_ok());

    let Ok(stats2) = peer.sync_directory(ws_src.path(), target).await else {
        panic!("delta sync failed");
    };
    assert_eq!(stats2.files_updated, 1);
    assert_eq!(stats2.files_deleted, 1);

    let remote_ws = tmp_b.path().join("workspaces/flutter-ai");
    assert_eq!(
        std::fs::read_to_string(remote_ws.join("README.md"))
            .ok()
            .as_deref(),
        Some("v2-updated")
    );
    assert!(!remote_ws.join("stale.txt").exists());

    // 2. Same-OS SDK folder sync into `~/.rsnm/toolchains/`.
    let Ok(sdk_src) = tempfile::tempdir() else {
        panic!("sdk tempdir failed");
    };
    assert!(std::fs::create_dir_all(sdk_src.path().join("bin")).is_ok());
    let fake_flutter = sdk_src.path().join("bin/flutter");
    assert!(std::fs::write(&fake_flutter, b"#!/bin/sh\necho flutter-synced\n").is_ok());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&fake_flutter, std::fs::Permissions::from_mode(0o755));
    }

    let sdk_target = SyncTarget::Toolchain {
        kind: ToolchainKind::FlutterSdk,
        version: "synced-3.29.2".to_owned(),
    };
    let Ok(sdk_stats) = peer.sync_directory(sdk_src.path(), sdk_target).await else {
        panic!("same-os sdk sync failed");
    };
    assert_eq!(sdk_stats.files_updated, 1);

    let remote_sdk_bin = tmp_b
        .path()
        .join("toolchains/flutter_sdk/synced-3.29.2/bin/flutter");
    assert!(remote_sdk_bin.is_file());

    peer.close();
    node_a.shutdown().await;
    node_b.shutdown().await;
}

#[tokio::test]
async fn bidirectional_local_and_reverse_tcp_tunnels_over_quic() {
    let (node_a, _tmp_a) = spawn_test_node("controller", "tun-token").await;
    let (node_b, _tmp_b) = spawn_test_node("remote-gpu", "tun-token").await;

    let Ok(peer) = node_a.connect_peer(node_b.local_addr(), "tun-token").await else {
        panic!("connect failed");
    };

    // Start a TCP echo server simulating a service on PC B (e.g. LLM API or Emulator ADB).
    let Ok(echo_b) = TcpListener::bind("127.0.0.1:0").await else {
        panic!("bind echo_b failed");
    };
    let Ok(echo_b_addr) = echo_b.local_addr() else {
        panic!("local_addr failed");
    };
    tokio::spawn(async move {
        if let Ok((mut sock, _)) = echo_b.accept().await {
            let mut buf = [0u8; 64];
            if let Ok(n) = sock.read(&mut buf).await {
                let _ = sock.write_all(&buf[..n]).await;
            }
        }
    });

    // Test 1: Local Forward (PC A localhost -> QUIC -> PC B echo server).
    let Ok(local_port) = peer
        .open_local_forward(
            "tun-local-echo".to_owned(),
            0,
            echo_b_addr.port(),
            TunnelProtocol::AiApi,
        )
        .await
    else {
        panic!("open_local_forward failed");
    };

    let Ok(mut client) = TcpStream::connect(("127.0.0.1", local_port)).await else {
        panic!("connect to local tunnel failed");
    };
    assert!(client.write_all(b"hello-local-forward").await.is_ok());
    let mut reply = [0u8; 19];
    assert!(client.read_exact(&mut reply).await.is_ok());
    assert_eq!(&reply, b"hello-local-forward");

    // Test 2: Reverse Forward (PC B localhost -> QUIC -> PC A local ADB/phone echo server).
    let Ok(echo_a) = TcpListener::bind("127.0.0.1:0").await else {
        panic!("bind echo_a failed");
    };
    let Ok(echo_a_addr) = echo_a.local_addr() else {
        panic!("local_addr failed");
    };
    tokio::spawn(async move {
        if let Ok((mut sock, _)) = echo_a.accept().await {
            let mut buf = [0u8; 64];
            if let Ok(n) = sock.read(&mut buf).await {
                let _ = sock.write_all(&buf[..n]).await;
            }
        }
    });

    let Ok(remote_bound_port) = peer
        .open_reverse_forward("tun-rev-adb", 0, echo_a_addr.port())
        .await
    else {
        panic!("open_reverse_forward failed");
    };

    let Ok(mut rev_client) = TcpStream::connect(("127.0.0.1", remote_bound_port)).await else {
        panic!("connect to reverse tunnel failed");
    };
    assert!(rev_client.write_all(b"adb-reverse-ok!").await.is_ok());
    let mut rev_reply = [0u8; 15];
    assert!(rev_client.read_exact(&mut rev_reply).await.is_ok());
    assert_eq!(&rev_reply, b"adb-reverse-ok!");

    peer.close();
    node_a.shutdown().await;
    node_b.shutdown().await;
}

#[tokio::test]
async fn remote_module_streams_logs_over_quic_and_terminates_grandchild_tree() {
    let (controller, _tmp_a) = spawn_test_node("controller", "proc-token").await;
    let (worker, tmp_b) = spawn_test_node("linux-worker", "proc-token").await;

    let Ok(peer) = controller
        .connect_peer(worker.local_addr(), "proc-token")
        .await
    else {
        panic!("connect failed");
    };

    let (log_tx, mut log_rx) = tokio::sync::mpsc::channel::<LogEvent>(128);
    let log_cancel = CancellationToken::new();
    peer.spawn_log_subscriber(log_tx, log_cancel.clone());
    tokio::time::sleep(Duration::from_millis(80)).await;

    let pid_file = tmp_b.path().join("grandchild.pid");
    let cmd = format!(
        "sh -c 'sleep 60 & echo $! > \"{}\"; echo STDOUT_OK:$RSNM_SANDBOX; echo STDERR_OK >&2; wait'",
        pid_file.display()
    );

    let module = ModuleInstance {
        id: "mod-remote-tree".to_owned(),
        name: "Remote Tree Test".to_owned(),
        kind: ModuleKind::CustomCommand,
        category: ModuleCategory::PortableRuntime,
        assigned_node_id: NodeId::new("worker"),
        command: cmd,
        working_dir: tmp_b.path().display().to_string(),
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

    let Ok(_pid) = peer
        .start_module(module, None, Vec::new(), ResourceLimits::default())
        .await
    else {
        panic!("start_module RPC failed");
    };

    let mut saw_stdout = false;
    let mut saw_stderr = false;
    for _ in 0..20 {
        if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(2), log_rx.recv()).await {
            if ev.stream == LogStream::Stdout && ev.line.contains("STDOUT_OK:1") {
                saw_stdout = true;
            }
            if ev.stream == LogStream::Stderr && ev.line.contains("STDERR_OK") {
                saw_stderr = true;
            }
            if saw_stdout && saw_stderr {
                break;
            }
        }
    }
    assert!(saw_stdout, "expected real-time stdout over QUIC LogStream");
    assert!(saw_stderr, "expected real-time stderr over QUIC LogStream");

    let grandchild_pid: i32 = std::fs::read_to_string(&pid_file)
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);
    assert!(grandchild_pid > 0, "grandchild sleep pid should be recorded");

    assert!(peer.stop_module("mod-remote-tree").await.is_ok());
    tokio::time::sleep(Duration::from_millis(150)).await;

    #[cfg(target_os = "linux")]
    {
        let proc_path = std::path::PathBuf::from(format!("/proc/{grandchild_pid}"));
        assert!(
            !proc_path.exists(),
            "grandchild process {grandchild_pid} leaked after StopModule!"
        );
    }

    log_cancel.cancel();
    peer.close();
    controller.shutdown().await;
    worker.shutdown().await;
}

#[tokio::test]
async fn three_node_p2p_quic_tunnel_wires_distributed_ai_rpc_workers() {
    let (controller, _t0) = spawn_test_node("controller", "ai-mesh").await;
    let (gpu_master, _t1) = spawn_test_node("gpu-master", "ai-mesh").await;
    let (gpu_worker, _t2) = spawn_test_node("gpu-worker", "ai-mesh").await;

    let Ok(rpc_srv) = TcpListener::bind("127.0.0.1:0").await else {
        panic!("bind mock rpc_srv failed");
    };
    let Ok(rpc_srv_addr) = rpc_srv.local_addr() else {
        panic!("local_addr failed");
    };
    tokio::spawn(async move {
        if let Ok((mut sock, _)) = rpc_srv.accept().await {
            let mut buf = [0u8; 32];
            if let Ok(n) = sock.read(&mut buf).await {
                let _ = sock.write_all(&buf[..n]).await;
            }
        }
    });

    let Ok(master_peer) = controller
        .connect_peer(gpu_master.local_addr(), "ai-mesh")
        .await
    else {
        panic!("connect master failed");
    };

    let Ok(master_rpc_port) = master_peer
        .open_peer_tunnel(
            "p2p-llama-rpc-1",
            0,
            &gpu_worker.local_addr().to_string(),
            "ai-mesh",
            rpc_srv_addr.port(),
        )
        .await
    else {
        panic!("open_peer_tunnel failed");
    };

    let Ok(mut client) = TcpStream::connect(("127.0.0.1", master_rpc_port)).await else {
        panic!("connect to master P2P RPC port failed");
    };
    assert!(client.write_all(b"tensor-layer-chunk").await.is_ok());
    let mut reply = [0u8; 18];
    assert!(client.read_exact(&mut reply).await.is_ok());
    assert_eq!(&reply, b"tensor-layer-chunk");

    master_peer.close();
    controller.shutdown().await;
    gpu_master.shutdown().await;
    gpu_worker.shutdown().await;
}

#[tokio::test]
async fn workspace_watcher_fires_on_source_edit_and_ignores_build_artifacts() {
    let Ok(ws) = tempfile::tempdir() else {
        panic!("tempdir failed");
    };
    assert!(std::fs::create_dir_all(ws.path().join("target")).is_ok());
    assert!(std::fs::create_dir_all(ws.path().join("src")).is_ok());

    let cancel = CancellationToken::new();
    let Ok(mut rx) = spawn_workspace_watcher(ws.path(), cancel.clone()) else {
        panic!("spawn_workspace_watcher failed");
    };

    assert!(std::fs::write(ws.path().join("target/artifact.o"), b"ignored").is_ok());
    let ignored_res = tokio::time::timeout(Duration::from_millis(350), rx.recv()).await;
    assert!(ignored_res.is_err(), "writes in target/ must be ignored");

    assert!(std::fs::write(ws.path().join("src/main.rs"), b"fn main() {}").is_ok());
    let src_res = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await;
    assert!(src_res.is_ok(), "source edit must trigger debounced watcher");

    cancel.cancel();
}
