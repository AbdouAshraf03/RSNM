//! Modals for `+ Add Machine` (mDNS + manual IP pairing) and `+ Custom Command`.

use egui::epaint::CornerRadius;
use egui::{Context, Margin, RichText, Stroke, Vec2};
use rsnm_protocol::{
    ModuleCategory, ModuleKind, NodeCard, NodeConnectionState, NodeId, OsKind, ToolchainKind,
    TunnelProtocol,
};

use crate::app::RsnmApp;
use crate::controller::ControllerCommand;
use crate::state::PaletteTemplate;
use crate::theme;

/// Renders active modals (`Add Machine`, `Custom Command`, `Save/New Mesh`, Clear Cache, Exit).
pub fn show(app: &mut RsnmApp, ctx: &Context) {
    show_add_machine_modal(app, ctx);
    show_custom_command_modal(app, ctx);
    show_save_mesh_modal(app, ctx);
    show_clear_cache_confirm(app, ctx);
    show_exit_confirm(app, ctx);
}

fn show_add_machine_modal(app: &mut RsnmApp, ctx: &Context) {
    if !app.add_machine_modal.open {
        return;
    }

    let mut open = app.add_machine_modal.open;
    egui::Window::new(
        RichText::new("Add Machine to R.S.N.M Mesh")
            .font(theme::headline_font(15.0))
            .color(theme::ON_SURFACE),
    )
    .open(&mut open)
    .collapsible(false)
    .resizable(false)
    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
    .fixed_size(Vec2::new(460.0, 340.0))
    .show(ctx, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;

        ui.label(
            RichText::new("Auto-Discovered LAN Nodes (mDNS _rsnm._udp.local)")
                .font(theme::ui_font(11.5))
                .color(theme::ON_SURFACE_MUTED),
        );

        egui::Frame::NONE
            .fill(theme::SURFACE_LOWEST)
            .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                if app.snapshot.discovered_peers.is_empty() {
                    ui.label(
                        RichText::new("Scanning LAN... Run `rsnm-node` on another Windows/Linux PC or pair by IP below.")
                            .font(theme::ui_font(11.5))
                            .color(theme::ON_SURFACE_MUTED),
                    );
                } else {
                    let peers = app.snapshot.discovered_peers.clone();
                    for peer in peers {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{} ({}) — {} [{}]",
                                    peer.hostname, peer.os, peer.address, peer.gpu_label
                                ))
                                .font(theme::mono_font(11.5))
                                .color(theme::ON_SURFACE),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if theme::primary_button(ui, "Pair").clicked() {
                                        pair_and_add_if_needed(
                                            app,
                                            peer.address.to_string(),
                                            app.add_machine_modal.token.clone(),
                                            Some(peer.hostname),
                                            peer.os,
                                        );
                                    }
                                },
                            );
                        });
                    }
                }
            });

        ui.separator();

        ui.label(
            RichText::new("Manual IP Pairing (QUIC mTLS + Ed25519)")
                .font(theme::ui_font(11.5))
                .color(theme::ON_SURFACE_MUTED),
        );

        ui.horizontal(|ui| {
            ui.label(RichText::new("Address").font(theme::ui_font(12.0)).color(theme::ON_SURFACE_MUTED));
            ui.add(
                egui::TextEdit::singleline(&mut app.add_machine_modal.address)
                    .font(theme::mono_font(12.0))
                    .desired_width(180.0),
            );
            ui.label(RichText::new("Token").font(theme::ui_font(12.0)).color(theme::ON_SURFACE_MUTED));
            ui.add(
                egui::TextEdit::singleline(&mut app.add_machine_modal.token)
                    .font(theme::mono_font(12.0))
                    .desired_width(130.0),
            );
        });

        // Target slot selector
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Bind to Slot")
                    .font(theme::ui_font(12.0))
                    .color(theme::ON_SURFACE_MUTED),
            );
            let current_slot = app
                .add_machine_modal
                .replace_slot_id
                .as_ref()
                .and_then(|id| app.graph.nodes.iter().find(|n| &n.id == id))
                .map_or("Create New Machine Card", |n| n.name.as_str());
            egui::ComboBox::from_id_salt("slot-selector")
                .selected_text(RichText::new(current_slot).font(theme::ui_font(12.0)))
                .width(260.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut app.add_machine_modal.replace_slot_id,
                        None,
                        "Create New Machine Card",
                    );
                    for n in &app.graph.nodes {
                        if !n.is_local {
                            ui.selectable_value(
                                &mut app.add_machine_modal.replace_slot_id,
                                Some(n.id.clone()),
                                &n.name,
                            );
                        }
                    }
                });
        });

        // Helpful zero-setup remote command snippet & local controller identity
        let cmd_snippet = format!(
            "rsnm-node --port 47471 --token {}",
            app.snapshot.local_token
        );
        ui.label(
            RichText::new(format!(
                "Local Controller ID: {}  •  QUIC {}",
                app.snapshot.local_node_id, app.snapshot.local_addr
            ))
            .font(theme::mono_font(10.5))
            .color(theme::ON_SURFACE_MUTED),
        );
        egui::Frame::NONE
            .fill(theme::SURFACE_LOWEST)
            .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Remote PC command:  {cmd_snippet}"))
                            .font(theme::mono_font(11.0))
                            .color(theme::ON_SURFACE_MUTED),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Copy")
                                        .font(theme::ui_font(11.0))
                                        .color(theme::SECONDARY),
                                )
                                .frame(false),
                            )
                            .clicked()
                        {
                            ui.ctx().copy_text(cmd_snippet);
                        }
                    });
                });
            });

        if let Some(msg) = &app.add_machine_modal.status_msg {
            ui.label(
                RichText::new(msg)
                    .font(theme::ui_font(11.5))
                    .color(theme::ON_STATUS_ERROR),
            );
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::primary_button(ui, "Connect & Pair").clicked() {
                let addr = app.add_machine_modal.address.trim().to_owned();
                let tok = app.add_machine_modal.token.trim().to_owned();
                if addr.parse::<std::net::SocketAddr>().is_err() {
                    app.add_machine_modal.status_msg = Some(format!(
                        "Invalid IP:port '{addr}' — expected format like 192.168.1.42:47470"
                    ));
                } else if tok.is_empty() {
                    app.add_machine_modal.status_msg =
                        Some("Pairing token cannot be empty".to_owned());
                } else {
                    app.add_machine_modal.status_msg = None;
                    pair_and_add_if_needed(app, addr, tok, None, OsKind::Linux);
                }
            }
            if theme::secondary_button(ui, "Close").clicked() {
                app.add_machine_modal.open = false;
            }
        });
    });

    if !open {
        app.add_machine_modal.open = false;
    }
}

fn pair_and_add_if_needed(
    app: &mut RsnmApp,
    address: String,
    token: String,
    hostname: Option<String>,
    os: OsKind,
) {
    let slot_id = match &app.add_machine_modal.replace_slot_id {
        Some(existing) => {
            if let Some(node) = app.graph.nodes.iter_mut().find(|n| &n.id == existing) {
                node.address = address.clone();
                if let Some(h) = hostname {
                    node.name = h;
                }
            }
            existing.clone()
        }
        None => {
            let short = &uuid::Uuid::new_v4().simple().to_string()[..6];
            let new_id = NodeId::new(format!("node-{short}"));
            let offset = (app.graph.nodes.len() as f32) * 32.0;
            app.graph.nodes.push(NodeCard {
                id: new_id.clone(),
                name: hostname.unwrap_or_else(|| format!("Peer — {address}")),
                address: address.clone(),
                os,
                is_local: false,
                position: [140.0 + offset, 120.0 + offset],
                state: NodeConnectionState::Offline,
            });
            app.mesh_dirty = true;
            new_id
        }
    };

    app.controller.send(ControllerCommand::PairPeer {
        address,
        token,
        slot_node_id: Some(slot_id),
    });
    app.add_machine_modal.open = false;
}

fn show_custom_command_modal(app: &mut RsnmApp, ctx: &Context) {
    if !app.custom_cmd_modal.open {
        return;
    }

    let mut open = app.custom_cmd_modal.open;
    egui::Window::new(
        RichText::new("Add Custom Sandboxed Command")
            .font(theme::headline_font(15.0))
            .color(theme::ON_SURFACE),
    )
    .open(&mut open)
    .collapsible(false)
    .resizable(false)
    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
    .fixed_size(Vec2::new(420.0, 260.0))
    .show(ctx, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;

        ui.label(RichText::new("Module Name").font(theme::ui_font(11.5)).color(theme::ON_SURFACE_MUTED));
        ui.add(
            egui::TextEdit::singleline(&mut app.custom_cmd_modal.name)
                .font(theme::ui_font(12.5))
                .desired_width(f32::INFINITY),
        );

        ui.label(RichText::new("Command").font(theme::ui_font(11.5)).color(theme::ON_SURFACE_MUTED));
        ui.add(
            egui::TextEdit::singleline(&mut app.custom_cmd_modal.command)
                .font(theme::mono_font(12.0))
                .desired_width(f32::INFINITY),
        );

        ui.horizontal(|ui| {
            ui.label(RichText::new("Port").font(theme::ui_font(11.5)).color(theme::ON_SURFACE_MUTED));
            ui.add(
                egui::TextEdit::singleline(&mut app.custom_cmd_modal.port)
                    .font(theme::mono_font(12.0))
                    .desired_width(72.0),
            );
            ui.checkbox(&mut app.custom_cmd_modal.requires_gpu, "Requires GPU");
            ui.checkbox(&mut app.custom_cmd_modal.sync_workspace, "Sync Workspace");
        });

        ui.horizontal(|ui| {
            ui.label(RichText::new("Toolchain").font(theme::ui_font(11.5)).color(theme::ON_SURFACE_MUTED));
            let label = app
                .custom_cmd_modal
                .toolchain
                .map_or("None", ToolchainKind::display_name);
            egui::ComboBox::from_id_salt("custom-tc")
                .selected_text(label)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut app.custom_cmd_modal.toolchain, None, "None");
                    for tc in ToolchainKind::ALL {
                        ui.selectable_value(
                            &mut app.custom_cmd_modal.toolchain,
                            Some(tc),
                            tc.display_name(),
                        );
                    }
                });
        });

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::primary_button(ui, "Add to Palette").clicked() {
                let port = app.custom_cmd_modal.port.trim().parse::<u16>().unwrap_or(8000);
                let requires_gpu = app.custom_cmd_modal.requires_gpu;
                app.palette.push(PaletteTemplate {
                    name: app.custom_cmd_modal.name.trim().to_owned(),
                    badge: if requires_gpu { "GPU" } else { "CPU" }.to_owned(),
                    kind: ModuleKind::CustomCommand,
                    category: if requires_gpu {
                        ModuleCategory::AiGpu
                    } else {
                        ModuleCategory::PortableRuntime
                    },
                    default_port: port,
                    protocol: TunnelProtocol::Tcp,
                    default_command: app.custom_cmd_modal.command.trim().to_owned(),
                    required_toolchain: app.custom_cmd_modal.toolchain,
                    requires_gpu,
                    sync_workspace: app.custom_cmd_modal.sync_workspace,
                });
                app.custom_cmd_modal.open = false;
            }
            if theme::secondary_button(ui, "Cancel").clicked() {
                app.custom_cmd_modal.open = false;
            }
        });
    });

    if !open {
        app.custom_cmd_modal.open = false;
    }
}

fn show_clear_cache_confirm(app: &mut RsnmApp, ctx: &Context) {
    let Some((node_id, kind, label)) = app.confirm_dialogs.clear_cache.clone() else {
        return;
    };

    let mut close = false;
    egui::Window::new(
        RichText::new("Confirm Clear Toolchain Cache")
            .font(theme::headline_font(14.5))
            .color(theme::ON_SURFACE),
    )
    .collapsible(false)
    .resizable(false)
    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
    .fixed_size(Vec2::new(380.0, 130.0))
    .show(ctx, |ui| {
        ui.label(
            RichText::new(format!(
                "Delete cached portable files for {label} on node '{node_id}'? Next run will re-sync or re-download."
            ))
            .font(theme::ui_font(12.0))
            .color(theme::ON_SURFACE_MUTED),
        );
        ui.add_space(12.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::destructive_button(ui, "Confirm Delete").clicked() {
                app.controller
                    .send(ControllerCommand::ClearCache { node_id, kind });
                close = true;
            }
            if theme::secondary_button(ui, "Cancel").clicked() {
                close = true;
            }
        });
    });

    if close {
        app.confirm_dialogs.clear_cache = None;
    }
}

fn show_exit_confirm(app: &mut RsnmApp, ctx: &Context) {
    if !app.confirm_dialogs.exit_while_active {
        return;
    }

    egui::Window::new(
        RichText::new("Active Mesh Session Running")
            .font(theme::headline_font(14.5))
            .color(theme::ON_SURFACE),
    )
    .collapsible(false)
    .resizable(false)
    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
    .fixed_size(Vec2::new(400.0, 140.0))
    .show(ctx, |ui| {
        ui.label(
            RichText::new(format!(
                "There are {} active workload(s) and {} open tunnel(s). Stop all remote jobs and exit cleanly?",
                app.snapshot.running_modules.len(),
                app.snapshot.active_tunnels.len()
            ))
            .font(theme::ui_font(12.0))
            .color(theme::ON_SURFACE_MUTED),
        );
        ui.add_space(12.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::destructive_button(ui, "Stop All & Exit").clicked() {
                app.controller.send(ControllerCommand::StopAll);
                app.confirm_dialogs.exit_while_active = false;
                app.confirm_dialogs.allow_exit = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            if theme::secondary_button(ui, "Cancel").clicked() {
                app.confirm_dialogs.exit_while_active = false;
            }
        });
    });
}

fn show_save_mesh_modal(app: &mut RsnmApp, ctx: &Context) {
    if !app.save_mesh_modal.open {
        return;
    }

    let title = if app.save_mesh_modal.create_blank {
        "Create New Mesh"
    } else {
        "Save Mesh As"
    };
    let mut open = app.save_mesh_modal.open;
    let mut submit = false;

    egui::Window::new(
        RichText::new(title)
            .font(theme::headline_font(15.0))
            .color(theme::ON_SURFACE),
    )
    .open(&mut open)
    .collapsible(false)
    .resizable(false)
    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
    .fixed_size(Vec2::new(380.0, 150.0))
    .show(ctx, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.label(
            RichText::new("Mesh Name (saved to ~/.rsnm/meshes/<name>.toml)")
                .font(theme::ui_font(11.5))
                .color(theme::ON_SURFACE_MUTED),
        );
        let resp = ui.add(
            egui::TextEdit::singleline(&mut app.save_mesh_modal.name)
                .hint_text("e.g. home-lab")
                .font(theme::mono_font(12.5))
                .desired_width(f32::INFINITY),
        );
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            submit = true;
        }
        if let Some(err) = &app.save_mesh_modal.error_msg {
            ui.label(
                RichText::new(err)
                    .font(theme::ui_font(11.5))
                    .color(theme::ON_STATUS_ERROR),
            );
        }
        ui.add_space(4.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let btn_lbl = if app.save_mesh_modal.create_blank {
                "Create & Save"
            } else {
                "Save Mesh"
            };
            if theme::primary_button(ui, btn_lbl).clicked() {
                submit = true;
            }
            if theme::secondary_button(ui, "Cancel").clicked() {
                app.save_mesh_modal.open = false;
            }
        });
    });

    if submit {
        let name = app.save_mesh_modal.name.trim().to_owned();
        if name.is_empty() {
            app.save_mesh_modal.error_msg = Some("Mesh name cannot be empty".to_owned());
        } else {
            let ok = if app.save_mesh_modal.create_blank {
                app.create_new_mesh(&name)
            } else {
                app.save_mesh_as(&name)
            };
            if ok {
                app.save_mesh_modal.open = false;
                app.save_mesh_modal.error_msg = None;
            }
        }
    } else if !open {
        app.save_mesh_modal.open = false;
    }
}
