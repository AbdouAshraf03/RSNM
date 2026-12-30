//! 312px Right Contextual Inspector Panel (`Module` and `Host Machine` tabs).

use egui::epaint::CornerRadius;
use egui::{Margin, RichText, Sense, Stroke, Ui, Vec2};
use rsnm_protocol::{
    NodeConnectionState, NodeId, PortMapping, ToolchainKind, TunnelDirection, TunnelProtocol,
};

use crate::app::RsnmApp;
use crate::controller::ControllerCommand;
use crate::state::{InspectorTab, Selection};
use crate::theme;

/// Renders the right contextual Inspector panel.
pub fn show(app: &mut RsnmApp, ui: &mut Ui) {
    // Resolve active selection target (module or host machine).
    let resolved = resolve_selection(app);
    let title = resolved.title;
    let status_label = resolved.status_label;
    let status_colors = resolved.status_colors;
    let selected_module_id = resolved.selected_module_id;
    let selected_node_id = resolved.selected_node_id;

    // === Inspector Header ===
    egui::Frame::NONE
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("INSPECTOR")
                        .font(theme::ui_font(11.0))
                        .color(theme::ON_SURFACE_MUTED),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (bg, fg, dot) = status_colors;
                    theme::pill_badge(
                        ui,
                        &status_label,
                        bg,
                        fg,
                        dot.gamma_multiply(0.35),
                        Some(dot),
                        true,
                    );
                });
            });

            ui.add_space(4.0);
            ui.label(
                RichText::new(title)
                    .font(theme::headline_font(16.0))
                    .color(theme::ON_SURFACE),
            );

            ui.add_space(8.0);

            // Context Tabs: Module | Host Machine
            egui::Frame::NONE
                .fill(theme::SURFACE_LOWEST)
                .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::same(2))
                .show(ui, |ui| {
                    let half = (ui.available_width() - 4.0) * 0.5;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        for (tab, label) in [
                            (InspectorTab::Module, "Module"),
                            (InspectorTab::HostMachine, "Host Machine"),
                        ] {
                            let active = app.inspector_tab == tab;
                            let btn = egui::Button::new(
                                RichText::new(label)
                                    .font(theme::ui_font(12.0))
                                    .color(if active {
                                        theme::ON_SURFACE
                                    } else {
                                        theme::ON_SURFACE_MUTED
                                    }),
                            )
                            .fill(if active {
                                theme::SURFACE_HIGH
                            } else {
                                egui::Color32::TRANSPARENT
                            })
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(4))
                            .min_size(Vec2::new(half, 24.0));

                            if ui.add(btn).clicked() {
                                app.inspector_tab = tab;
                            }
                        }
                    });
                });
        });

    ui.separator();

    // === Inspector Scrollable Body ===
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    if let Some(Selection::Edge(edge_id)) = app.selection.clone()
                        && app.inspector_tab == InspectorTab::Module
                    {
                        render_tunnel_inspector(app, ui, &edge_id);
                        return;
                    }
                    match app.inspector_tab {
                        InspectorTab::Module => {
                            if let Some(mod_id) = selected_module_id {
                                render_module_inspector(app, ui, &mod_id);
                            } else {
                                ui.label(
                                    RichText::new("Select a module on any Machine Card to inspect or edit its sandbox settings.")
                                        .font(theme::ui_font(12.0))
                                        .color(theme::ON_SURFACE_MUTED),
                                );
                            }
                        }
                        InspectorTab::HostMachine => {
                            if let Some(node_id) = selected_node_id {
                                render_machine_inspector(app, ui, &node_id);
                            } else {
                                ui.label(
                                    RichText::new("Select a Machine Card on the canvas to view hardware specs and path mapping.")
                                        .font(theme::ui_font(12.0))
                                        .color(theme::ON_SURFACE_MUTED),
                                );
                            }
                        }
                    }
                });
        });
}

fn render_tunnel_inspector(app: &RsnmApp, ui: &mut Ui, edge_id: &str) {
    let Some(edge) = app.graph.edges.iter().find(|e| e.id == edge_id) else {
        return;
    };
    let live = app.snapshot.active_tunnels.iter().find(|t| t.id == edge_id);
    let rtt_ms = app
        .snapshot
        .telemetry
        .get(&edge.to_node_id)
        .map_or(0.4, |t| t.rtt_ms.max(0.2));

    field_label(ui, "Mesh Tunnel Configuration");
    egui::Frame::NONE
        .fill(theme::SURFACE_LOWEST)
        .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            kv_row(ui, "Label", &edge.label, theme::ON_SURFACE);
            kv_row(ui, "Protocol", edge.protocol.label(), theme::ON_STATUS_RUNNING);
            kv_row(ui, "Direction", edge.direction.short_label(), theme::ON_SURFACE);
            kv_row(
                ui,
                "Local Port",
                &format!("127.0.0.1:{}", edge.local_port),
                theme::ON_SURFACE,
            );
            kv_row(
                ui,
                "Remote Port",
                &format!(":{}", edge.remote_port),
                theme::ON_SURFACE,
            );
            kv_row(ui, "RTT Latency", &format!("{rtt_ms:.1} ms"), theme::STATUS_RUNNING);
            let (tx, rx, conns) = live.map_or((0, 0, 0), |t| {
                (t.bytes_tx, t.bytes_rx, t.active_connections)
            });
            kv_row(ui, "Active Conns", &conns.to_string(), theme::ON_SURFACE);
            kv_row(
                ui,
                "Throughput",
                &format!("TX {} B / RX {} B", tx, rx),
                theme::ON_SURFACE_MUTED,
            );
        });
}

fn render_module_inspector(app: &mut RsnmApp, ui: &mut Ui, module_id: &str) {
    let Some(idx) = app.graph.modules.iter().position(|m| m.id == module_id) else {
        return;
    };

    let assigned_node_max_ram_mb = app
        .snapshot
        .telemetry
        .get(&app.graph.modules[idx].assigned_node_id)
        .map_or(16_384, |t| t.ram_total_mb.max(1024));
    let mut changed = false;
    let mut remove_requested = false;
    let mut provision_req: Option<(NodeId, ToolchainKind, String)> = None;

    {
        let form = &mut app.inspector_form;
        let module = &mut app.graph.modules[idx];

        // Command / Binary
        field_label(ui, "Command / Binary");
        let cmd_resp = styled_mono_input(ui, &mut module.command);
        changed |= cmd_resp.changed();

        ui.add_space(10.0);

        // Working Directory
        field_label(ui, "Working Directory");
        let cwd_resp = styled_mono_input(ui, &mut module.working_dir);
        changed |= cwd_resp.changed();

        ui.add_space(10.0);

        // Portable Toolchain Selector + SDK Version + Isolated Cache (TC-INS-02)
        field_label(ui, "Portable Toolchain (~/.rsnm/toolchains)");
        ui.horizontal(|ui| {
            let current_label = module
                .required_toolchain
                .map_or("None (Host/Direct)", ToolchainKind::display_name);
            egui::ComboBox::from_id_salt(("tc-combo", &module.id))
                .selected_text(RichText::new(current_label).font(theme::ui_font(12.0)))
                .width(178.0)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_value(&mut module.required_toolchain, None, "None (Direct)")
                        .changed()
                    {
                        changed = true;
                    }
                    for tc in ToolchainKind::ALL {
                        if ui
                            .selectable_value(
                                &mut module.required_toolchain,
                                Some(tc),
                                tc.display_name(),
                            )
                            .changed()
                        {
                            if module.sdk_version.is_empty() {
                                module.sdk_version = tc.default_version().to_owned();
                            }
                            changed = true;
                        }
                    }
                });

            if let Some(tc) = module.required_toolchain
                && theme::secondary_button(ui, "Provision").clicked()
            {
                provision_req = Some((
                    module.assigned_node_id.clone(),
                    tc,
                    module.sdk_version.clone(),
                ));
            }
        });

        if module.required_toolchain.is_some() {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("SDK Version")
                        .font(theme::ui_font(11.0))
                        .color(theme::ON_SURFACE_MUTED),
                );
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut module.sdk_version)
                            .font(theme::mono_font(11.5))
                            .desired_width(86.0),
                    )
                    .changed()
                {
                    changed = true;
                }
                if ui.checkbox(&mut module.isolated_cache, "Isolated Cache").changed() {
                    changed = true;
                }
            });
        }

        ui.add_space(12.0);

        // Port Forwarding Rows + Validated Add Row (TC-INS-03)
        field_label(ui, "Port Forwarding");
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.add(
                egui::TextEdit::singleline(&mut form.new_remote_port)
                    .hint_text("remote")
                    .font(theme::mono_font(11.0))
                    .desired_width(54.0),
            );
            ui.label(RichText::new("→").font(theme::mono_font(11.0)).color(theme::ON_SURFACE_MUTED));
            ui.add(
                egui::TextEdit::singleline(&mut form.new_local_port)
                    .hint_text("local")
                    .font(theme::mono_font(11.0))
                    .desired_width(54.0),
            );
            if theme::secondary_button(ui, "+ Add Port").clicked() {
                match (
                    form.new_remote_port.trim().parse::<u16>(),
                    form.new_local_port.trim().parse::<u16>(),
                ) {
                    (Ok(remote_p), Ok(local_p)) if remote_p > 0 && local_p > 0 => {
                        if module.ports.iter().any(|p| p.local_port == local_p) {
                            form.port_error = Some(format!(
                                "Duplicate local port :{local_p} already forwarded"
                            ));
                        } else {
                            module.ports.push(PortMapping {
                                local_port: local_p,
                                remote_port: remote_p,
                                protocol: TunnelProtocol::Tcp,
                                direction: TunnelDirection::LocalForward,
                            });
                            form.port_error = None;
                            changed = true;
                        }
                    }
                    _ => {
                        form.port_error =
                            Some("Ports must be valid integers in 1–65535".to_owned());
                    }
                }
            }
        });
        if let Some(err) = &form.port_error {
            ui.label(
                RichText::new(err)
                    .font(theme::ui_font(11.0))
                    .color(theme::ON_STATUS_ERROR),
            );
        }

        ui.add_space(4.0);
        egui::Frame::NONE
            .fill(theme::SURFACE_LOWEST)
            .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(8, 6))
            .show(ui, |ui| {
                if module.ports.is_empty() {
                    ui.label(
                        RichText::new("No forwarded ports")
                            .font(theme::mono_font(11.0))
                            .color(theme::ON_SURFACE_MUTED),
                    );
                } else {
                    let mut remove_port: Option<usize> = None;
                    for (pidx, port) in module.ports.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            let arrow = match port.direction {
                                TunnelDirection::LocalForward => "→",
                                TunnelDirection::ReverseForward => "←",
                                TunnelDirection::PeerToPeer => "↔",
                            };
                            ui.label(
                                RichText::new(format!(
                                    "{} {arrow} localhost:{}",
                                    port.remote_port, port.local_port
                                ))
                                .font(theme::mono_font(11.5))
                                .color(theme::ON_SURFACE),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("×")
                                                .font(theme::mono_font(12.0))
                                                .color(theme::ON_SURFACE_MUTED),
                                        )
                                        .frame(false),
                                    )
                                    .clicked()
                                {
                                    remove_port = Some(pidx);
                                }
                                let proto_col = match port.protocol {
                                    TunnelProtocol::Adb | TunnelProtocol::VmService | TunnelProtocol::DevTools => {
                                        theme::ON_STATUS_RUNNING
                                    }
                                    TunnelProtocol::AiApi => theme::ON_STATUS_GPU,
                                    TunnelProtocol::LlamaRpc => theme::ON_STATUS_WARNING,
                                    _ => theme::ON_SURFACE_MUTED,
                                };
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(port.protocol.label())
                                                .font(theme::ui_font(11.0))
                                                .color(proto_col),
                                        )
                                        .frame(false),
                                    )
                                    .on_hover_text("Click to toggle Local ↔ Reverse direction")
                                    .clicked()
                                {
                                    port.direction = match port.direction {
                                        TunnelDirection::LocalForward => TunnelDirection::ReverseForward,
                                        TunnelDirection::ReverseForward => TunnelDirection::PeerToPeer,
                                        TunnelDirection::PeerToPeer => TunnelDirection::LocalForward,
                                    };
                                    changed = true;
                                }
                            });
                        });
                    }
                    if let Some(pidx) = remove_port {
                        module.ports.remove(pidx);
                        changed = true;
                    }
                }
            });

        ui.add_space(12.0);

        // Environment Variables Card + Add Env Form (TC-INS-03)
        field_label(ui, "Environment Variables");
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.add(
                egui::TextEdit::singleline(&mut form.new_env_key)
                    .hint_text("KEY")
                    .font(theme::mono_font(11.0))
                    .desired_width(92.0),
            );
            ui.add(
                egui::TextEdit::singleline(&mut form.new_env_val)
                    .hint_text("VALUE")
                    .font(theme::mono_font(11.0))
                    .desired_width(92.0),
            );
            if theme::secondary_button(ui, "+").clicked() {
                let k = form.new_env_key.trim().to_owned();
                if !k.is_empty() {
                    module.env.insert(k, form.new_env_val.trim().to_owned());
                    form.new_env_key.clear();
                    form.new_env_val.clear();
                    changed = true;
                }
            }
        });
        ui.add_space(4.0);
        egui::Frame::NONE
            .fill(theme::SURFACE_LOWEST)
            .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(8, 6))
            .show(ui, |ui| {
                if module.env.is_empty() {
                    ui.label(
                        RichText::new("Strict sandbox defaults (PUB_CACHE, CARGO_HOME, HF_HOME)")
                            .font(theme::mono_font(10.5))
                            .color(theme::ON_SURFACE_MUTED),
                    );
                } else {
                    let mut remove_key: Option<String> = None;
                    for (k, v) in &module.env {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(k)
                                    .font(theme::mono_font(11.0))
                                    .color(theme::ON_SURFACE_MUTED),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("×")
                                                .font(theme::mono_font(11.0))
                                                .color(theme::ON_SURFACE_MUTED),
                                        )
                                        .frame(false),
                                    )
                                    .clicked()
                                {
                                    remove_key = Some(k.clone());
                                }
                                ui.label(
                                    RichText::new(v)
                                        .font(theme::mono_font(11.0))
                                        .color(theme::ON_SURFACE),
                                );
                            });
                        });
                    }
                    if let Some(rk) = remove_key {
                        module.env.remove(&rk);
                        changed = true;
                    }
                }
            });

        ui.add_space(12.0);

        // Resource Limit Sliders clamped to assigned node's actual CPU / RAM (TC-INS-04)
        field_label(ui, "Sandbox Resource Limits");
        module.cpu_limit_pct = module.cpu_limit_pct.clamp(10, 100);
        module.ram_limit_mb = module.ram_limit_mb.min(assigned_node_max_ram_mb);
        ui.add(
            egui::Slider::new(&mut module.cpu_limit_pct, 10..=100)
                .text("CPU %")
                .suffix("%"),
        );
        ui.add(
            egui::Slider::new(&mut module.ram_limit_mb, 0..=assigned_node_max_ram_mb)
                .text("RAM (0=Auto)")
                .suffix(" MB"),
        );

        ui.add_space(10.0);
        ui.separator();
        ui.add_space(8.0);

        // Hardware & Sandbox Toggles
        changed |= toggle_row(
            ui,
            "GPU / VRAM Acceleration",
            "Assign host NVIDIA CUDA / Vulkan device",
            &mut module.gpu_acceleration,
        );
        ui.add_space(8.0);
        changed |= toggle_row(
            ui,
            "Auto-Sync Workspace",
            "Stream BLAKE3 deltas to ~/.rsnm/workspaces",
            &mut module.sync_workspace,
        );
        ui.add_space(8.0);
        changed |= toggle_row(
            ui,
            "Mirror Screen / ADB Bridge",
            "Forward display & debug ports to controller",
            &mut module.mirror_screen,
        );

        ui.add_space(14.0);
        if theme::destructive_button(ui, "Remove Module from Node").clicked() {
            remove_requested = true;
        }
    }

    if let Some((node_id, tc, version)) = provision_req {
        app.controller.send(ControllerCommand::ProvisionToolchain {
            node_id,
            kind: tc,
            version,
        });
    }

    if remove_requested {
        app.remove_module(module_id);
        return;
    }

    if changed {
        app.mesh_dirty = true;
        app.recompute_validation();
    }
}

fn render_machine_inspector(app: &mut RsnmApp, ui: &mut Ui, node_id: &NodeId) {
    let Some(idx) = app.graph.nodes.iter().position(|n| &n.id == node_id) else {
        return;
    };
    let node = app.graph.nodes[idx].clone();
    let tel = app.snapshot.telemetry.get(node_id).cloned();

    // Hardware Spec Card
    egui::Frame::NONE
        .fill(theme::SURFACE_LOWEST)
        .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            let host = tel
                .as_ref()
                .map_or(node.name.as_str(), |t| t.hostname.as_str());
            let cpu = tel.as_ref().map_or_else(
                || "Offline — Pair to probe".to_owned(),
                |t| format!("{} ({}c)", truncate(&t.cpu_model, 18), t.cpu_cores),
            );
            let gpu = tel.as_ref().map_or_else(
                || "Unknown".to_owned(),
                |t| match &t.gpu {
                    Some(g) if g.vram_total_mb > 0 => {
                        format!("{} • {:.0} GB", truncate(&g.name, 14), g.vram_total_mb as f64 / 1024.0)
                    }
                    Some(g) => g.name.clone(),
                    None => "No Dedicated GPU".to_owned(),
                },
            );
            let os = tel
                .as_ref()
                .map_or_else(|| node.os.short_label().to_owned(), |t| t.os_version.clone());

            kv_row(ui, "Host", host, theme::ON_SURFACE);
            kv_row(ui, "CPU", &cpu, theme::ON_SURFACE);
            kv_row(ui, "GPU", &gpu, theme::ON_STATUS_GPU);
            kv_row(ui, "OS", &os, theme::ON_SURFACE);
        });

    ui.add_space(12.0);

    // QUIC Endpoint Address
    field_label(ui, "Mesh QUIC Endpoint");
    styled_mono_input(ui, &mut app.graph.nodes[idx].address);

    ui.add_space(12.0);

    // Path Mapping
    field_label(ui, "Workspace Path Mapping");
    egui::Frame::NONE
        .fill(theme::SURFACE_LOWEST)
        .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.label(
                RichText::new(&app.graph.project_root)
                    .font(theme::mono_font(11.0))
                    .color(theme::ON_SURFACE_MUTED),
            );
            ui.label(
                RichText::new(format!("→ ~/.rsnm/workspaces/{}", app.graph.project_name))
                    .font(theme::mono_font(11.5))
                    .color(theme::ON_SURFACE),
            );
        });

    ui.add_space(12.0);

    // Action Buttons (TC-INS-05: Test Mesh Link + Clear Cache confirmation)
    ui.horizontal(|ui| {
        if theme::secondary_button(ui, "Test Mesh Link").clicked() {
            app.controller.send(ControllerCommand::TestConnection {
                node_id: node_id.clone(),
            });
        }
        if !node.is_local && theme::secondary_button(ui, "Sync Files").clicked() {
            app.controller.send(ControllerCommand::SyncWorkspace {
                node_id: node_id.clone(),
                project_id: app.graph.project_name.clone(),
                project_root: app.graph.project_root.clone(),
            });
        }
    });

    ui.add_space(10.0);
    field_label(ui, "Cached Portable Toolchains");
    egui::Frame::NONE
        .fill(theme::SURFACE_LOWEST)
        .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            let cached = tel
                .as_ref()
                .map(|t| t.installed_toolchains.as_slice())
                .unwrap_or(&[]);
            if cached.is_empty() {
                ui.label(
                    RichText::new("No cached portable toolchains yet")
                        .font(theme::ui_font(11.0))
                        .color(theme::ON_SURFACE_MUTED),
                );
            } else {
                for tc in cached {
                    let mb = tc.disk_size_bytes as f64 / (1024.0 * 1024.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "{} ({}) • {:.1} MB",
                                tc.kind.display_name(),
                                tc.version,
                                mb
                            ))
                            .font(theme::mono_font(10.5))
                            .color(theme::ON_SURFACE),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Clear Cache")
                                            .font(theme::ui_font(10.5))
                                            .color(theme::ON_STATUS_ERROR),
                                    )
                                    .frame(false),
                                )
                                .clicked()
                            {
                                app.confirm_dialogs.clear_cache = Some((
                                    node_id.clone(),
                                    Some(tc.kind),
                                    tc.kind.display_name().to_owned(),
                                ));
                            }
                        });
                    });
                }
            }
        });

    if !node.is_local
        && app
            .snapshot
            .peer_states
            .get(node_id)
            .copied()
            .unwrap_or(node.state)
            == NodeConnectionState::Offline
    {
        ui.add_space(8.0);
        if theme::primary_button(ui, "Pair This Node Slot...").clicked() {
            app.add_machine_modal.open = true;
            app.add_machine_modal.address = node.address;
            app.add_machine_modal.replace_slot_id = Some(node_id.clone());
            app.add_machine_modal.status_msg = None;
        }
    }

    if !node.is_local {
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(8.0);
        if theme::destructive_button(ui, "Remove Machine from Mesh").clicked() {
            app.remove_machine(node_id);
        }
    }
}

struct ResolvedSelection {
    title: String,
    status_label: String,
    status_colors: (egui::Color32, egui::Color32, egui::Color32),
    selected_module_id: Option<String>,
    selected_node_id: Option<NodeId>,
}

fn resolve_selection(app: &RsnmApp) -> ResolvedSelection {
    match &app.selection {
        Some(Selection::Module(mod_id)) => {
            if let Some(m) = app.graph.modules.iter().find(|m| &m.id == mod_id) {
                let running = app.snapshot.running_modules.contains(&m.id);
                let has_warn = app
                    .validation_issues
                    .iter()
                    .any(|i| i.module_id.as_deref() == Some(m.id.as_str()));
                let (label, cols) = if running {
                    (
                        "Running".to_owned(),
                        (
                            theme::STATUS_RUNNING_CONTAINER,
                            theme::ON_STATUS_RUNNING,
                            theme::STATUS_RUNNING,
                        ),
                    )
                } else if has_warn {
                    (
                        "Warning".to_owned(),
                        (
                            theme::STATUS_WARNING_CONTAINER,
                            theme::ON_STATUS_WARNING,
                            theme::STATUS_WARNING,
                        ),
                    )
                } else {
                    (
                        "Idle".to_owned(),
                        (
                            theme::STATUS_IDLE_CONTAINER,
                            theme::ON_STATUS_IDLE,
                            theme::STATUS_IDLE,
                        ),
                    )
                };
                return ResolvedSelection {
                    title: m.name.clone(),
                    status_label: label,
                    status_colors: cols,
                    selected_module_id: Some(m.id.clone()),
                    selected_node_id: Some(m.assigned_node_id.clone()),
                };
            }
        }
        Some(Selection::Machine(node_id)) => {
            if let Some(n) = app.graph.nodes.iter().find(|n| &n.id == node_id) {
                let state = app
                    .snapshot
                    .peer_states
                    .get(node_id)
                    .copied()
                    .unwrap_or(n.state);
                let cols = match state {
                    NodeConnectionState::Ready => (
                        theme::STATUS_RUNNING_CONTAINER,
                        theme::ON_STATUS_RUNNING,
                        theme::STATUS_RUNNING,
                    ),
                    NodeConnectionState::Syncing => (
                        theme::STATUS_WARNING_CONTAINER,
                        theme::ON_STATUS_WARNING,
                        theme::STATUS_WARNING,
                    ),
                    NodeConnectionState::Offline => (
                        theme::STATUS_IDLE_CONTAINER,
                        theme::ON_STATUS_IDLE,
                        theme::STATUS_IDLE,
                    ),
                    NodeConnectionState::Error => (
                        theme::STATUS_ERROR_CONTAINER,
                        theme::ON_STATUS_ERROR,
                        theme::STATUS_ERROR,
                    ),
                };
                let first_mod = app
                    .graph
                    .modules
                    .iter()
                    .find(|m| &m.assigned_node_id == node_id)
                    .map(|m| m.id.clone());
                return ResolvedSelection {
                    title: n.name.clone(),
                    status_label: state.badge_label().to_owned(),
                    status_colors: cols,
                    selected_module_id: first_mod,
                    selected_node_id: Some(node_id.clone()),
                };
            }
        }
        Some(Selection::Edge(edge_id)) => {
            if let Some(e) = app.graph.edges.iter().find(|e| &e.id == edge_id) {
                return ResolvedSelection {
                    title: format!("Tunnel: {}", e.label),
                    status_label: e.protocol.label().to_owned(),
                    status_colors: (
                        theme::STATUS_RUNNING_CONTAINER,
                        theme::ON_STATUS_RUNNING,
                        theme::STATUS_RUNNING,
                    ),
                    selected_module_id: Some(e.to_module_id.clone()),
                    selected_node_id: Some(e.to_node_id.clone()),
                };
            }
        }
        None => {}
    }

    let fallback_mod = app.graph.modules.first().map(|m| m.id.clone());
    let fallback_node = app.graph.nodes.first().map(|n| n.id.clone());
    ResolvedSelection {
        title: "No Selection".to_owned(),
        status_label: "Ready".to_owned(),
        status_colors: (
            theme::STATUS_IDLE_CONTAINER,
            theme::ON_STATUS_IDLE,
            theme::STATUS_IDLE,
        ),
        selected_module_id: fallback_mod,
        selected_node_id: fallback_node,
    }
}

fn field_label(ui: &mut Ui, label: &str) {
    ui.label(
        RichText::new(label)
            .font(theme::ui_font(11.5))
            .color(theme::ON_SURFACE_MUTED),
    );
    ui.add_space(3.0);
}

fn styled_mono_input(ui: &mut Ui, value: &mut String) -> egui::Response {
    let mut resp = None;
    egui::Frame::NONE
        .fill(theme::SURFACE_LOWEST)
        .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            let r = ui.add(
                egui::TextEdit::singleline(value)
                    .font(theme::mono_font(11.5))
                    .frame(false)
                    .desired_width(f32::INFINITY),
            );
            resp = Some(r);
        });
    resp.unwrap_or_else(|| ui.allocate_response(Vec2::ZERO, Sense::hover()))
}

fn toggle_row(ui: &mut Ui, title: &str, subtitle: &str, value: &mut bool) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(
                RichText::new(title)
                    .font(theme::ui_font(12.0))
                    .color(theme::ON_SURFACE),
            );
            ui.label(
                RichText::new(subtitle)
                    .font(theme::ui_font(11.0))
                    .color(theme::ON_SURFACE_MUTED),
            );
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.checkbox(value, "").changed() {
                changed = true;
            }
        });
    });
    changed
}

fn kv_row(ui: &mut Ui, key: &str, value: &str, val_col: egui::Color32) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(key)
                .font(theme::ui_font(11.5))
                .color(theme::ON_SURFACE_MUTED),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(value)
                    .font(theme::mono_font(11.5))
                    .color(val_col),
            );
        });
    });
}

fn truncate(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}
