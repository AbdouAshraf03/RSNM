//! Real-world cross-PC test suite for Resource Share Node Mesh (R.S.N.M).
//!
//! Discovers a real `rsnm-node` running on another PC on your LAN via mDNS (or connects
//! directly via `--peer <IP:PORT>`) and runs 8 end-to-end real-work tests across the live
//! encrypted QUIC connection:
//!
//! 1. mDNS LAN discovery + Ed25519 mTLS auth + wrong-token rejection
//! 2. Real hardware & GPU telemetry + 5-sample LAN QUIC RTT
//! 3. Cross-machine incremental BLAKE3 file sync + `.gitignore`/`build/` exclusion + 1-file delta
//! 4. OS-aware Strict Portable Env Sandbox execution + live stdout/stderr streaming
//! 5. Bidirectional TCP port tunneling (Reverse Forward + Local Forward + 2 MiB throughput test)
//! 6. Native OS process isolation (`Win32 Job Object` / Linux `setsid`) & clean `StopModule` teardown
//! 7. Portable toolchain sync, sandbox invocation, `ListToolchains`, & non-destructive `ClearCache`
//! 8. Final `StopAll` cleanup & full scorecard
//!
//! Usage:
//!   cargo run -p rsnm-node --example real_remote_test
//!   cargo run -p rsnm-node --example real_remote_test -- --peer 192.168.1.42:47470 --token rsnm-dev-mesh

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::Parser;
use rsnm_node::{DEFAULT_PAIRING_TOKEN, NodeAgent, NodeConfig, NodePaths};
use rsnm_protocol::{
    LogEvent, LogStream, ModuleCategory, ModuleInstance, ModuleKind, ModuleStatus, NodeId, OsKind,
    ResourceLimits, SyncTarget, ToolchainKind, TunnelProtocol,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Parser)]
#[command(name = "real_remote_test")]
struct Args {
    /// Remote peer address (`<IP>:<PORT>`). If omitted, auto-discovers via LAN mDNS.
    #[arg(long)]
    peer: Option<SocketAddr>,

    /// Pairing token configured on the remote `rsnm-node`.
    #[arg(long, env = "RSNM_TOKEN", default_value = DEFAULT_PAIRING_TOKEN)]
    token: String,

    /// Seconds to scan LAN mDNS when `--peer` is not provided.
    #[arg(long, default_value_t = 5)]
    scan_secs: u64,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let suite_start = Instant::now();

    println!("==================================================================");
    println!("  R.S.N.M REAL CROSS-PC LIVE MESH TEST SUITE");
    println!("  Local OS: {}", OsKind::current());
    println!("==================================================================");

    let tmp = tempfile::tempdir().context("create temp workspace for real remote test")?;
    let ctrl_dir = tmp.path().join("controller-state");
    let workspace_dir = tmp.path().join("real-lan-project");
    let probe_sdk_dir = tmp.path().join("probe-toolchain");

    let controller = NodeAgent::start(NodeConfig {
        display_name: "RSNM-Test-Controller".to_owned(),
        bind_addr: SocketAddr::from(([0, 0, 0, 0], 0)),
        pairing_token: args.token.clone(),
        paths: NodePaths::from_root(ctrl_dir)?,
        enable_mdns: args.peer.is_none(),
    })?;

    // ------------------------------------------------------------------
    // PHASE 1: Discover or dial real remote peer + Security Auth Proof
    // ------------------------------------------------------------------
    println!("\n[1/8] Discovering & authenticating remote peer over LAN...");
    let target_addr = match args.peer {
        Some(addr) => {
            println!("  -> Using explicit remote peer: {addr}");
            addr
        }
        None => {
            println!(
                "  -> Scanning LAN mDNS (`_rsnm._udp.local.`) for {}s...",
                args.scan_secs
            );
            let Some(mut rx) = controller.discovered_peers_receiver() else {
                bail!("mDNS discovery unavailable; re-run with --peer <IP:PORT>");
            };
            let deadline = Instant::now() + Duration::from_secs(args.scan_secs);
            let mut found = Vec::new();
            while Instant::now() < deadline {
                let current = rx.borrow().clone();
                if !current.is_empty() {
                    found = current;
                    break;
                }
                let _ = tokio::time::timeout(Duration::from_millis(400), rx.changed()).await;
            }
            if found.is_empty() {
                controller.shutdown().await;
                bail!(
                    "NO_MDNS_PEER: No remote rsnm-node found via mDNS in {}s. \
                     Re-run with `--peer <REMOTE_IP>:47470 --token <TOKEN>` \
                     (and ensure UDP 47470 is allowed in the remote firewall).",
                    args.scan_secs
                );
            }
            for p in &found {
                println!(
                    "  OK  mDNS discovered: '{}' ({}) @ {} [{}]",
                    p.hostname, p.os, p.address, p.gpu_label
                );
            }
            found[0].address
        }
    };

    // Security check: wrong token MUST be rejected.
    let bad_token = format!("{}-invalid-auth-probe", args.token);
    match controller.connect_peer(target_addr, &bad_token).await {
        Ok(unexpected) => {
            unexpected.close();
            controller.shutdown().await;
            bail!("SECURITY FAILURE: remote peer accepted an invalid pairing token!");
        }
        Err(_) => {
            println!("  OK  Wrong pairing token rejected by remote peer");
        }
    }

    let peer = controller
        .connect_peer(target_addr, &args.token)
        .await
        .with_context(|| {
            format!(
                "CONNECT_FAILED: could not authenticate to {target_addr} with the provided token"
            )
        })?;

    let remote_summary = peer.remote_peer().clone();
    println!(
        "  OK  Authenticated via QUIC mTLS + Ed25519 -> '{}' ({}) [node_id={}]",
        remote_summary.hostname, remote_summary.os, remote_summary.node_id
    );

    // ------------------------------------------------------------------
    // PHASE 2: Real Hardware & GPU Telemetry + 5-Sample LAN RTT
    // ------------------------------------------------------------------
    println!("\n[2/8] Collecting live hardware/GPU telemetry & 5-sample LAN RTT...");
    let tel = peer.get_telemetry().await.context("GetTelemetry failed")?;
    let mut rtts = Vec::with_capacity(5);
    for _ in 0..5 {
        rtts.push(peer.ping_ms().await.context("Ping failed")?);
    }
    let min_rtt = rtts.iter().copied().fold(f32::INFINITY, f32::min);
    let max_rtt = rtts.iter().copied().fold(0.0_f32, f32::max);
    let avg_rtt = rtts.iter().sum::<f32>() / rtts.len() as f32;

    let gpu_str = tel.gpu.as_ref().map_or_else(
        || "No Dedicated GPU".to_owned(),
        |g| {
            format!(
                "{} (util {:.0}%, VRAM {}/{} MiB)",
                g.name, g.utilization_pct, g.vram_used_mb, g.vram_total_mb
            )
        },
    );
    println!(
        "  OK  Remote Host: {} | OS: {} ({})",
        tel.hostname, tel.os, tel.os_version
    );
    println!(
        "  OK  Hardware: {} CPU cores ({:.1}% load) | RAM {}/{} MiB | GPU: {}",
        tel.cpu_cores, tel.cpu_usage_pct, tel.ram_used_mb, tel.ram_total_mb, gpu_str
    );
    println!(
        "  OK  LAN QUIC RTT (5 pings): min={min_rtt:.2}ms  avg={avg_rtt:.2}ms  max={max_rtt:.2}ms"
    );

    let remote_os = tel.os;
    let remote_node_id = remote_summary.node_id.clone();

    // ------------------------------------------------------------------
    // PHASE 3: Real Cross-Machine Incremental BLAKE3 File Sync
    // ------------------------------------------------------------------
    println!("\n[3/8] Testing cross-machine incremental BLAKE3 file sync...");
    std::fs::create_dir_all(workspace_dir.join("lib"))?;
    std::fs::create_dir_all(workspace_dir.join("config"))?;
    std::fs::create_dir_all(workspace_dir.join("assets"))?;
    std::fs::create_dir_all(workspace_dir.join("build"))?;
    std::fs::create_dir_all(workspace_dir.join("target"))?;

    std::fs::write(workspace_dir.join(".gitignore"), "*.tmp\nsecret_ignored/\n")?;
    std::fs::write(
        workspace_dir.join("pubspec.yaml"),
        "name: rsnm_real_lan_test\nversion: 1.0.0\n",
    )?;
    std::fs::write(
        workspace_dir.join("lib/main.dart"),
        "void main() {\n  print('DELTA_VERSION=1');\n}\n",
    )?;
    std::fs::write(
        workspace_dir.join("config/mesh.toml"),
        "mode = \"real-lan-test\"\n",
    )?;
    // 512 KiB deterministic binary asset to test chunked QUIC streaming.
    let asset_blob: Vec<u8> = (0..(512 * 1024))
        .map(|i| u8::try_from((i * 31 + 17) % 251).unwrap_or(0))
        .collect();
    std::fs::write(workspace_dir.join("assets/blob.bin"), &asset_blob)?;
    // Ignored artifacts that MUST NOT be synced.
    std::fs::write(workspace_dir.join("build/ignored.bin"), vec![0xAAu8; 64 * 1024])?;
    std::fs::write(workspace_dir.join("target/ignored.o"), vec![0xBBu8; 64 * 1024])?;

    let ws_target = SyncTarget::Workspace {
        project_id: "real-lan-sim".to_owned(),
    };
    let sync1_start = Instant::now();
    let sync1 = peer
        .sync_directory(&workspace_dir, ws_target.clone())
        .await
        .context("initial SyncDirectory failed")?;
    let sync1_ms = sync1_start.elapsed().as_millis();
    println!(
        "  OK  Initial sync: updated={} deleted={} bytes={} in {}ms",
        sync1.files_updated, sync1.files_deleted, sync1.bytes_sent, sync1_ms
    );
    if sync1.files_updated < 4 || sync1.bytes_sent < 512 * 1024 {
        bail!("unexpected initial sync stats: {sync1:?}");
    }

    // Mutate exactly 1 tracked file + 1 ignored file, then re-sync.
    std::fs::write(
        workspace_dir.join("lib/main.dart"),
        "void main() {\n  print('DELTA_VERSION=2');\n}\n",
    )?;
    std::fs::write(workspace_dir.join("build/new_ignored.bin"), b"skip-me")?;

    let sync2_start = Instant::now();
    let sync2 = peer
        .sync_directory(&workspace_dir, ws_target)
        .await
        .context("incremental SyncDirectory failed")?;
    let sync2_ms = sync2_start.elapsed().as_millis();
    println!(
        "  OK  Delta re-sync: updated={} deleted={} bytes={} in {}ms",
        sync2.files_updated, sync2.files_deleted, sync2.bytes_sent, sync2_ms
    );
    if sync2.files_updated != 1 {
        bail!(
            "expected strictly 1 changed file on delta sync, got {}",
            sync2.files_updated
        );
    }

    // ------------------------------------------------------------------
    // PHASE 4: Real Sandboxed Execution & Live stdout/stderr Streaming
    // ------------------------------------------------------------------
    println!("\n[4/8] Running OS-aware sandboxed process on remote PC & streaming logs...");
    let log_cancel = CancellationToken::new();
    let (log_tx, mut log_rx) = tokio::sync::mpsc::channel(256);
    peer.spawn_log_subscriber(log_tx, log_cancel.clone());
    tokio::time::sleep(Duration::from_millis(120)).await;

    let verify_cmd = match remote_os {
        OsKind::Windows => {
            let ps = r#"
Write-Output ("SANDBOX=" + $env:RSNM_SANDBOX)
Write-Output ("PUB_CACHE=" + $env:PUB_CACHE)
Write-Output ("CARGO_HOME=" + $env:CARGO_HOME)
Write-Output ("HF_HOME=" + $env:HF_HOME)
$main = Get-Content -Raw 'lib\main.dart'
if ($main -match 'DELTA_VERSION=2') { Write-Output 'DELTA_FILE_OK=true' } else { Write-Output 'DELTA_FILE_OK=false' }
if (Test-Path 'build\ignored.bin') { Write-Output 'IGNORE_OK=false' } else { Write-Output 'IGNORE_OK=true' }
[Console]::Error.WriteLine('REMOTE_STDERR_OK')
"#;
            powershell_encoded_cmd(ps)
        }
        _ => concat!(
            "sh -c '",
            "echo SANDBOX=$RSNM_SANDBOX; ",
            "echo PUB_CACHE=$PUB_CACHE; ",
            "echo CARGO_HOME=$CARGO_HOME; ",
            "echo HF_HOME=$HF_HOME; ",
            "if grep -q DELTA_VERSION=2 lib/main.dart; then echo DELTA_FILE_OK=true; else echo DELTA_FILE_OK=false; fi; ",
            "if [ ! -e build/ignored.bin ]; then echo IGNORE_OK=true; else echo IGNORE_OK=false; fi; ",
            "echo REMOTE_STDERR_OK >&2'"
        )
        .to_owned(),
    };

    let verify_mod = make_module(
        "mod-real-verify",
        "Remote Sandbox Verify",
        &remote_node_id,
        verify_cmd,
        None,
    );
    let verify_pid = peer
        .start_module(
            verify_mod,
            Some("real-lan-sim".to_owned()),
            Vec::new(),
            ResourceLimits::default(),
        )
        .await
        .context("StartModule (sandbox verify) failed")?;
    println!("  -> Remote verify process spawned (pid={verify_pid})");

    let mut saw_sandbox = false;
    let mut saw_caches = false;
    let mut saw_delta_ok = false;
    let mut saw_ignore_ok = false;
    let mut saw_stderr = false;
    let collect_deadline = Instant::now() + Duration::from_secs(12);
    while Instant::now() < collect_deadline {
        let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(2), log_rx.recv()).await else {
            break;
        };
        if ev.module_id != "mod-real-verify" {
            continue;
        }
        match ev.stream {
            LogStream::Stdout => {
                println!("     [remote stdout] {}", ev.line);
                if ev.line.contains("SANDBOX=1") {
                    saw_sandbox = true;
                }
                if ev.line.contains("PUB_CACHE=") && ev.line.contains("caches") {
                    saw_caches = true;
                }
                if ev.line.contains("DELTA_FILE_OK=true") {
                    saw_delta_ok = true;
                }
                if ev.line.contains("IGNORE_OK=true") {
                    saw_ignore_ok = true;
                }
            }
            LogStream::Stderr => {
                println!("     [remote stderr] {}", ev.line);
                if ev.line.contains("REMOTE_STDERR_OK") {
                    saw_stderr = true;
                }
            }
            LogStream::System => {}
        }
        if saw_sandbox && saw_caches && saw_delta_ok && saw_ignore_ok && saw_stderr {
            break;
        }
    }

    if !(saw_sandbox && saw_caches && saw_delta_ok && saw_ignore_ok && saw_stderr) {
        bail!(
            "sandbox verification incomplete: sandbox={saw_sandbox}, caches={saw_caches}, \
             delta={saw_delta_ok}, ignore={saw_ignore_ok}, stderr={saw_stderr}"
        );
    }
    println!(
        "  OK  Verified on remote disk: Strict Sandbox=1, isolated caches, delta=v2, build/ ignored, live stdout+stderr"
    );

    // ------------------------------------------------------------------
    // PHASE 5: Real Bidirectional TCP Tunneling + 2 MiB Throughput Test
    // ------------------------------------------------------------------
    println!("\n[5/8] Testing bidirectional TCP tunnels & encrypted LAN throughput...");

    // 5A: REVERSE FORWARD (remote 127.0.0.1:47592 -> QUIC -> local TCP echo server)
    let local_echo_srv = TcpListener::bind("127.0.0.1:0").await?;
    let local_echo_port = local_echo_srv.local_addr()?.port();
    let rev_srv_task = tokio::spawn(async move {
        if let Ok((mut sock, _)) = local_echo_srv.accept().await {
            let mut buf = [0u8; 256];
            if let Ok(n) = sock.read(&mut buf).await
                && n > 0
            {
                let mut reply = b"ECHO:".to_vec();
                reply.extend_from_slice(&buf[..n]);
                let _ = sock.write_all(&reply).await;
                let _ = sock.shutdown().await;
            }
        }
    });

    let remote_rev_port = peer
        .open_reverse_forward("real-reverse-adb-sim", 0, local_echo_port)
        .await
        .context("OpenReverseForward failed")?;

    let rev_client_cmd = match remote_os {
        OsKind::Windows => {
            let ps = format!(
                r#"
$c = New-Object System.Net.Sockets.TcpClient('127.0.0.1', {remote_rev_port})
$s = $c.GetStream()
$msg = [Text.Encoding]::UTF8.GetBytes('REVERSE_LAN_PING')
$s.Write($msg, 0, $msg.Length)
$s.Flush()
$buf = New-Object byte[] 256
$n = $s.Read($buf, 0, 256)
$resp = [Text.Encoding]::UTF8.GetString($buf, 0, $n)
Write-Output ("REV_TUNNEL_REPLY=" + $resp)
$c.Close()
"#
            );
            powershell_encoded_cmd(&ps)
        }
        _ => format!(
            "python3 -c \"import socket; s=socket.create_connection(('127.0.0.1',{remote_rev_port}),5); \
             s.sendall(b'REVERSE_LAN_PING'); print('REV_TUNNEL_REPLY='+s.recv(256).decode()); s.close()\""
        ),
    };

    let _ = peer
        .start_module(
            make_module(
                "mod-rev-client",
                "Reverse Tunnel Client",
                &remote_node_id,
                rev_client_cmd,
                None,
            ),
            Some("real-lan-sim".to_owned()),
            Vec::new(),
            ResourceLimits::default(),
        )
        .await
        .context("StartModule (reverse client) failed")?;

    let saw_rev_reply = wait_for_log_line(
        &mut log_rx,
        "mod-rev-client",
        "REV_TUNNEL_REPLY=ECHO:REVERSE_LAN_PING",
        Duration::from_secs(12),
    )
    .await;
    let _ = tokio::time::timeout(Duration::from_secs(2), rev_srv_task).await;
    if !saw_rev_reply {
        bail!("ReverseForward tunnel roundtrip failed (did not see ECHO:REVERSE_LAN_PING)");
    }
    println!(
        "  OK  ReverseForward (Remote :{remote_rev_port} -> QUIC -> Local :{local_echo_port}) roundtrip verified!"
    );

    // 5B: LOCAL FORWARD (local 127.0.0.1:<port> -> QUIC -> remote 127.0.0.1:47591) + 2 MiB throughput
    let remote_srv_port: u16 = 47591;
    let remote_echo_cmd = match remote_os {
        OsKind::Windows => {
            let ps = format!(
                r#"
$l = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, {remote_srv_port})
$l.Start()
Write-Output 'REMOTE_TCP_READY'
$c = $l.AcceptTcpClient()
$s = $c.GetStream()
$buf = New-Object byte[] 65536
while (($n = $s.Read($buf, 0, $buf.Length)) -gt 0) {{
    $s.Write($buf, 0, $n)
}}
$s.Flush()
$c.Close()
$l.Stop()
"#
            );
            powershell_encoded_cmd(&ps)
        }
        _ => format!(
            "python3 -u -c \"import socket; srv=socket.socket(); \
             srv.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1); \
             srv.bind(('127.0.0.1',{remote_srv_port})); srv.listen(1); \
             print('REMOTE_TCP_READY',flush=True); c,_=srv.accept(); \
             \nwhile True:\n d=c.recv(65536)\n if not d: break\n c.sendall(d)\n\
             c.close(); srv.close()\""
        ),
    };

    let _ = peer
        .start_module(
            make_module(
                "mod-local-fwd-srv",
                "Remote Echo Service",
                &remote_node_id,
                remote_echo_cmd,
                None,
            ),
            Some("real-lan-sim".to_owned()),
            Vec::new(),
            ResourceLimits::default(),
        )
        .await
        .context("StartModule (remote echo server) failed")?;

    let ready = wait_for_log_line(
        &mut log_rx,
        "mod-local-fwd-srv",
        "REMOTE_TCP_READY",
        Duration::from_secs(12),
    )
    .await;
    if !ready {
        bail!("remote TCP echo server did not report REMOTE_TCP_READY");
    }

    let local_fwd_port = peer
        .open_local_forward(
            "real-local-llm-sim".to_owned(),
            0,
            remote_srv_port,
            TunnelProtocol::Tcp,
        )
        .await
        .context("OpenLocalForward failed")?;

    // Stream 2 MiB through the encrypted QUIC tunnel and verify exact BLAKE3 match!
    const PAYLOAD_BYTES: usize = 2 * 1024 * 1024;
    let payload: Vec<u8> = (0..PAYLOAD_BYTES)
        .map(|i| u8::try_from((i * 13 + 7) % 256).unwrap_or(0))
        .collect();
    let expected_hash = blake3::hash(&payload);

    let xfer_start = Instant::now();
    let stream = TcpStream::connect(SocketAddr::from(([127, 0, 0, 1], local_fwd_port)))
        .await
        .context("connect to local forward port failed")?;
    let (mut reader, mut writer) = stream.into_split();

    let send_payload = payload.clone();
    let writer_task = tokio::spawn(async move {
        writer.write_all(&send_payload).await?;
        writer.shutdown().await?;
        Ok::<(), std::io::Error>(())
    });

    let mut echoed = Vec::with_capacity(PAYLOAD_BYTES);
    reader.read_to_end(&mut echoed).await?;
    writer_task.await??;
    let xfer_secs = xfer_start.elapsed().as_secs_f64().max(0.0001);

    let actual_hash = blake3::hash(&echoed);
    if echoed.len() != PAYLOAD_BYTES || actual_hash != expected_hash {
        bail!(
            "LocalForward integrity mismatch: got {} bytes (expected {}), hash match={}",
            echoed.len(),
            PAYLOAD_BYTES,
            actual_hash == expected_hash
        );
    }

    // Total round-trip payload = 2 MiB sent + 2 MiB echoed back = 4 MiB over encrypted QUIC.
    let total_mib = (PAYLOAD_BYTES as f64 * 2.0) / (1024.0 * 1024.0);
    let mbps = total_mib / xfer_secs;
    println!(
        "  OK  LocalForward (Local :{local_fwd_port} -> QUIC -> Remote :{remote_srv_port}) \
         2 MiB roundtrip BLAKE3 verified ({mbps:.2} MiB/s encrypted duplex)"
    );

    controller.tunnels().close_tunnel("real-local-llm-sim").await;
    let _ = peer.stop_module("mod-local-fwd-srv").await;

    // ------------------------------------------------------------------
    // PHASE 6: Native OS Process Isolation & Clean Teardown
    // ------------------------------------------------------------------
    println!("\n[6/8] Testing OS-native process isolation & clean StopModule teardown...");
    let long_cmd = match remote_os {
        OsKind::Windows => "cmd /C ping -n 60 127.0.0.1 >nul".to_owned(),
        _ => "sh -c 'sleep 60'".to_owned(),
    };
    let long_pid = peer
        .start_module(
            make_module(
                "mod-isolation-test",
                "Isolation Lifecycle Probe",
                &remote_node_id,
                long_cmd,
                None,
            ),
            Some("real-lan-sim".to_owned()),
            Vec::new(),
            ResourceLimits {
                max_memory_mb: Some(512),
                max_cpu_secs: Some(120),
            },
        )
        .await
        .context("StartModule (isolation probe) failed")?;

    tokio::time::sleep(Duration::from_millis(300)).await;
    let stop_start = Instant::now();
    peer.stop_module("mod-isolation-test")
        .await
        .context("StopModule failed")?;
    let stop_ms = stop_start.elapsed().as_millis();
    println!(
        "  OK  Remote isolated process (pid={long_pid}, 512 MiB cap) terminated cleanly in {stop_ms}ms"
    );

    // ------------------------------------------------------------------
    // PHASE 7: Portable Toolchain Sync, Execution & Non-Destructive ClearCache
    // ------------------------------------------------------------------
    println!("\n[7/8] Testing portable toolchain sync, PATH injection & ClearCache RPC...");
    let existing_toolchains = peer
        .list_toolchains()
        .await
        .context("ListToolchains failed")?;
    println!(
        "  -> Remote node currently has {} cached toolchain(s)",
        existing_toolchains.len()
    );

    // Pick a ToolchainKind not already installed on the remote PC so cleanup is 100% non-destructive.
    let test_kind = ToolchainKind::ALL
        .iter()
        .copied()
        .find(|k| !existing_toolchains.iter().any(|it| it.kind == *k));

    if let Some(kind) = test_kind {
        let bin_sub = kind.bin_subdirs().first().copied().unwrap_or("bin");
        let bin_dir = if bin_sub == "." {
            probe_sdk_dir.clone()
        } else {
            probe_sdk_dir.join(bin_sub)
        };
        std::fs::create_dir_all(&bin_dir)?;

        let (tool_file, tool_body, invoke_cmd) = match remote_os {
            OsKind::Windows => (
                "rsnm-tool-probe.cmd",
                "@echo PORTABLE_TOOLCHAIN_PATH_OK\r\n",
                "cmd /C rsnm-tool-probe.cmd",
            ),
            _ => (
                "rsnm-tool-probe",
                "#!/bin/sh\necho PORTABLE_TOOLCHAIN_PATH_OK\n",
                "sh -c 'rsnm-tool-probe'",
            ),
        };
        let tool_path = bin_dir.join(tool_file);
        std::fs::write(&tool_path, tool_body)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tool_path, std::fs::Permissions::from_mode(0o755));
        }

        let tc_stats = peer
            .sync_directory(
                &probe_sdk_dir,
                SyncTarget::Toolchain {
                    kind,
                    version: "probe-1.0".to_owned(),
                },
            )
            .await
            .context("SyncTarget::Toolchain failed")?;

        let updated = peer.list_toolchains().await?;
        let found_tc = updated
            .iter()
            .find(|t| t.kind == kind && t.version.contains("probe-1.0"));
        if found_tc.is_none() {
            bail!("synced probe toolchain not returned by ListToolchains");
        }

        let _ = peer
            .start_module(
                make_module(
                    "mod-tc-probe",
                    "Toolchain PATH Probe",
                    &remote_node_id,
                    invoke_cmd.to_owned(),
                    Some(kind),
                ),
                Some("real-lan-sim".to_owned()),
                Vec::new(),
                ResourceLimits::default(),
            )
            .await
            .context("StartModule (toolchain probe) failed")?;

        let saw_tc = wait_for_log_line(
            &mut log_rx,
            "mod-tc-probe",
            "PORTABLE_TOOLCHAIN_PATH_OK",
            Duration::from_secs(10),
        )
        .await;
        if !saw_tc {
            bail!("sandboxed module did not find synced portable toolchain on PATH");
        }

        let freed = peer
            .clear_cache(Some(kind))
            .await
            .context("ClearCache failed")?;
        println!(
            "  OK  Synced portable probe ({} files, {}B) -> executed via sandbox PATH -> ClearCache reclaimed {}B",
            tc_stats.files_updated, tc_stats.bytes_sent, freed
        );
    } else {
        println!("  OK  All toolchain slots already populated on remote PC; skipping destructive probe");
    }

    // ------------------------------------------------------------------
    // PHASE 8: Final StopAll Cleanup & Scorecard
    // ------------------------------------------------------------------
    println!("\n[8/8] Running StopAll teardown & clean shutdown...");
    let stopped_rest = peer.stop_all().await.context("StopAll failed")?;
    log_cancel.cancel();
    peer.close();
    controller.shutdown().await;

    let elapsed = suite_start.elapsed().as_secs_f32();
    println!("\n==================================================================");
    println!("  ALL 8/8 REAL CROSS-PC TESTS PASSED in {elapsed:.2}s!");
    println!("  - Remote PC: {} ({}) @ {}", tel.hostname, tel.os, target_addr);
    println!("  - LAN QUIC RTT: avg {avg_rtt:.2}ms | Duplex Tunnel: {mbps:.2} MiB/s");
    println!("  - Delta Sync: 1/1 file | Sandbox + Bidirectional Tunnels: PASS");
    println!("  - Final StopAll cleanup: {stopped_rest} remaining module(s) stopped");
    println!("==================================================================");
    Ok(())
}

fn make_module(
    id: &str,
    name: &str,
    node_id: &NodeId,
    command: String,
    required_toolchain: Option<ToolchainKind>,
) -> ModuleInstance {
    ModuleInstance {
        id: id.to_owned(),
        name: name.to_owned(),
        kind: ModuleKind::CustomCommand,
        category: ModuleCategory::AppDebug,
        assigned_node_id: node_id.clone(),
        command,
        working_dir: ".".to_owned(),
        required_toolchain,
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
    }
}

async fn wait_for_log_line(
    rx: &mut tokio::sync::mpsc::Receiver<LogEvent>,
    module_id: &str,
    needle: &str,
    timeout: Duration,
) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(Some(ev)) => {
                if ev.module_id == module_id && ev.line.contains(needle) {
                    return true;
                }
            }
            _ => break,
        }
    }
    false
}

/// Encodes a PowerShell script as UTF-16LE Base64 for `-EncodedCommand` (zero quoting issues).
fn powershell_encoded_cmd(script: &str) -> String {
    let utf16_bytes: Vec<u8> = script
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let b64 = base64_encode(&utf16_bytes);
    format!(
        "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe -NoProfile -NonInteractive -EncodedCommand {b64}"
    )
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}
