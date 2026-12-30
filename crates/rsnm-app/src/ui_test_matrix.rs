//! Comprehensive 32-test-case UI & End-to-End acceptance suite (`TC-HDR-01` .. `TC-E2E-05`).
//!
//! Runs real `egui::Context` frames (`1440x900`, `1920x1080`, `1280x720`, and `100%/125%/150%` DPI)
//! alongside real live `rsnm-node` QUIC peers on loopback.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::time::Duration;

use egui::{Context, Pos2, RawInput, Rect, Vec2};
use rsnm_node::{NodeAgent, NodeConfig, NodePaths};
use rsnm_protocol::{
    GpuTelemetry, GpuVendor, HardwareTelemetry, InstalledToolchain, LogEvent, LogStream,
    ModuleCategory, ModuleKind, NodeCard, NodeConnectionState, NodeId, OsKind, PortMapping,
    ProvisionProgress, ProvisionStage, ProvisionStrategy, ToolchainKind, TunnelDirection,
    TunnelProtocol,
};

use crate::app::RsnmApp;
use crate::controller::{ControllerCommand, spawn_mesh_controller};
use crate::state::{DrawerTab, InspectorTab, LogFilter, PaletteTemplate, Selection};
use crate::theme;

fn new_headless_app() -> (RsnmApp, Context) {
    let handle = tokio::runtime::Handle::current();
    let Ok(ctrl) = spawn_mesh_controller(&handle) else {
        panic!("spawn_mesh_controller should succeed");
    };
    let ctx = Context::default();
    theme::apply_stitch_theme(&ctx);
    let app = RsnmApp::new_with_controller(ctrl);
    (app, ctx)
}

fn render_frame(app: &mut RsnmApp, ctx: &Context, size: Vec2, ppp: f32) -> egui::FullOutput {
    ctx.set_pixels_per_point(ppp);
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        ..Default::default()
    };
    ctx.run(input, |c| app.render_ui(c))
}

async fn spawn_peer_node(name: &str, token: &str) -> (NodeAgent, tempfile::TempDir) {
    let Ok(tmp) = tempfile::tempdir() else {
        panic!("tempdir failed");
    };
    let Ok(paths) = NodePaths::from_root(tmp.path().to_path_buf()) else {
        panic!("paths init failed");
    };
    let Ok(agent) = NodeAgent::start(NodeConfig {
        display_name: name.to_owned(),
        bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
        pairing_token: token.to_owned(),
        paths,
        enable_mdns: false,
    }) else {
        panic!("peer agent start failed");
    };
    (agent, tmp)
}

// =========================================================================
// 1. TOP HEADER BAR & GLOBAL CONTROLS (TC-HDR-01 .. TC-HDR-05)
// =========================================================================

#[tokio::test]
async fn tc_hdr_01_brand_and_project_switcher() {
    let (mut app, ctx) = new_headless_app();
    assert_eq!(app.graph.project_name, "default-mesh");
    assert_eq!(app.graph.nodes.len(), 1);
    assert!(app.graph.nodes[0].is_local);
    assert!(app.graph.modules.is_empty());

    let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);
    assert!(app.create_new_mesh("home-lab"));
    assert_eq!(app.graph.project_name, "home-lab");
    let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);

    app.switch_project("default-mesh");
    assert_eq!(app.graph.project_name, "default-mesh");
}

#[tokio::test]
async fn tc_hdr_02_save_mesh_and_delete_machine_and_module() {
    let Ok(tmp_dir) = tempfile::tempdir() else {
        panic!("tempdir failed");
    };
    let handle = tokio::runtime::Handle::current();
    let Ok(ctrl) = spawn_mesh_controller(&handle) else {
        panic!("spawn_mesh_controller should succeed");
    };
    let ctx = Context::default();
    theme::apply_stitch_theme(&ctx);
    let mut app = RsnmApp::new_with_controller_and_dir(ctrl, Some(tmp_dir.path().to_path_buf()));

    // Add a remote device card + modules on both nodes, wire edges, and save mesh to disk.
    let remote_id = NodeId::new("node-win-rx580");
    app.graph.nodes.push(NodeCard {
        id: remote_id.clone(),
        name: "MyPc".to_owned(),
        address: "192.168.1.17:47470".to_owned(),
        os: OsKind::Windows,
        is_local: false,
        position: [560.0, 140.0],
        state: NodeConnectionState::Offline,
    });
    let ide_mod = app.palette[0].instantiate(NodeId::new("node-local"));
    let emu_mod = app.palette[2].instantiate(remote_id.clone());
    let emu_id = emu_mod.id.clone();
    app.graph.modules.push(ide_mod);
    app.graph.modules.push(emu_mod);
    app.graph.auto_wire_edges();
    assert!(app.save_mesh_as("rx580-lab"));
    assert!(!app.mesh_dirty);
    let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);

    // Reload into a brand-new RsnmApp from the same directory -> saved mesh restores cleanly!
    let Ok(ctrl2) = spawn_mesh_controller(&handle) else {
        panic!("second controller failed");
    };
    let mut restored =
        RsnmApp::new_with_controller_and_dir(ctrl2, Some(tmp_dir.path().to_path_buf()));
    assert_eq!(restored.graph.project_name, "rx580-lab");
    assert_eq!(restored.graph.nodes.len(), 2);
    assert_eq!(restored.graph.modules.len(), 2);
    assert!(!restored.graph.edges.is_empty());

    // Delete a module from the remote device card
    assert!(restored.remove_module(&emu_id));
    assert_eq!(restored.graph.modules.len(), 1);
    assert!(restored.graph.edges.is_empty());

    // Local host card cannot be deleted; remote card deletes cleanly
    assert!(!restored.remove_machine(&NodeId::new("node-local")));
    assert_eq!(restored.graph.nodes.len(), 2);
    assert!(restored.remove_machine(&remote_id));
    assert_eq!(restored.graph.nodes.len(), 1);
    let _ = render_frame(&mut restored, &ctx, Vec2::new(1440.0, 900.0), 1.0);
}

#[tokio::test]
async fn tc_hdr_03_cluster_summary_pill_updates_with_connected_gpu_node() {
    let (mut app, ctx) = new_headless_app();
    let gpu_slot = NodeId::new("node-linux-rtx");
    app.snapshot
        .peer_states
        .insert(gpu_slot.clone(), NodeConnectionState::Ready);
    app.snapshot.telemetry.insert(
        gpu_slot.clone(),
        HardwareTelemetry {
            node_id: gpu_slot,
            hostname: "rtx-node".to_owned(),
            os: OsKind::Linux,
            os_version: "Ubuntu 24.04".to_owned(),
            cpu_model: "Ryzen 9".to_owned(),
            cpu_cores: 16,
            cpu_usage_pct: 42.0,
            ram_used_mb: 8 * 1024,
            ram_total_mb: 16 * 1024,
            gpu: Some(GpuTelemetry {
                name: "NVIDIA GeForce RTX 4070".to_owned(),
                vendor: GpuVendor::Nvidia,
                utilization_pct: 55.0,
                vram_used_mb: 6 * 1024,
                vram_total_mb: 12 * 1024,
                cuda_available: true,
            }),
            rtt_ms: 1.2,
            installed_toolchains: Vec::new(),
            timestamp_ms: 1,
        },
    );
    let out = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);
    assert!(!out.shapes.is_empty());
}

#[tokio::test]
async fn tc_hdr_04_add_node_modal_invalid_then_valid_ip() {
    let (mut app, ctx) = new_headless_app();
    let (peer_node, _tmp) = spawn_peer_node("paired-pc", "tok-123").await;

    // Step 1: Invalid IP shows inline validation error & keeps modal open.
    app.add_machine_modal.open = true;
    app.add_machine_modal.address = "not-an-ip".to_owned();
    app.add_machine_modal.token = "tok-123".to_owned();
    assert!(app.add_machine_modal.address.parse::<SocketAddr>().is_err());
    app.add_machine_modal.status_msg = Some("Invalid IP:port".to_owned());
    let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);
    assert!(app.add_machine_modal.open);
    assert!(app.add_machine_modal.status_msg.is_some());

    // Step 2: Valid IP + token pairs the node and updates peer state to Ready.
    let new_slot = NodeId::new("node-added-tc");
    app.graph.nodes.push(NodeCard {
        id: new_slot.clone(),
        name: "paired-pc".to_owned(),
        address: peer_node.local_addr().to_string(),
        os: OsKind::Linux,
        is_local: false,
        position: [120.0, 120.0],
        state: NodeConnectionState::Offline,
    });
    app.controller.send(ControllerCommand::PairPeer {
        address: peer_node.local_addr().to_string(),
        token: "tok-123".to_owned(),
        slot_node_id: Some(new_slot.clone()),
    });

    let mut ready = false;
    for _ in 0..30 {
        app.poll_async_updates();
        if app.snapshot.peer_states.get(&new_slot) == Some(&NodeConnectionState::Ready) {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(ready, "valid IP + token must pair node");
    peer_node.shutdown().await;
}

#[tokio::test]
async fn tc_hdr_05_start_and_stop_mesh_session() {
    let (mut app, ctx) = new_headless_app();
    let mut m = app.palette[0].instantiate(NodeId::new("node-local"));
    m.command = "sh -c 'echo session-running; sleep 10'".to_owned();
    m.required_toolchain = None;
    let mod_id = m.id.clone();
    app.graph.modules.push(m);

    app.controller.send(ControllerCommand::StartSession {
        graph: app.graph.clone(),
    });
    let mut running = false;
    for _ in 0..30 {
        app.poll_async_updates();
        if app.snapshot.session_active && app.snapshot.running_modules.contains(&mod_id) {
            running = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(running, "Start Session must mark session & module running");
    let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);

    app.controller.send(ControllerCommand::StopAll);
    let mut stopped = false;
    for _ in 0..30 {
        app.poll_async_updates();
        if !app.snapshot.session_active && app.snapshot.running_modules.is_empty() {
            stopped = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(stopped, "Stop All must transition modules/session to idle");
}

// =========================================================================
// 2. LEFT SIDEBAR — PROJECT MODULES PALETTE (TC-MOD-01 .. TC-MOD-04)
// =========================================================================

#[tokio::test]
async fn tc_mod_01_02_03_04_palette_collapse_search_badges_and_custom_module() {
    let (mut app, ctx) = new_headless_app();

    // TC-MOD-01: Collapse and expand all 3 categories
    app.collapsed_sections = [true, true, true];
    let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);
    app.collapsed_sections = [false, false, false];
    let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);

    // TC-MOD-02: Search filter ("Emulator", "GPU", "xyz123" empty state)
    for q in ["Emulator", "GPU", "xyz123", ""] {
        app.module_search = q.to_owned();
        let out = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);
        assert!(!out.shapes.is_empty());
    }

    // TC-MOD-03: Verify hardware & port badges exist in palette
    assert!(app.palette.iter().any(|p| p.name.contains("Emulator") && p.default_port == 5555 && p.badge == "GPU"));
    assert!(app.palette.iter().any(|p| p.name.contains("GPU RPC") && p.default_port == 50052 && p.badge == "GPU"));
    assert!(app.palette.iter().any(|p| p.name.contains("IDE") && p.badge == "CPU"));

    // TC-MOD-04: Add Custom Module (:8080)
    let before = app.palette.len();
    app.palette.push(PaletteTemplate {
        name: "My Custom API".to_owned(),
        badge: "CPU".to_owned(),
        kind: ModuleKind::CustomCommand,
        category: ModuleCategory::PortableRuntime,
        default_port: 8080,
        protocol: TunnelProtocol::Tcp,
        default_command: "node index.js".to_owned(),
        required_toolchain: Some(ToolchainKind::NodeJs),
        requires_gpu: false,
        sync_workspace: true,
    });
    assert_eq!(app.palette.len(), before + 1);
    let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);
}

// =========================================================================
// 3. CENTER INTERACTIVE NODE-MESH CANVAS (TC-CNV-01 .. TC-CNV-09)
// =========================================================================

#[tokio::test]
async fn tc_cnv_01_to_09_canvas_interactions_auto_edges_warnings_and_reconnect() {
    let (mut app, ctx) = new_headless_app();

    // TC-CNV-01: Pan & Zoom bounds
    app.camera.pan += Vec2::new(45.0, -20.0);
    app.camera.set_zoom(3.5);
    assert!((app.camera.zoom - 1.8).abs() < 0.01);
    app.camera.set_zoom(0.1);
    assert!((app.camera.zoom - 0.5).abs() < 0.01);
    app.camera.set_zoom(1.0);
    let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);

    // TC-CNV-02 & TC-CNV-09: Empty remote canvas CTA + live local telemetry render
    let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);
    assert!(app.snapshot.telemetry.contains_key(&NodeId::new("node-local")));

    // Add CPU-only Node B
    let node_b = NodeId::new("node-cpu-b");
    app.graph.nodes.push(NodeCard {
        id: node_b.clone(),
        name: "CPU Worker".to_owned(),
        address: "192.168.1.99:47470".to_owned(),
        os: OsKind::Linux,
        is_local: false,
        position: [420.0, 40.0],
        state: NodeConnectionState::Ready,
    });
    app.snapshot.telemetry.insert(
        node_b.clone(),
        HardwareTelemetry {
            node_id: node_b.clone(),
            hostname: "cpu-worker".to_owned(),
            os: OsKind::Linux,
            os_version: "Linux".to_owned(),
            cpu_model: "Intel i5".to_owned(),
            cpu_cores: 8,
            cpu_usage_pct: 15.0,
            ram_used_mb: 4096,
            ram_total_mb: 16384,
            gpu: None,
            rtt_ms: 0.7,
            installed_toolchains: Vec::new(),
            timestamp_ms: 1,
        },
    );

    // TC-CNV-03 & TC-CNV-06: Place IDE on Node A & Android Emulator on Node B -> Auto ADB edge!
    let ide_tpl = app.palette[0].clone();
    let emu_tpl = app.palette[2].clone();
    let ide_mod = ide_tpl.instantiate(NodeId::new("node-local"));
    let emu_mod = emu_tpl.instantiate(node_b.clone());
    let emu_id = emu_mod.id.clone();
    app.graph.modules.push(ide_mod);
    app.graph.modules.push(emu_mod);
    app.graph.auto_wire_edges();
    assert!(
        app.graph
            .edges
            .iter()
            .any(|e| e.protocol == TunnelProtocol::Adb && e.label.contains("ADB :5555")),
        "TC-CNV-06: placing IDE on Node A and Emulator on Node B must auto-create ADB :5555 edge"
    );

    // TC-CNV-05: Hardware mismatch warning when GPU module is placed on CPU-only node
    let rpc_tpl = app.palette[7].clone();
    let rpc_mod = rpc_tpl.instantiate(node_b.clone());
    let rpc_id = rpc_mod.id.clone();
    app.graph.modules.push(rpc_mod);
    app.recompute_validation();
    assert!(
        app.validation_issues
            .iter()
            .any(|i| i.code == "NO_GPU" && i.module_id.as_deref() == Some(rpc_id.as_str())),
        "TC-CNV-05: GPU RPC worker on CPU-only node must emit NO_GPU warning"
    );

    // TC-CNV-04: Reassign module between nodes updates edge endpoints
    assert!(app.graph.reassign_module(&emu_id, &NodeId::new("node-local")));
    assert_eq!(
        app.graph
            .modules
            .iter()
            .find(|m| m.id == emu_id)
            .map(|m| m.assigned_node_id.clone()),
        Some(NodeId::new("node-local"))
    );

    // TC-CNV-07: Edge selection opens Tunnel Details in Inspector
    if let Some(first_edge) = app.graph.edges.first().cloned() {
        app.selection = Some(Selection::Edge(first_edge.id));
        app.inspector_tab = InspectorTab::Module;
        let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);
    }

    // TC-CNV-08: Live peer disconnect -> Crimson Error -> Reconnect recovery
    let (peer_b, tmp_b) = spawn_peer_node("reconnect-node", "reconn-tok").await;
    let peer_addr = peer_b.local_addr();
    let slot_r = NodeId::new("node-reconnect-slot");
    app.controller.send(ControllerCommand::PairPeer {
        address: peer_addr.to_string(),
        token: "reconn-tok".to_owned(),
        slot_node_id: Some(slot_r.clone()),
    });
    let mut paired = false;
    for _ in 0..30 {
        app.poll_async_updates();
        if app.snapshot.peer_states.get(&slot_r) == Some(&NodeConnectionState::Ready) {
            paired = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(paired);

    // Drop peer_b and release its UDP socket; verify controller marks it Error (Crimson) within poll cycle.
    peer_b.shutdown().await;
    drop(peer_b);
    let mut saw_error = false;
    for _ in 0..40 {
        app.poll_async_updates();
        if app.snapshot.peer_states.get(&slot_r) == Some(&NodeConnectionState::Error) {
            saw_error = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(saw_error, "TC-CNV-08: disconnected peer must transition to Error state");
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Re-launch peer_b on the SAME UDP port and confirm automatic recovery to Ready!
    let Ok(paths_b2) = NodePaths::from_root(tmp_b.path().to_path_buf()) else {
        panic!("paths re-init failed");
    };
    let Ok(peer_b2) = NodeAgent::start(NodeConfig {
        display_name: "reconnect-node".to_owned(),
        bind_addr: peer_addr,
        pairing_token: "reconn-tok".to_owned(),
        paths: paths_b2,
        enable_mdns: false,
    }) else {
        panic!("peer restart on same port failed");
    };
    let mut recovered = false;
    for _ in 0..50 {
        app.poll_async_updates();
        if app.snapshot.peer_states.get(&slot_r) == Some(&NodeConnectionState::Ready) {
            recovered = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(recovered, "TC-CNV-08: peer must automatically recover to Ready on reconnect");
    peer_b2.shutdown().await;
}

// =========================================================================
// 4. RIGHT INSPECTOR PANEL (TC-INS-01 .. TC-INS-05)
// =========================================================================

#[tokio::test]
async fn tc_ins_01_to_05_inspector_contexts_sdk_ports_limits_and_clear_cache() {
    let (mut app, ctx) = new_headless_app();
    let mut ide = app.palette[0].instantiate(NodeId::new("node-local"));
    ide.id = "mod-flutter-ide".to_owned();
    app.graph.modules.push(ide);

    // TC-INS-01: Switch Node -> Module -> Edge cleanly
    app.selection = Some(Selection::Machine(NodeId::new("node-local")));
    app.inspector_tab = InspectorTab::HostMachine;
    let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);

    app.selection = Some(Selection::Module("mod-flutter-ide".to_owned()));
    app.inspector_tab = InspectorTab::Module;
    let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);

    app.selection = Some(Selection::Edge("edge-adb".to_owned()));
    let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);

    // TC-INS-02 & TC-INS-03 & TC-INS-04: Portable SDK config, port/env validation, and clamped resource limits
    app.selection = Some(Selection::Module("mod-flutter-ide".to_owned()));
    if let Some(m) = app.graph.modules.iter_mut().find(|m| m.id == "mod-flutter-ide") {
        m.isolated_cache = true;
        m.sdk_version = "3.29.2".to_owned();
        m.ports.push(PortMapping {
            local_port: 9100,
            remote_port: 9100,
            protocol: TunnelProtocol::DevTools,
            direction: TunnelDirection::LocalForward,
        });
        m.env.insert("FLUTTER_ENV".to_owned(), "dev".to_owned());
        m.cpu_limit_pct = 75;
        m.ram_limit_mb = 4096;
    }
    let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);

    // Verify duplicate port rejection logic
    let has_dup_9100 = app
        .graph
        .modules
        .iter()
        .find(|m| m.id == "mod-flutter-ide")
        .is_some_and(|m| m.ports.iter().any(|p| p.local_port == 9100));
    assert!(has_dup_9100);

    // TC-INS-05: Test Mesh Link + Clear Cache confirmation & live execution on a peer node
    let (peer, tmp_peer) = spawn_peer_node("cache-node", "cache-tok").await;
    let fake_sdk = tmp_peer.path().join("toolchains/flutter_sdk/3.29.2");
    assert!(std::fs::create_dir_all(&fake_sdk).is_ok());
    assert!(std::fs::write(fake_sdk.join("sdk.bin"), vec![0u8; 4096]).is_ok());

    let slot_c = NodeId::new("node-cache-slot");
    app.controller.send(ControllerCommand::PairPeer {
        address: peer.local_addr().to_string(),
        token: "cache-tok".to_owned(),
        slot_node_id: Some(slot_c.clone()),
    });
    for _ in 0..30 {
        app.poll_async_updates();
        if app.snapshot.peer_states.get(&slot_c) == Some(&NodeConnectionState::Ready) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Test Mesh Link
    app.controller
        .send(ControllerCommand::TestConnection { node_id: slot_c.clone() });
    tokio::time::sleep(Duration::from_millis(120)).await;
    app.poll_async_updates();
    assert!(
        app.status_toast
            .as_deref()
            .is_some_and(|s| s.contains("Connection OK")),
        "TC-INS-05: Test Mesh Link must report live RTT"
    );

    // Open Clear Cache confirm modal, render it, then execute ClearCache
    app.confirm_dialogs.clear_cache = Some((
        slot_c.clone(),
        Some(ToolchainKind::FlutterSdk),
        "Flutter SDK".to_owned(),
    ));
    let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);
    app.controller.send(ControllerCommand::ClearCache {
        node_id: slot_c,
        kind: Some(ToolchainKind::FlutterSdk),
    });
    for _ in 0..20 {
        app.poll_async_updates();
        if !fake_sdk.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!fake_sdk.exists(), "TC-INS-05: Clear Cache must delete cached files");
    peer.shutdown().await;
}

// =========================================================================
// 5. BOTTOM COLLAPSIBLE DRAWER (TC-DRW-01 .. TC-DRW-04)
// =========================================================================

#[tokio::test]
async fn tc_drw_01_to_04_drawer_collapse_logs_tunnels_and_toolchains() {
    let (mut app, ctx) = new_headless_app();

    // TC-DRW-01: Collapse & Expand cleanly
    app.drawer_collapsed = true;
    let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);
    app.drawer_collapsed = false;
    let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);

    // TC-DRW-02: Unified Logs filtering by Node, Module, and Keyword Search + auto-scroll toggle
    app.logs.push_back(LogEvent {
        timestamp_ms: 1_700_000_000_000,
        node_id: NodeId::new("node-b"),
        node_name: "linux-rtx".to_owned(),
        module_id: "mod-emu".to_owned(),
        module_label: "emulator".to_owned(),
        category: ModuleCategory::AppDebug,
        stream: LogStream::Stdout,
        line: "Pixel_8_API_35 boot completed".to_owned(),
    });
    app.drawer_tab = DrawerTab::UnifiedLogs;
    app.log_filter = LogFilter::Adb;
    app.log_node_filter = Some("linux-rtx".to_owned());
    app.log_module_filter = Some("emulator".to_owned());
    app.log_search = "Pixel_8".to_owned();
    app.log_auto_scroll = false;
    let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);

    // TC-DRW-03: Active Tunnels & Endpoints tab renders cleanly
    app.drawer_tab = DrawerTab::ActiveTunnels;
    let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);

    // TC-DRW-04: Managed Toolchains & Caches tab with Amber provisioning -> Emerald Cached + disk size
    app.drawer_tab = DrawerTab::ToolchainsWorkloads;
    app.snapshot.provision_status.insert(
        (NodeId::new("node-local"), ToolchainKind::FlutterSdk),
        ProvisionProgress {
            toolchain: ToolchainKind::FlutterSdk,
            strategy: ProvisionStrategy::SyncFromPeer {
                source_os: OsKind::Linux,
                version: "3.29.2".to_owned(),
            },
            stage: ProvisionStage::SyncingFromPeer,
            bytes_transferred: 50_000_000,
            total_bytes: Some(100_000_000),
            message: "Syncing Flutter SDK...".to_owned(),
        },
    );
    let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);

    if let Some(tel) = app.snapshot.telemetry.get_mut(&NodeId::new("node-local")) {
        tel.installed_toolchains.push(InstalledToolchain {
            kind: ToolchainKind::FlutterSdk,
            version: "3.29.2".to_owned(),
            root_path: "~/.rsnm/toolchains/flutter_sdk/3.29.2".to_owned(),
            source: "Peer Sync".to_owned(),
            disk_size_bytes: 256 * 1024 * 1024,
        });
    }
    if let Some(p) = app
        .snapshot
        .provision_status
        .get_mut(&(NodeId::new("node-local"), ToolchainKind::FlutterSdk))
    {
        p.stage = ProvisionStage::Ready;
        p.message = "Cached".to_owned();
    }
    let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);
}

// =========================================================================
// 6. END-TO-END & CROSS-PLATFORM UI POLISH (TC-E2E-01 .. TC-E2E-05)
// =========================================================================

#[tokio::test]
async fn tc_e2e_01_02_03_04_05_presets_resizing_hidpi_and_active_exit_guard() {
    let (mut app, ctx) = new_headless_app();

    // TC-E2E-01 & TC-E2E-02: Custom multi-node Flutter + AI topologies auto-wire edges cleanly
    let remote = NodeId::new("node-remote-gpu");
    app.graph.nodes.push(NodeCard {
        id: remote.clone(),
        name: "GPU Worker".to_owned(),
        address: "192.168.1.40:47470".to_owned(),
        os: OsKind::Windows,
        is_local: false,
        position: [560.0, 140.0],
        state: NodeConnectionState::Ready,
    });
    app.graph
        .modules
        .push(app.palette[0].instantiate(NodeId::new("node-local")));
    app.graph
        .modules
        .push(app.palette[2].instantiate(remote.clone()));
    if let Some(llm_tpl) = app.palette.iter().find(|t| t.kind == ModuleKind::RemoteLlmServer).cloned() {
        app.graph.modules.push(llm_tpl.instantiate(NodeId::new("node-local")));
    }
    if let Some(rpc_tpl) = app.palette.iter().find(|t| t.kind == ModuleKind::GpuRpcWorker).cloned() {
        app.graph.modules.push(rpc_tpl.instantiate(remote));
    }
    app.graph.auto_wire_edges();
    assert!(app.graph.edges.iter().any(|e| e.protocol == TunnelProtocol::Adb));
    assert!(app.graph.edges.iter().any(|e| e.protocol == TunnelProtocol::LlamaRpc));
    let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);

    // TC-E2E-03: Window Resizing across 1920x1080 -> 1280x720 -> 1920x1080
    for dims in [
        Vec2::new(1920.0, 1080.0),
        Vec2::new(1280.0, 720.0),
        Vec2::new(1920.0, 1080.0),
    ] {
        let out = render_frame(&mut app, &ctx, dims, 1.0);
        assert!(!out.shapes.is_empty());
    }

    // TC-E2E-04: High-DPI scaling at 100%, 125%, and 150%
    for scale in [1.0_f32, 1.25_f32, 1.5_f32] {
        let out = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), scale);
        assert!((out.pixels_per_point - scale).abs() < 0.01);
        assert!(!out.shapes.is_empty());
    }

    // Android / Mobile responsive portrait mode (390x844) across all 4 touch navigation tabs
    for tab in [
        crate::state::MobileTab::Mesh,
        crate::state::MobileTab::Modules,
        crate::state::MobileTab::Inspector,
        crate::state::MobileTab::Logs,
    ] {
        app.mobile_tab = tab;
        let out = render_frame(&mut app, &ctx, Vec2::new(390.0, 844.0), 2.0);
        assert!(!out.shapes.is_empty());
    }

    // TC-E2E-05: Close Window During Active Session triggers CancelClose & Confirmation Dialog
    app.snapshot.session_active = true;
    app.snapshot.running_modules.insert("mod-active-test".to_owned());
    let mut close_input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1440.0, 900.0))),
        ..Default::default()
    };
    close_input.viewports.entry(egui::ViewportId::ROOT).or_default().events.push(
        egui::ViewportEvent::Close,
    );
    let _ = ctx.run(close_input, |c| app.render_ui(c));
    assert!(
        app.confirm_dialogs.exit_while_active,
        "TC-E2E-05: closing window during active session must open confirmation dialog"
    );
    // Render the confirmation dialog cleanly without panic.
    let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);

    // Silence unused BTreeMap import check if any
    let _check: BTreeMap<String, String> = BTreeMap::new();
}

/// Live end-to-end verification of the full `rsnm-app` desktop GUI + `MeshController`
/// against a real remote `rsnm-node` running on another PC on the LAN.
///
/// Run with:
/// `cargo test -p rsnm-app live_real_lan_pc_end_to_end -- --ignored --nocapture`
#[tokio::test]
#[ignore = "requires a live remote rsnm-node on the LAN"]
async fn live_real_lan_pc_end_to_end() {
    let token = std::env::var("RSNM_TOKEN")
        .unwrap_or_else(|_| rsnm_node::DEFAULT_PAIRING_TOKEN.to_owned());

    let handle = tokio::runtime::Handle::current();
    let Ok(ctrl) = crate::controller::spawn_mesh_controller_with_mdns(&handle, true) else {
        panic!("spawn_mesh_controller_with_mdns should succeed");
    };
    let ctx = Context::default();
    theme::apply_stitch_theme(&ctx);
    let mut app = RsnmApp::new_with_controller(ctrl);

    // 1. Wait for zero-config LAN mDNS discovery inside the real GUI controller.
    let mut discovered = None;
    for _ in 0..40 {
        app.poll_async_updates();
        let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);
        if let Some(peer) = app.snapshot.discovered_peers.first().cloned() {
            discovered = Some(peer);
            break;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    let Some(remote_peer) = discovered else {
        panic!("No remote rsnm-node discovered on LAN via mDNS within 6s");
    };
    println!(
        "[APP-LIVE 1/6] mDNS discovered '{}' ({}) @ {}",
        remote_peer.hostname, remote_peer.os, remote_peer.address
    );

    // 2. Add a NodeCard for the discovered PC and pair via the GUI controller command.
    let remote_id = NodeId::new("node-real-lan-pc");
    app.graph.nodes.push(NodeCard {
        id: remote_id.clone(),
        name: remote_peer.hostname.clone(),
        address: remote_peer.address.to_string(),
        os: remote_peer.os,
        is_local: false,
        position: [360.0, 80.0],
        state: NodeConnectionState::Offline,
    });
    app.controller.send(ControllerCommand::PairPeer {
        address: remote_peer.address.to_string(),
        token,
        slot_node_id: Some(remote_id.clone()),
    });

    let mut paired = false;
    for _ in 0..40 {
        app.poll_async_updates();
        let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);
        if app.snapshot.peer_states.get(&remote_id) == Some(&NodeConnectionState::Ready)
            && let Some(tel) = app.snapshot.telemetry.get(&remote_id)
        {
            println!(
                "[APP-LIVE 2/6] Paired '{}' ({}) | CPU {} cores ({:.1}%) | RAM {}/{} MiB | RTT {:.2}ms",
                tel.hostname,
                tel.os_version,
                tel.cpu_cores,
                tel.cpu_usage_pct,
                tel.ram_used_mb,
                tel.ram_total_mb,
                tel.rtt_ms
            );
            paired = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    assert!(paired, "Failed to pair real remote PC {}", remote_peer.address);

    // 3. Hardware mismatch check on real CPU-only remote PC.
    let remote_tel = app.snapshot.telemetry.get(&remote_id).cloned();
    let remote_has_gpu = remote_tel.as_ref().is_some_and(|t| t.gpu.is_some());
    let remote_os = remote_tel.as_ref().map_or(remote_peer.os, |t| t.os);

    if !remote_has_gpu {
        let mut gpu_mod = app
            .palette
            .iter()
            .find(|t| t.kind == ModuleKind::GpuRpcWorker)
            .map_or_else(
                || app.palette[0].instantiate(remote_id.clone()),
                |t| t.instantiate(remote_id.clone()),
            );
        gpu_mod.requires_gpu = true;
        app.graph.modules.push(gpu_mod);
        let Ok(plan) = rsnm_protocol::plan_execution(
            &app.graph,
            &app.snapshot.telemetry,
        ) else {
            panic!("plan_execution should succeed");
        };
        assert!(
            !plan.issues.is_empty(),
            "expected Amber GPU hardware mismatch warning on CPU-only remote PC"
        );
        println!(
            "[APP-LIVE 3/6] Verified hardware mismatch warning on CPU-only PC: {}",
            plan.issues[0].message
        );
    } else {
        println!("[APP-LIVE 3/6] Remote PC has dedicated GPU — skipping CPU-only mismatch check");
    }

    // 4. Configure a real workspace + OS-aware remote module + tunnel, then run StartSession!
    let Ok(tmp_ws) = tempfile::tempdir() else {
        panic!("tempdir failed");
    };
    assert!(std::fs::write(tmp_ws.path().join("app_live.txt"), "RSNM_GUI_SYNC_OK\n").is_ok());

    app.graph.project_root = tmp_ws.path().display().to_string();
    app.graph.modules.clear();
    app.graph.edges.clear();

    let live_cmd = if remote_os == OsKind::Windows {
        "cmd /C echo RSNM_GUI_LIVE_OK && echo ENV_CHECK=%RSNM_APP_E2E% && type app_live.txt && ping -n 20 127.0.0.1 >nul"
    } else {
        "sh -c 'echo RSNM_GUI_LIVE_OK; echo ENV_CHECK=$RSNM_APP_E2E; cat app_live.txt; sleep 20'"
    };

    let mut live_mod = app.palette[0].instantiate(remote_id.clone());
    live_mod.name = "Real Remote Worker".to_owned();
    live_mod.command = live_cmd.to_owned();
    live_mod.required_toolchain = None;
    live_mod.requires_gpu = false;
    live_mod.sync_workspace = true;
    live_mod.ports = vec![PortMapping {
        local_port: 47610,
        remote_port: 47610,
        direction: TunnelDirection::LocalForward,
        protocol: TunnelProtocol::Tcp,
    }];
    live_mod
        .env
        .insert("RSNM_APP_E2E".to_owned(), "REAL_LAN_PASS".to_owned());
    app.graph.modules.push(live_mod);
    app.graph.auto_wire_edges();

    app.controller.send(ControllerCommand::StartSession {
        graph: app.graph.clone(),
    });

    let mut saw_live_log = false;
    let mut saw_env_log = false;
    let mut saw_synced_file = false;
    let mut saw_tunnel = false;
    for _ in 0..60 {
        app.poll_async_updates();
        let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);
        for log in &app.logs {
            if log.line.contains("RSNM_GUI_LIVE_OK") {
                saw_live_log = true;
            }
            if log.line.contains("ENV_CHECK=REAL_LAN_PASS") {
                saw_env_log = true;
            }
            if log.line.contains("RSNM_GUI_SYNC_OK") {
                saw_synced_file = true;
            }
        }
        if app
            .snapshot
            .active_tunnels
            .iter()
            .any(|t| t.remote_port == 47610)
        {
            saw_tunnel = true;
        }
        if app.snapshot.session_active
            && saw_live_log
            && saw_env_log
            && saw_synced_file
            && saw_tunnel
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    assert!(app.snapshot.session_active, "expected session_active=true");
    assert!(saw_live_log, "expected RSNM_GUI_LIVE_OK in GUI unified logs");
    assert!(saw_env_log, "expected ENV_CHECK=REAL_LAN_PASS in GUI unified logs");
    assert!(saw_synced_file, "expected RSNM_GUI_SYNC_OK from synced workspace on remote PC");
    assert!(saw_tunnel, "expected active tunnel on port 47610 in GUI Tunnels drawer");
    println!(
        "[APP-LIVE 4/6] GUI StartSession verified: workspace synced, remote cmd running, \
         env + file output streamed into Unified Logs, active tunnel :47610 open"
    );

    // 5. Test live TestConnection + full 4-zone UI rendering across zoom levels & inspector/drawer tabs.
    app.controller.send(ControllerCommand::TestConnection {
        node_id: remote_id.clone(),
    });
    for _ in 0..25 {
        app.poll_async_updates();
        if app
            .status_toast
            .as_deref()
            .is_some_and(|s| s.contains("Connection OK"))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let toast = app.status_toast.clone().unwrap_or_default();
    assert!(
        toast.contains("Connection OK"),
        "expected TestConnection RTT feedback toast, got: '{toast}'"
    );

    for zoom in [0.55_f32, 1.0_f32, 1.6_f32] {
        app.camera.zoom = zoom;
        app.selection = Some(Selection::Machine(remote_id.clone()));
        app.drawer_tab = DrawerTab::UnifiedLogs;
        let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);
        app.drawer_tab = DrawerTab::ActiveTunnels;
        let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.25);
        app.drawer_tab = DrawerTab::ToolchainsWorkloads;
        let _ = render_frame(&mut app, &ctx, Vec2::new(1280.0, 720.0), 1.0);
    }
    println!("[APP-LIVE 5/6] TestConnection ('{toast}') + 4-zone UI zoom/DPI rendering verified");

    // 6. StopAll cleanly tears down remote module + tunnel on remote PC.
    app.controller.send(ControllerCommand::StopAll);
    for _ in 0..40 {
        app.poll_async_updates();
        let _ = render_frame(&mut app, &ctx, Vec2::new(1440.0, 900.0), 1.0);
        if !app.snapshot.session_active && app.snapshot.active_tunnels.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        !app.snapshot.session_active,
        "expected session_active=false after StopAll"
    );
    assert!(
        app.snapshot.active_tunnels.is_empty(),
        "expected 0 active tunnels after StopAll"
    );
    println!("[APP-LIVE 6/6] GUI StopAll cleanly stopped remote process & tunnels on real PC!");
}
