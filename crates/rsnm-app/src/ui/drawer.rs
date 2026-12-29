//! 216px Collapsible Bottom Drawer: Unified Logs, Active Tunnels & Endpoints, and Toolchains & Workloads.

use chrono::{Local, TimeZone};
use egui::epaint::CornerRadius;
use egui::{Margin, RichText, Sense, Stroke, Ui, Vec2};
use rsnm_protocol::{LogStream, ModuleCategory, TunnelProtocol};

use crate::app::RsnmApp;
use crate::controller::ControllerCommand;
use crate::icons::{self, ActionIcon};
use crate::state::{DrawerTab, LogFilter};
use crate::theme;

/// Renders the bottom telemetry & logs drawer.
pub fn show(app: &mut RsnmApp, ui: &mut Ui) {
    // === Drawer Tab Bar (pinned 36px strip at top of drawer) ===
    let bar_w = ui.available_width();
    egui::Frame::NONE
        .fill(theme::SURFACE_LOW)
        .inner_margin(Margin::symmetric(12, 0))
        .show(ui, |ui| {
            ui.allocate_ui_with_layout(
                Vec2::new((bar_w - 24.0).max(100.0), 35.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;

                    let tunnel_count = app
                        .snapshot
                        .active_tunnels
                        .len()
                        .max(app.graph.edges.len());
                    let tc_count: usize = app
                        .snapshot
                        .telemetry
                        .values()
                        .map(|t| t.installed_toolchains.len())
                        .sum::<usize>()
                        + app.snapshot.running_modules.len();

                    drawer_tab_button(
                        ui,
                        &mut app.drawer_tab,
                        DrawerTab::UnifiedLogs,
                        "Unified Logs",
                        app.logs.len(),
                    );
                    drawer_tab_button(
                        ui,
                        &mut app.drawer_tab,
                        DrawerTab::ActiveTunnels,
                        "Active Tunnels & Endpoints",
                        tunnel_count,
                    );
                    drawer_tab_button(
                        ui,
                        &mut app.drawer_tab,
                        DrawerTab::ToolchainsWorkloads,
                        "Toolchains & Workloads",
                        tc_count,
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;

                        if theme::square_icon_button(
                            ui,
                            22.0,
                            if app.drawer_collapsed {
                                "Expand drawer"
                            } else {
                                "Collapse drawer"
                            },
                            |p, r, c| {
                                icons::paint_action_icon(
                                    p,
                                    r,
                                    if app.drawer_collapsed {
                                        ActionIcon::ChevronRight
                                    } else {
                                        ActionIcon::ChevronDown
                                    },
                                    c,
                                );
                            },
                        )
                        .clicked()
                        {
                            app.drawer_collapsed = !app.drawer_collapsed;
                        }

                        if app.drawer_tab == DrawerTab::UnifiedLogs && !app.drawer_collapsed {
                            for filter in [
                                LogFilter::Runtime,
                                LogFilter::AiGpu,
                                LogFilter::Adb,
                                LogFilter::All,
                            ] {
                                let active = app.log_filter == filter;
                                let btn = egui::Button::new(
                                    RichText::new(filter.label())
                                        .font(theme::ui_font(11.0))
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
                                .min_size(Vec2::new(0.0, 20.0));
                                if ui.add(btn).clicked() {
                                    app.log_filter = filter;
                                }
                            }
                        }
                    });
                },
            );
        });

    if app.drawer_collapsed {
        return;
    }

    ui.separator();

    // === Drawer Body ===
    egui::Frame::NONE
        .fill(theme::SURFACE_LOWEST)
        .show(ui, |ui| match app.drawer_tab {
            DrawerTab::UnifiedLogs => render_logs_tab(app, ui),
            DrawerTab::ActiveTunnels => render_tunnels_tab(app, ui),
            DrawerTab::ToolchainsWorkloads => render_toolchains_tab(app, ui),
        });
}

fn drawer_tab_button(
    ui: &mut Ui,
    current: &mut DrawerTab,
    tab: DrawerTab,
    label: &str,
    count: usize,
) {
    let active = *current == tab;
    let resp = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let lbl = ui.add(
            egui::Button::new(
                RichText::new(label)
                    .font(theme::ui_font(12.0))
                    .color(if active {
                        theme::ON_SURFACE
                    } else {
                        theme::ON_SURFACE_MUTED
                    }),
            )
            .frame(false),
        );
        egui::Frame::NONE
            .fill(theme::SURFACE_HIGHEST)
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(6, 1))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(count.to_string())
                        .font(theme::mono_font(10.5))
                        .color(theme::ON_SURFACE_MUTED),
                );
            });
        lbl
    });

    if resp.inner.clicked() {
        *current = tab;
    }

    if active {
        let r = resp.response.rect;
        ui.painter().line_segment(
            [
                egui::Pos2::new(r.min.x, r.max.y + 5.0),
                egui::Pos2::new(r.max.x, r.max.y + 5.0),
            ],
            Stroke::new(2.0_f32, theme::PRIMARY),
        );
    }
}

fn render_logs_tab(app: &mut RsnmApp, ui: &mut Ui) {
    // Inline filter strip: Node filter, Module filter, Keyword Search, Auto-Scroll toggle (TC-DRW-02)
    let mut node_names: Vec<String> = app
        .logs
        .iter()
        .map(|l| l.node_name.clone())
        .collect();
    node_names.sort();
    node_names.dedup();

    let mut module_names: Vec<String> = app
        .logs
        .iter()
        .map(|l| l.module_label.clone())
        .collect();
    module_names.sort();
    module_names.dedup();

    egui::Frame::NONE
        .fill(theme::SURFACE_LOW)
        .inner_margin(Margin::symmetric(12, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let node_sel = app
                    .log_node_filter
                    .as_deref()
                    .unwrap_or("All Nodes");
                egui::ComboBox::from_id_salt("log-node-filter")
                    .selected_text(RichText::new(node_sel).font(theme::ui_font(11.0)))
                    .width(120.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut app.log_node_filter, None, "All Nodes");
                        for n in &node_names {
                            ui.selectable_value(&mut app.log_node_filter, Some(n.clone()), n);
                        }
                    });

                let mod_sel = app
                    .log_module_filter
                    .as_deref()
                    .unwrap_or("All Modules");
                egui::ComboBox::from_id_salt("log-mod-filter")
                    .selected_text(RichText::new(mod_sel).font(theme::ui_font(11.0)))
                    .width(120.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut app.log_module_filter, None, "All Modules");
                        for m in &module_names {
                            ui.selectable_value(&mut app.log_module_filter, Some(m.clone()), m);
                        }
                    });

                ui.add(
                    egui::TextEdit::singleline(&mut app.log_search)
                        .hint_text("Search logs...")
                        .font(theme::mono_font(11.0))
                        .desired_width(160.0),
                );

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.checkbox(&mut app.log_auto_scroll, "Auto-scroll");
                });
            });
        });

    let search_q = app.log_search.trim().to_lowercase();
    let scroll_out = egui::ScrollArea::vertical()
        .stick_to_bottom(app.log_auto_scroll)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;

                    for entry in &app.logs {
                        let matches_filter = match app.log_filter {
                            LogFilter::All => true,
                            LogFilter::Adb => {
                                entry.category == ModuleCategory::AppDebug
                                    || entry.line.to_lowercase().contains("adb")
                                    || entry.module_label.to_lowercase().contains("emulator")
                            }
                            LogFilter::AiGpu => entry.category == ModuleCategory::AiGpu,
                            LogFilter::Runtime => entry.category == ModuleCategory::PortableRuntime,
                        };
                        if !matches_filter {
                            continue;
                        }
                        if let Some(ref nf) = app.log_node_filter
                            && &entry.node_name != nf
                        {
                            continue;
                        }
                        if let Some(ref mf) = app.log_module_filter
                            && &entry.module_label != mf
                        {
                            continue;
                        }
                        if !search_q.is_empty()
                            && !entry.line.to_lowercase().contains(&search_q)
                            && !entry.module_label.to_lowercase().contains(&search_q)
                            && !entry.node_name.to_lowercase().contains(&search_q)
                        {
                            continue;
                        }

                        let ts = format_timestamp(entry.timestamp_ms);
                        let (node_bg, node_fg) = match entry.category {
                            ModuleCategory::AiGpu => {
                                (theme::STATUS_GPU_CONTAINER, theme::ON_STATUS_GPU)
                            }
                            ModuleCategory::PortableRuntime => {
                                (theme::STATUS_RUNTIME_CONTAINER, theme::ON_STATUS_RUNTIME)
                            }
                            ModuleCategory::AppDebug => {
                                (theme::STATUS_RUNNING_CONTAINER, theme::ON_STATUS_RUNNING)
                            }
                        };
                        let text_col = match entry.stream {
                            LogStream::Stderr => theme::ON_STATUS_ERROR,
                            LogStream::System if entry.line.to_lowercase().contains("failed") || entry.line.to_lowercase().contains("skipped") => {
                                theme::ON_STATUS_WARNING
                            }
                            _ => theme::ON_SURFACE,
                        };

                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            ui.label(
                                RichText::new(ts)
                                    .font(theme::mono_font(11.5))
                                    .color(theme::ON_SURFACE_MUTED),
                            );
                            egui::Frame::NONE
                                .fill(node_bg)
                                .corner_radius(CornerRadius::same(3))
                                .inner_margin(Margin::symmetric(5, 1))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(&entry.node_name)
                                            .font(theme::mono_font(11.0))
                                            .color(node_fg),
                                    );
                                });
                            ui.label(
                                RichText::new(format!("[{}]", entry.module_label))
                                    .font(theme::mono_font(11.5))
                                    .color(theme::ON_SURFACE_MUTED),
                            );
                            ui.label(
                                RichText::new(&entry.line)
                                    .font(theme::mono_font(11.5))
                                    .color(text_col),
                            );
                        });
                    }
                });
        });

    // Pause auto-scroll automatically when the user scrolls upward manually (TC-DRW-02).
    if ui.ctx().input(|i| i.raw_scroll_delta.y > 1.0)
        && scroll_out.inner_rect.contains(
            ui.ctx()
                .pointer_hover_pos()
                .unwrap_or(egui::Pos2::new(-1.0, -1.0)),
        )
    {
        app.log_auto_scroll = false;
    }
}

fn render_tunnels_tab(app: &mut RsnmApp, ui: &mut Ui) {
    let mut copied_url: Option<String> = None;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // Table Header
            egui::Frame::NONE
                .fill(theme::SURFACE_LOW)
                .inner_margin(Margin::symmetric(12, 6))
                .show(ui, |ui| {
                    egui::Grid::new("tunnels-hdr")
                        .num_columns(7)
                        .min_col_width(100.0)
                        .show(ui, |ui| {
                            for h in [
                                "Local URL / Port",
                                "Target Machine",
                                "Remote Port",
                                "Direction",
                                "Protocol",
                                "Status",
                                "Copy",
                            ] {
                                ui.label(
                                    RichText::new(h)
                                        .font(theme::ui_font(11.0))
                                        .color(theme::ON_SURFACE_MUTED),
                                );
                            }
                            ui.end_row();
                        });
                });

            ui.separator();

            egui::Frame::NONE
                .inner_margin(Margin::symmetric(12, 6))
                .show(ui, |ui| {
                    egui::Grid::new("tunnels-rows")
                        .num_columns(7)
                        .min_col_width(100.0)
                        .spacing(Vec2::new(10.0, 6.0))
                        .show(ui, |ui| {
                            if !app.snapshot.active_tunnels.is_empty() {
                                for t in &app.snapshot.active_tunnels {
                                    ui.label(
                                        RichText::new(&t.local_endpoint)
                                            .font(theme::mono_font(11.5))
                                            .color(theme::ON_SURFACE),
                                    );
                                    ui.label(
                                        RichText::new(&t.target_node_name)
                                            .font(theme::ui_font(11.5))
                                            .color(theme::ON_SURFACE),
                                    );
                                    ui.label(
                                        RichText::new(t.remote_port.to_string())
                                            .font(theme::mono_font(11.5))
                                            .color(theme::ON_SURFACE_MUTED),
                                    );
                                    ui.label(
                                        RichText::new(t.direction.short_label())
                                            .font(theme::ui_font(11.0))
                                            .color(theme::ON_SURFACE_MUTED),
                                    );
                                    ui.label(
                                        RichText::new(t.protocol.label())
                                            .font(theme::mono_font(11.5))
                                            .color(protocol_text_color(t.protocol)),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "Active ({} B)",
                                            t.bytes_tx.saturating_add(t.bytes_rx)
                                        ))
                                        .font(theme::ui_font(11.0))
                                        .color(theme::STATUS_RUNNING),
                                    );
                                    if theme::square_icon_button(ui, 20.0, "Copy endpoint", |p, r, c| {
                                        icons::paint_action_icon(p, r, ActionIcon::Copy, c);
                                    })
                                    .clicked()
                                    {
                                        ui.ctx().copy_text(t.local_endpoint.clone());
                                        copied_url = Some(t.local_endpoint.clone());
                                    }
                                    ui.end_row();
                                }
                            } else {
                                // Show planned topology edges ready to activate on Start Session.
                                for edge in &app.graph.edges {
                                    let target_name = app
                                        .graph
                                        .nodes
                                        .iter()
                                        .find(|n| n.id == edge.to_node_id)
                                        .map_or(edge.to_node_id.as_str(), |n| n.name.as_str());
                                    let endpoint = format!("localhost:{}", edge.local_port);
                                    ui.label(
                                        RichText::new(&endpoint)
                                            .font(theme::mono_font(11.5))
                                            .color(theme::ON_SURFACE),
                                    );
                                    ui.label(
                                        RichText::new(target_name)
                                            .font(theme::ui_font(11.5))
                                            .color(theme::ON_SURFACE),
                                    );
                                    ui.label(
                                        RichText::new(edge.remote_port.to_string())
                                            .font(theme::mono_font(11.5))
                                            .color(theme::ON_SURFACE_MUTED),
                                    );
                                    ui.label(
                                        RichText::new(edge.direction.short_label())
                                            .font(theme::ui_font(11.0))
                                            .color(theme::ON_SURFACE_MUTED),
                                    );
                                    ui.label(
                                        RichText::new(edge.protocol.label())
                                            .font(theme::mono_font(11.5))
                                            .color(protocol_text_color(edge.protocol)),
                                    );
                                    ui.label(
                                        RichText::new("Planned")
                                            .font(theme::ui_font(11.0))
                                            .color(theme::ON_SURFACE_MUTED),
                                    );
                                    if theme::square_icon_button(ui, 20.0, "Copy endpoint", |p, r, c| {
                                        icons::paint_action_icon(p, r, ActionIcon::Copy, c);
                                    })
                                    .clicked()
                                    {
                                        ui.ctx().copy_text(endpoint.clone());
                                        copied_url = Some(endpoint);
                                    }
                                    ui.end_row();
                                }
                            }
                        });
                });
        });
    if let Some(url) = copied_url {
        app.status_toast = Some(format!("Copied {url} to clipboard"));
    }
}

fn render_toolchains_tab(app: &mut RsnmApp, ui: &mut Ui) {
    let mut clear_req = None;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;

                    // Active provisioning progress bars (TC-DRW-04)
                    for ((node_id, kind), prog) in &app.snapshot.provision_status {
                        let (badge_bg, badge_fg, badge_dot, badge_txt, bar_frac, bar_col) =
                            match prog.stage {
                                rsnm_protocol::ProvisionStage::Ready => (
                                    theme::STATUS_RUNNING_CONTAINER,
                                    theme::ON_STATUS_RUNNING,
                                    theme::STATUS_RUNNING,
                                    "Cached",
                                    1.0,
                                    theme::STATUS_RUNNING,
                                ),
                                rsnm_protocol::ProvisionStage::Failed => (
                                    theme::STATUS_ERROR_CONTAINER,
                                    theme::ON_STATUS_ERROR,
                                    theme::STATUS_ERROR,
                                    "Failed",
                                    1.0,
                                    theme::STATUS_ERROR,
                                ),
                                _ => {
                                    let frac = prog
                                        .total_bytes
                                        .filter(|&t| t > 0)
                                        .map_or(0.55, |t| prog.bytes_transferred as f32 / t as f32);
                                    (
                                        theme::STATUS_WARNING_CONTAINER,
                                        theme::ON_STATUS_WARNING,
                                        theme::STATUS_WARNING,
                                        "Provisioning",
                                        frac,
                                        theme::STATUS_WARNING,
                                    )
                                }
                            };
                        egui::Frame::NONE
                            .fill(theme::SURFACE_CONTAINER)
                            .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(10, 6))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    theme::pill_badge(
                                        ui,
                                        badge_txt,
                                        badge_bg,
                                        badge_fg,
                                        badge_dot.gamma_multiply(0.4),
                                        Some(badge_dot),
                                        true,
                                    );
                                    ui.label(
                                        RichText::new(format!("{} • {}", kind.display_name(), node_id))
                                            .font(theme::mono_font(11.5))
                                            .color(theme::ON_SURFACE),
                                    );
                                    theme::resource_bar(ui, 120.0, bar_frac, bar_col);
                                    ui.label(
                                        RichText::new(&prog.message)
                                            .font(theme::ui_font(11.0))
                                            .color(theme::ON_SURFACE_MUTED),
                                    );
                                });
                            });
                    }

                    // Cached portable toolchains with disk sizes + Clear Cache
                    for (node_id, tel) in &app.snapshot.telemetry {
                        for tc in &tel.installed_toolchains {
                            let mb = tc.disk_size_bytes as f64 / (1024.0 * 1024.0);
                            egui::Frame::NONE
                                .fill(theme::SURFACE_CONTAINER)
                                .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(Margin::symmetric(10, 6))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        theme::pill_badge(
                                            ui,
                                            "Cached",
                                            theme::STATUS_RUNNING_CONTAINER,
                                            theme::ON_STATUS_RUNNING,
                                            theme::STATUS_RUNNING.gamma_multiply(0.4),
                                            Some(theme::STATUS_RUNNING),
                                            true,
                                        );
                                        ui.label(
                                            RichText::new(format!("{} {}", tc.kind.display_name(), tc.version))
                                                .font(theme::mono_font(11.5))
                                                .color(theme::ON_SURFACE),
                                        );
                                        ui.label(
                                            RichText::new(format!("{} • {:.1} MB • {}", tel.hostname, mb, tc.source))
                                                .font(theme::ui_font(11.0))
                                                .color(theme::ON_SURFACE_MUTED),
                                        );
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            if theme::secondary_button(ui, "Clear Cache").clicked() {
                                                clear_req = Some((
                                                    node_id.clone(),
                                                    Some(tc.kind),
                                                    tc.kind.display_name().to_owned(),
                                                ));
                                            }
                                        });
                                    });
                                });
                        }
                    }

                    for module in &app.graph.modules {
                        let running = app.snapshot.running_modules.contains(&module.id);
                        let host_name = app
                            .graph
                            .nodes
                            .iter()
                            .find(|n| n.id == module.assigned_node_id)
                            .map_or(module.assigned_node_id.as_str(), |n| n.name.as_str());
                        let tc_str = module
                            .required_toolchain
                            .map_or("Native Sandbox", |t| t.display_name());

                        egui::Frame::NONE
                            .fill(theme::SURFACE_CONTAINER)
                            .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(10, 6))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let (dot_r, _) =
                                        ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                                    ui.painter().circle_filled(
                                        dot_r.center(),
                                        3.5,
                                        if running {
                                            theme::STATUS_RUNTIME
                                        } else {
                                            theme::STATUS_IDLE
                                        },
                                    );
                                    ui.label(
                                        RichText::new(&module.name)
                                            .font(theme::mono_font(11.5))
                                            .color(theme::ON_SURFACE),
                                    );
                                    ui.label(
                                        RichText::new(format!("{tc_str} • {host_name}"))
                                            .font(theme::ui_font(11.5))
                                            .color(theme::ON_SURFACE_MUTED),
                                    );

                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if theme::square_icon_button(
                                                ui,
                                                22.0,
                                                "Stop workload",
                                                |p, r, c| {
                                                    icons::paint_action_icon(
                                                        p,
                                                        r,
                                                        ActionIcon::Stop,
                                                        c,
                                                    );
                                                },
                                            )
                                            .clicked()
                                            {
                                                app.controller.send(
                                                    ControllerCommand::StopModule {
                                                        node_id: module.assigned_node_id.clone(),
                                                        module_id: module.id.clone(),
                                                    },
                                                );
                                            }
                                            if theme::square_icon_button(
                                                ui,
                                                22.0,
                                                "Restart workload",
                                                |p, r, c| {
                                                    icons::paint_action_icon(
                                                        p,
                                                        r,
                                                        ActionIcon::Refresh,
                                                        c,
                                                    );
                                                },
                                            )
                                            .clicked()
                                            {
                                                app.controller.send(
                                                    ControllerCommand::RestartModule {
                                                        node_id: module.assigned_node_id.clone(),
                                                        module_id: module.id.clone(),
                                                    },
                                                );
                                            }
                                        },
                                    );
                                });
                            });
                    }
                });
        });
    if let Some(req) = clear_req {
        app.confirm_dialogs.clear_cache = Some(req);
    }
}

fn protocol_text_color(proto: TunnelProtocol) -> egui::Color32 {
    match proto {
        TunnelProtocol::Adb | TunnelProtocol::Dap | TunnelProtocol::VmService | TunnelProtocol::DevTools => {
            theme::ON_STATUS_RUNNING
        }
        TunnelProtocol::AiApi => theme::ON_STATUS_GPU,
        TunnelProtocol::LlamaRpc => theme::ON_STATUS_WARNING,
        TunnelProtocol::Tcp => theme::ON_STATUS_RUNTIME,
    }
}

fn format_timestamp(ms: u64) -> String {
    let secs = i64::try_from(ms / 1000).unwrap_or(0);
    let nanos = u32::try_from((ms % 1000) * 1_000_000).unwrap_or(0);
    Local
        .timestamp_opt(secs, nanos)
        .single()
        .map_or_else(|| "00:00:00.000".to_owned(), |dt| dt.format("%H:%M:%S%.3f").to_string())
}
