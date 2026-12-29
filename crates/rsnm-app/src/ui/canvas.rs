//! Interactive center obsidian dot-grid topology canvas with draggable machine cards,
//! drag-and-drop module assignment, live hardware bars, and animated dashed cubic-bezier tunnels.

use std::collections::HashMap;

use egui::epaint::CornerRadius;
use egui::{Color32, Margin, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2};
use rsnm_protocol::{
    ModuleCategory, ModuleInstance, NodeCard, NodeConnectionState, NodeId, TunnelProtocol,
};

use crate::app::RsnmApp;
use crate::controller::ControllerCommand;
use crate::icons::{self, ActionIcon};
use crate::state::{DragPayload, InspectorTab, Selection, eval_cubic_bezier};
use crate::theme;

const CARD_LOGICAL_WIDTH: f32 = 280.0;

/// Renders the center dot-grid topology canvas.
pub fn show(app: &mut RsnmApp, ui: &mut Ui) {
    let viewport = ui.max_rect();
    let bg_response = ui.allocate_rect(viewport, Sense::click_and_drag());

    // Pan on middle-drag or background drag (when not dragging a module payload).
    if app.dragging.is_none()
        && (bg_response.dragged_by(egui::PointerButton::Middle)
            || bg_response.dragged_by(egui::PointerButton::Primary))
    {
        app.camera.pan += bg_response.drag_delta();
        app.user_panned_canvas = true;
    }

    // Re-fit automatically on startup and whenever the window resizes before manual panning.
    let size_changed = (viewport.size() - app.last_canvas_size).length_sq() > 16.0;
    if (app.needs_initial_fit || (!app.user_panned_canvas && size_changed))
        && viewport.width() > 360.0
        && viewport.height() > 240.0
    {
        let positions: Vec<[f32; 2]> = app.graph.nodes.iter().map(|n| n.position).collect();
        app.camera.fit_nodes(viewport, &positions);
        app.needs_initial_fit = false;
        app.last_canvas_size = viewport.size();
    }

    // Scroll-wheel zoom centered on cursor.
    if bg_response.hovered() {
        let scroll_y = ui.ctx().input(|i| i.raw_scroll_delta.y);
        if scroll_y.abs() > 0.5 {
            let old_zoom = app.camera.zoom;
            let factor = if scroll_y > 0.0 { 1.08 } else { 0.92 };
            app.camera.set_zoom(old_zoom * factor);
            if let Some(pointer) = ui.ctx().pointer_hover_pos() {
                let rel = pointer - viewport.min - app.camera.pan;
                let ratio = app.camera.zoom / old_zoom;
                app.camera.pan -= rel * (ratio - 1.0);
            }
        }
    }

    let painter = ui.painter_at(viewport);

    // 1. Deep Obsidian Background + 20px Dot-Grid Texture
    painter.rect_filled(viewport, 0.0, theme::SURFACE_LOWEST);
    paint_dot_grid(&painter, viewport, app.camera.pan, app.camera.zoom);

    // 2. Compute screen rects of every Machine Card first so edges anchor accurately.
    // Keep card box readable even when zoomed out (fonts don't scale below 1.0 in egui).
    let card_scale = app.camera.zoom.max(0.95);
    let mut card_rects: HashMap<NodeId, Rect> = HashMap::with_capacity(app.graph.nodes.len());
    for node in &app.graph.nodes {
        let mod_count = app
            .graph
            .modules
            .iter()
            .filter(|m| m.assigned_node_id == node.id)
            .count();
        let logical_h = 176.0 + (mod_count.max(1) as f32) * 38.0 + 14.0;
        let top_left = app
            .camera
            .to_screen(viewport, Pos2::new(node.position[0], node.position[1]));
        let size = Vec2::new(CARD_LOGICAL_WIDTH * card_scale, logical_h * card_scale);
        card_rects.insert(node.id.clone(), Rect::from_min_size(top_left, size));
    }

    // 3. Paint Animated Dashed Cubic-Bezier Tunnel Edges (collect pill specs to paint ABOVE cards)
    let time = ui.ctx().input(|i| i.time) as f32;
    let edges_snapshot = app.graph.edges.clone();
    let mut pair_counts: HashMap<(NodeId, NodeId), usize> = HashMap::new();
    let mut pair_seen: HashMap<(NodeId, NodeId), usize> = HashMap::new();
    for edge in &edges_snapshot {
        let key = canonical_pair(&edge.from_node_id, &edge.to_node_id);
        *pair_counts.entry(key).or_default() += 1;
    }

    let mut pill_draws: Vec<(String, String, Pos2, Color32, bool)> = Vec::new();
    for edge in &edges_snapshot {
        let (Some(&from_rect), Some(&to_rect)) = (
            card_rects.get(&edge.from_node_id),
            card_rects.get(&edge.to_node_id),
        ) else {
            continue;
        };
        if edge.from_node_id == edge.to_node_id {
            continue;
        }

        let key = canonical_pair(&edge.from_node_id, &edge.to_node_id);
        let total_for_pair = pair_counts.get(&key).copied().unwrap_or(1);
        let idx_in_pair = {
            let entry = pair_seen.entry(key).or_default();
            let current = *entry;
            *entry += 1;
            current
        };
        let lane_offset = (idx_in_pair as f32 - (total_for_pair as f32 - 1.0) * 0.5) * 48.0 * app.camera.zoom;

        let (p0, p1, p2, p3) = compute_edge_bezier(from_rect, to_rect, lane_offset);
        let color = protocol_color(edge.protocol);
        let is_selected = matches!(&app.selection, Some(Selection::Edge(id)) if id == &edge.id);
        let is_active = edge.active
            || app.snapshot.session_active
            || app.snapshot.active_tunnels.iter().any(|t| t.id == edge.id);

        paint_animated_dashed_bezier(
            &painter,
            p0,
            p1,
            p2,
            p3,
            if is_selected { theme::PRIMARY } else { color },
            if is_selected { 2.4 } else { 1.75 },
            if is_active { time * 26.0 } else { 0.0 },
        );

        let mid = eval_cubic_bezier(p0, p1, p2, p3, 0.5);
        pill_draws.push((edge.id.clone(), edge.label.clone(), mid, color, is_selected));
    }

    // 4. Render Draggable Machine Cards + Assigned Module Drop Zones
    let pointer_pos = ui.ctx().pointer_hover_pos();
    let pointer_released = ui.ctx().input(|i| i.pointer.any_released());
    let mut dropped_on_node: Option<NodeId> = None;
    let mut card_drag_deltas: Vec<(usize, Vec2)> = Vec::new();
    let mut toggle_module_cmd: Option<(NodeId, String, bool)> = None;

    let nodes_len = app.graph.nodes.len();
    for idx in 0..nodes_len {
        let node = app.graph.nodes[idx].clone();
        let Some(&card_rect) = card_rects.get(&node.id) else {
            continue;
        };

        let is_drop_hovered = app.dragging.is_some()
            && pointer_pos.is_some_and(|p| card_rect.contains(p));
        if is_drop_hovered && pointer_released {
            dropped_on_node = Some(node.id.clone());
        }

        let is_node_selected = matches!(&app.selection, Some(Selection::Machine(id)) if id == &node.id);
        let card_border = if is_drop_hovered || is_node_selected {
            theme::PRIMARY
        } else {
            theme::OUTLINE_VARIANT
        };

        // Subtle ambient drop shadow + card body
        let shadow_rect = card_rect.translate(Vec2::new(0.0, 4.0));
        painter.rect_filled(
            shadow_rect,
            CornerRadius::same(10),
            Color32::from_black_alpha(90),
        );
        painter.rect_filled(card_rect, CornerRadius::same(10), theme::SURFACE_CONTAINER);
        painter.rect_stroke(
            card_rect,
            CornerRadius::same(10),
            Stroke::new(if is_drop_hovered { 1.8_f32 } else { 1.0_f32 }, card_border),
            StrokeKind::Inside,
        );

        // Header drag region for moving the card smoothly on canvas.
        let header_rect = Rect::from_min_size(
            card_rect.min,
            Vec2::new(card_rect.width(), 52.0 * app.camera.zoom),
        );
        let header_resp = ui.interact(
            header_rect,
            ui.id().with(("node-card-header", &node.id)),
            Sense::click_and_drag(),
        );
        if header_resp.clicked() {
            app.selection = Some(Selection::Machine(node.id.clone()));
            app.inspector_tab = InspectorTab::HostMachine;
        }
        if app.dragging.is_none() && header_resp.dragged_by(egui::PointerButton::Primary) {
            card_drag_deltas.push((idx, header_resp.drag_delta() / app.camera.zoom));
        }

        // Render interior card contents inside a scoped child UI positioned at `card_rect`.
        let child_rect = card_rect.shrink(10.0 * app.camera.zoom.min(1.0));
        let mut child_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(child_rect)
                .layout(egui::Layout::top_down(egui::Align::LEFT)),
        );
        child_ui.set_clip_rect(card_rect.intersect(viewport));
        render_machine_card_contents(
            app,
            &mut child_ui,
            &node,
            is_drop_hovered,
            &mut toggle_module_cmd,
        );
    }

    // Apply card drags after loop
    for (idx, delta) in card_drag_deltas {
        if let Some(node) = app.graph.nodes.get_mut(idx) {
            node.position[0] += delta.x;
            node.position[1] += delta.y;
        }
    }

    // 4b. Paint Clickable Tunnel Midpoint Pills ABOVE cards so labels are always crisp & unobstructed
    let mut clicked_edge: Option<String> = None;
    for (edge_id, label, mid, color, is_selected) in pill_draws {
        let pill_w = (label.len() as f32 * 6.8 + 26.0).max(86.0);
        let pill_rect = Rect::from_center_size(mid, Vec2::new(pill_w, 22.0));
        let pill_resp = ui.interact(
            pill_rect,
            ui.id().with(("edge-pill", &edge_id)),
            Sense::click(),
        );
        painter.rect_filled(pill_rect, CornerRadius::same(11), theme::SURFACE_CONTAINER);
        theme::stroke_rect(
            &painter,
            pill_rect,
            11,
            if is_selected || pill_resp.hovered() {
                color
            } else {
                color.gamma_multiply(0.55)
            },
        );
        painter.circle_filled(
            Pos2::new(pill_rect.min.x + 10.0, pill_rect.center().y),
            3.0,
            color,
        );
        painter.text(
            Pos2::new(pill_rect.min.x + 18.0, pill_rect.center().y),
            egui::Align2::LEFT_CENTER,
            &label,
            theme::mono_font(11.0),
            theme::ON_SURFACE,
        );
        if pill_resp.clicked() {
            clicked_edge = Some(edge_id);
        }
    }
    if let Some(edge_id) = clicked_edge {
        app.selection = Some(Selection::Edge(edge_id));
        app.inspector_tab = InspectorTab::Module;
    }

    // Apply module Play/Stop clicks
    if let Some((node_id, module_id, is_running)) = toggle_module_cmd {
        if is_running {
            app.controller.send(ControllerCommand::StopModule {
                node_id,
                module_id,
            });
        } else {
            app.controller.send(ControllerCommand::StartModule {
                graph: app.graph.clone(),
                module_id,
            });
        }
    }

    // Handle Drop of DragPayload onto a Machine Card
    if let Some(target_node_id) = dropped_on_node
        && let Some(payload) = app.dragging.take()
    {
        match payload {
            DragPayload::PaletteTemplate(tpl) => {
                let instance = tpl.instantiate(target_node_id);
                let new_id = instance.id.clone();
                app.graph.modules.push(instance);
                app.graph.auto_wire_edges();
                app.selection = Some(Selection::Module(new_id));
                app.inspector_tab = InspectorTab::Module;
                app.recompute_validation();
            }
            DragPayload::AssignedModule { module_id, .. } => {
                if app.graph.reassign_module(&module_id, &target_node_id) {
                    app.selection = Some(Selection::Module(module_id));
                    app.inspector_tab = InspectorTab::Module;
                    app.recompute_validation();
                }
            }
        }
    } else if pointer_released && app.dragging.is_some() {
        app.dragging = None;
    }

    // 5. Floating Top-Left Status Strip ("● Mesh Active   N Tunnels")
    let status_pos = viewport.min + Vec2::new(14.0, 14.0);
    let mut status_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_size(status_pos, Vec2::new(260.0, 32.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    egui::Frame::NONE
        .fill(theme::SURFACE_CONTAINER.gamma_multiply(0.95))
        .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 5))
        .show(&mut status_ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (dot_r, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                ui.painter().circle_filled(
                    dot_r.center(),
                    3.5,
                    if app.snapshot.session_active {
                        theme::STATUS_RUNNING
                    } else {
                        theme::PRIMARY
                    },
                );
                ui.label(
                    RichText::new(if app.snapshot.session_active {
                        "Mesh Active"
                    } else {
                        "Mesh Ready"
                    })
                    .font(theme::ui_font(11.5))
                    .color(theme::ON_SURFACE),
                );
                let tunnel_count = app
                    .snapshot
                    .active_tunnels
                    .len()
                    .max(app.graph.edges.len());
                ui.label(
                    RichText::new(format!("{tunnel_count} Tunnels"))
                        .font(theme::mono_font(11.5))
                        .color(theme::ON_SURFACE_MUTED),
                );
            });
        });

    // 6. Floating Top-Right Zoom & Fit Controls (`- 100% + | Fit`)
    let zoom_rect = Rect::from_min_size(
        Pos2::new(viewport.max.x - 134.0, viewport.min.y + 14.0),
        Vec2::new(120.0, 28.0),
    );
    let mut zoom_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(zoom_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    egui::Frame::NONE
        .fill(theme::SURFACE_CONTAINER)
        .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(4, 2))
        .show(&mut zoom_ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if theme::square_icon_button(ui, 22.0, "Zoom out", |p, r, c| {
                    icons::paint_action_icon(p, r, ActionIcon::Minus, c);
                })
                .clicked()
                {
                    let next = app.camera.zoom - 0.1;
                    app.camera.set_zoom(next);
                }

                ui.label(
                    RichText::new(format!("{:.0}%", app.camera.zoom * 100.0))
                        .font(theme::mono_font(11.0))
                        .color(theme::ON_SURFACE),
                );

                if theme::square_icon_button(ui, 22.0, "Zoom in", |p, r, c| {
                    icons::paint_action_icon(p, r, ActionIcon::Plus, c);
                })
                .clicked()
                {
                    let next = app.camera.zoom + 0.1;
                    app.camera.set_zoom(next);
                }

                let (div_r, _) = ui.allocate_exact_size(Vec2::new(1.0, 14.0), Sense::hover());
                ui.painter().rect_filled(div_r, 0.0, theme::OUTLINE_VARIANT);

                if theme::square_icon_button(ui, 22.0, "Fit to screen", |p, r, c| {
                    icons::paint_action_icon(p, r, ActionIcon::FitScreen, c);
                })
                .clicked()
                {
                    let positions: Vec<[f32; 2]> =
                        app.graph.nodes.iter().map(|n| n.position).collect();
                    app.camera.fit_nodes(viewport, &positions);
                }
            });
        });

    // 6b. Empty-Mesh CTA Banner when no remote peers are paired yet (TC-CNV-09)
    let paired_remotes = app
        .graph
        .nodes
        .iter()
        .filter(|n| {
            !n.is_local
                && matches!(
                    app.snapshot.peer_states.get(&n.id).copied().unwrap_or(n.state),
                    NodeConnectionState::Ready | NodeConnectionState::Syncing
                )
        })
        .count();
    if paired_remotes == 0 {
        let cta_rect = Rect::from_min_size(
            Pos2::new(viewport.min.x + 14.0, viewport.max.y - 42.0),
            Vec2::new(430.0, 30.0),
        );
        let mut cta_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(cta_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        egui::Frame::NONE
            .fill(theme::SURFACE_CONTAINER.gamma_multiply(0.95))
            .stroke(Stroke::new(1.0_f32, theme::PRIMARY.gamma_multiply(0.45)))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(10, 4))
            .show(&mut cta_ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("No remote nodes paired — discover via LAN or")
                            .font(theme::ui_font(11.5))
                            .color(theme::ON_SURFACE_MUTED),
                    );
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("+ Add Node")
                                    .font(theme::ui_font(11.5))
                                    .color(theme::SECONDARY),
                            )
                            .frame(false),
                        )
                        .clicked()
                    {
                        app.add_machine_modal.open = true;
                        app.add_machine_modal.status_msg = None;
                    }
                });
            });
    }

    // 7. Floating Ghost Card when Dragging a Module
    if let Some(payload) = &app.dragging
        && let Some(pos) = ui.ctx().pointer_hover_pos()
    {
        let label = match payload {
            DragPayload::PaletteTemplate(t) => t.name.as_str(),
            DragPayload::AssignedModule { name, .. } => name.as_str(),
        };
        let ghost = Rect::from_center_size(pos + Vec2::new(12.0, -8.0), Vec2::new(172.0, 30.0));
        let overlay = ui.ctx().layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::new("drag_ghost"),
        ));
        overlay.rect_filled(ghost, CornerRadius::same(6), theme::SURFACE_HIGH);
        theme::stroke_rect(&overlay, ghost, 6, theme::PRIMARY);
        overlay.text(
            ghost.center(),
            egui::Align2::CENTER_CENTER,
            label,
            theme::ui_font(12.0),
            theme::ON_SURFACE,
        );
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    }

    // Keep subtle dashed tunnel animation smooth.
    if app.snapshot.session_active || !app.snapshot.active_tunnels.is_empty() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(33));
    }
}

fn render_machine_card_contents(
    app: &mut RsnmApp,
    ui: &mut Ui,
    node: &NodeCard,
    is_drop_hovered: bool,
    toggle_module_cmd: &mut Option<(NodeId, String, bool)>,
) {
    let tel = app.snapshot.telemetry.get(&node.id).cloned();
    let state = app
        .snapshot
        .peer_states
        .get(&node.id)
        .copied()
        .unwrap_or(node.state);
    let display_name = app
        .snapshot
        .peer_names
        .get(&node.id)
        .cloned()
        .unwrap_or_else(|| node.name.clone());
    let display_addr = app
        .snapshot
        .peer_addresses
        .get(&node.id)
        .cloned()
        .unwrap_or_else(|| node.address.clone());

    let is_mini = display_name.to_lowercase().contains("mini")
        || display_name.to_lowercase().contains("data");
    let os_icon_color = if is_mini {
        theme::STATUS_RUNTIME
    } else if tel.as_ref().is_some_and(rsnm_protocol::HardwareTelemetry::has_dedicated_gpu)
        || display_name.to_lowercase().contains("rtx")
    {
        theme::STATUS_GPU
    } else {
        theme::PRIMARY
    };

    // Row 1: OS Icon + Title + Status Pill
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (icon_box, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
        ui.painter()
            .rect_filled(icon_box, CornerRadius::same(5), theme::SURFACE_HIGH);
        theme::stroke_rect(ui.painter(), icon_box, 5, theme::OUTLINE_VARIANT);
        icons::paint_os_icon(
            ui.painter(),
            icon_box.shrink(5.0),
            tel.as_ref().map_or(node.os, |t| t.os),
            is_mini,
            os_icon_color,
        );

        ui.label(
            RichText::new(&display_name)
                .font(theme::headline_font(13.5))
                .color(theme::ON_SURFACE),
        );

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (bg, fg, dot) = match state {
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
            theme::pill_badge(
                ui,
                state.badge_label(),
                bg,
                fg,
                dot.gamma_multiply(0.35),
                Some(dot),
                true,
            );
        });
    });

    // Row 2: IP Address + RTT Latency
    ui.horizontal(|ui| {
        ui.add_space(30.0);
        let ip_only = display_addr
            .split(':')
            .next()
            .unwrap_or(&display_addr);
        ui.label(
            RichText::new(ip_only)
                .font(theme::mono_font(11.0))
                .color(theme::ON_SURFACE_MUTED),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let rtt = tel.as_ref().map_or(0.0, |t| t.rtt_ms);
            let rtt_str = if state == NodeConnectionState::Offline {
                "offline".to_owned()
            } else if node.is_local {
                "0.2 ms".to_owned()
            } else {
                format!("{rtt:.1} ms")
            };
            ui.label(
                RichText::new(rtt_str)
                    .font(theme::mono_font(11.0))
                    .color(if state == NodeConnectionState::Offline {
                        theme::ON_SURFACE_MUTED
                    } else {
                        theme::STATUS_RUNNING
                    }),
            );
        });
    });

    ui.add_space(4.0);

    // Row 3: Live Resource Telemetry Strip (`CPU`, `RAM`, `GPU`)
    let (cpu_frac, cpu_txt, ram_frac, ram_txt, gpu_frac, gpu_txt, gpu_color) = match &tel {
        Some(t) => {
            let cf = (t.cpu_usage_pct / 100.0).clamp(0.0, 1.0);
            let ct = format!("{:.0}%", t.cpu_usage_pct);
            let rf = t.ram_ratio();
            let rt = format!(
                "{:.1} / {:.0}G",
                t.ram_used_mb as f64 / 1024.0,
                t.ram_total_mb as f64 / 1024.0
            );
            let (gf, gt, gc) = match &t.gpu {
                Some(g) => (
                    t.vram_ratio(),
                    g.compact_label(),
                    if g.is_dedicated() {
                        theme::STATUS_GPU
                    } else {
                        theme::STATUS_IDLE
                    },
                ),
                None => (0.0, "None • 0G".to_owned(), theme::STATUS_IDLE),
            };
            (cf, ct, rf, rt, gf, gt, gc)
        }
        None => (
            0.0,
            "—".to_owned(),
            0.0,
            "— / —".to_owned(),
            0.0,
            "Pair node".to_owned(),
            theme::STATUS_IDLE,
        ),
    };

    egui::Frame::NONE
        .fill(theme::SURFACE_LOW)
        .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            let bar_w = (ui.available_width() - 122.0).max(40.0);
            telemetry_bar_row(ui, "CPU", bar_w, cpu_frac, theme::PRIMARY, &cpu_txt, theme::ON_SURFACE);
            telemetry_bar_row(ui, "RAM", bar_w, ram_frac, theme::STATUS_RUNTIME, &ram_txt, theme::ON_SURFACE);
            telemetry_bar_row(
                ui,
                "GPU",
                bar_w,
                gpu_frac,
                gpu_color,
                &gpu_txt,
                if gpu_color == theme::STATUS_GPU {
                    theme::ON_STATUS_GPU
                } else {
                    theme::ON_SURFACE_MUTED
                },
            );
        });

    ui.add_space(6.0);

    // Row 4: Assigned Modules Drop Zone
    let assigned_modules: Vec<ModuleInstance> = app
        .graph
        .modules
        .iter()
        .filter(|m| m.assigned_node_id == node.id)
        .cloned()
        .collect();

    if assigned_modules.is_empty() {
        let drop_hint = if is_drop_hovered {
            "Release to assign module here"
        } else {
            "Drop modules here"
        };
        egui::Frame::NONE
            .fill(theme::SURFACE_LOW)
            .stroke(Stroke::new(
                1.0_f32,
                if is_drop_hovered {
                    theme::PRIMARY
                } else {
                    theme::OUTLINE_VARIANT
                },
            ))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(8, 8))
            .show(ui, |ui| {
                ui.centered_and_justified(|ui| {
                    ui.label(
                        RichText::new(drop_hint)
                            .font(theme::ui_font(11.5))
                            .color(if is_drop_hovered {
                                theme::SECONDARY
                            } else {
                                theme::ON_SURFACE_MUTED
                            }),
                    );
                });
            });
    } else {
        for module in &assigned_modules {
            render_assigned_module_row(app, ui, node, module, toggle_module_cmd);
            ui.add_space(4.0);
        }
    }
}

fn telemetry_bar_row(
    ui: &mut Ui,
    label: &str,
    bar_w: f32,
    fraction: f32,
    bar_color: Color32,
    value: &str,
    value_color: Color32,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.add_sized(
            [28.0, 14.0],
            egui::Label::new(
                RichText::new(label)
                    .font(theme::ui_font(10.5))
                    .color(theme::ON_SURFACE_MUTED),
            ),
        );
        theme::resource_bar(ui, bar_w, fraction, bar_color);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(value)
                    .font(theme::mono_font(11.0))
                    .color(value_color),
            );
        });
    });
}

fn render_assigned_module_row(
    app: &mut RsnmApp,
    ui: &mut Ui,
    node: &NodeCard,
    module: &ModuleInstance,
    toggle_module_cmd: &mut Option<(NodeId, String, bool)>,
) {
    let is_selected = matches!(&app.selection, Some(Selection::Module(id)) if id == &module.id);
    let is_running = app.snapshot.running_modules.contains(&module.id);
    let no_gpu_issue = app
        .validation_issues
        .iter()
        .find(|i| i.code == "NO_GPU" && i.module_id.as_deref() == Some(module.id.as_str()))
        .map(|i| i.message.clone());
    let has_no_gpu_warning = no_gpu_issue.is_some();

    let border_col = if is_selected {
        theme::PRIMARY
    } else if has_no_gpu_warning {
        theme::STATUS_WARNING.gamma_multiply(0.65)
    } else {
        theme::OUTLINE_VARIANT
    };

    let dot_col = if has_no_gpu_warning {
        theme::STATUS_WARNING
    } else if is_running {
        match module.category {
            ModuleCategory::AiGpu => theme::STATUS_GPU,
            ModuleCategory::PortableRuntime => theme::STATUS_RUNTIME,
            ModuleCategory::AppDebug => theme::STATUS_RUNNING,
        }
    } else {
        match module.category {
            ModuleCategory::AiGpu => theme::STATUS_GPU.gamma_multiply(0.7),
            ModuleCategory::PortableRuntime => theme::STATUS_RUNTIME.gamma_multiply(0.7),
            ModuleCategory::AppDebug => theme::STATUS_IDLE,
        }
    };

    let row_size = Vec2::new(ui.available_width(), 32.0);
    let (row_rect, row_resp) = ui.allocate_exact_size(row_size, Sense::click_and_drag());

    let painter = ui.painter();
    painter.rect_filled(row_rect, CornerRadius::same(6), theme::SURFACE_HIGH);
    theme::stroke_rect(
        painter,
        row_rect,
        6,
        if row_resp.hovered() && !is_selected {
            theme::PRIMARY.gamma_multiply(0.6)
        } else {
            border_col
        },
    );

    // Drag grip + status dot + name
    let grip_rect = Rect::from_min_size(row_rect.min + Vec2::new(6.0, 9.0), Vec2::splat(14.0));
    icons::paint_action_icon(painter, grip_rect, ActionIcon::DragGrip, theme::ON_SURFACE_MUTED);
    painter.circle_filled(Pos2::new(grip_rect.max.x + 6.0, row_rect.center().y), 3.5, dot_col);

    painter.text(
        Pos2::new(grip_rect.max.x + 15.0, row_rect.center().y),
        egui::Align2::LEFT_CENTER,
        truncate_str(&module.name, 19),
        theme::ui_font(11.5),
        theme::ON_SURFACE,
    );

    // Right-aligned Stop/Play button
    let btn_rect = Rect::from_min_size(
        Pos2::new(row_rect.max.x - 24.0, row_rect.center().y - 10.0),
        Vec2::splat(20.0),
    );
    let btn_resp = ui.interact(
        btn_rect,
        ui.id().with(("mod-action", &module.id)),
        Sense::click(),
    );
    if btn_resp.hovered() {
        painter.rect_filled(btn_rect, CornerRadius::same(4), theme::SURFACE_BRIGHT);
    }
    icons::paint_action_icon(
        painter,
        btn_rect.shrink(4.0),
        if is_running {
            ActionIcon::Stop
        } else {
            ActionIcon::Play
        },
        if btn_resp.hovered() {
            theme::ON_SURFACE
        } else {
            theme::ON_SURFACE_MUTED
        },
    );
    if btn_resp.clicked() {
        *toggle_module_cmd = Some((node.id.clone(), module.id.clone(), is_running));
    }

    // Either Amber "⚠ No GPU" badge OR monospace `:port`
    if has_no_gpu_warning {
        let warn_rect = Rect::from_min_size(
            Pos2::new(btn_rect.min.x - 62.0, row_rect.center().y - 9.0),
            Vec2::new(58.0, 18.0),
        );
        painter.rect_filled(warn_rect, CornerRadius::same(4), theme::STATUS_WARNING_CONTAINER);
        theme::stroke_rect(
            painter,
            warn_rect,
            4,
            theme::STATUS_WARNING.gamma_multiply(0.45),
        );
        let tri = Rect::from_min_size(warn_rect.min + Vec2::new(4.0, 3.0), Vec2::splat(11.0));
        icons::paint_action_icon(painter, tri, ActionIcon::Warning, theme::ON_STATUS_WARNING);
        painter.text(
            Pos2::new(tri.max.x + 3.0, warn_rect.center().y),
            egui::Align2::LEFT_CENTER,
            "No GPU",
            theme::ui_font(10.0),
            theme::ON_STATUS_WARNING,
        );
    } else if let Some(port) = module.primary_port() {
        let port_col = match module.category {
            ModuleCategory::AiGpu => theme::ON_STATUS_GPU,
            ModuleCategory::PortableRuntime => theme::ON_STATUS_RUNTIME,
            ModuleCategory::AppDebug => theme::ON_SURFACE_MUTED,
        };
        painter.text(
            Pos2::new(btn_rect.min.x - 6.0, row_rect.center().y),
            egui::Align2::RIGHT_CENTER,
            format!(":{port}"),
            theme::mono_font(11.0),
            port_col,
        );
    }

    if row_resp.clicked() && !btn_resp.clicked() {
        app.selection = Some(Selection::Module(module.id.clone()));
        app.inspector_tab = InspectorTab::Module;
    }

    if row_resp.drag_started() {
        app.dragging = Some(DragPayload::AssignedModule {
            module_id: module.id.clone(),
            name: module.name.clone(),
        });
    }

    if let Some(warn_msg) = no_gpu_issue {
        row_resp.on_hover_text(format!("Hardware Mismatch: {warn_msg}"));
    } else if let Some(tc) = module.required_toolchain {
        let ver = if module.sdk_version.is_empty() {
            tc.default_version()
        } else {
            module.sdk_version.as_str()
        };
        let cache_mode = if module.isolated_cache {
            "Isolated Cache"
        } else {
            "Shared Cache"
        };
        row_resp.on_hover_text(format!(
            "Portable SDK: {} ({ver}) • {cache_mode} — drag to reassign",
            tc.display_name()
        ));
    }
}

fn paint_dot_grid(painter: &egui::Painter, viewport: Rect, pan: Vec2, zoom: f32) {
    let step = (20.0 * zoom).clamp(10.0, 48.0);
    let dot_color = Color32::from_rgba_unmultiplied(0xA5, 0xA4, 0xB3, 38);
    let start_x = viewport.min.x + pan.x.rem_euclid(step);
    let start_y = viewport.min.y + pan.y.rem_euclid(step);

    let mut y = start_y;
    while y < viewport.max.y {
        let mut x = start_x;
        while x < viewport.max.x {
            painter.circle_filled(Pos2::new(x, y), 1.0, dot_color);
            x += step;
        }
        y += step;
    }
}

fn compute_edge_bezier(from: Rect, to: Rect, lane_offset: f32) -> (Pos2, Pos2, Pos2, Pos2) {
    let dx = to.center().x - from.center().x;
    let dy = to.center().y - from.center().y;

    if dx.abs() > dy.abs() * 0.75 {
        // Mostly horizontal connection (e.g. Left Laptop <-> Right RTX Node)
        let (p0, p3, sign) = if dx >= 0.0 {
            (
                Pos2::new(from.max.x, from.center().y + lane_offset),
                Pos2::new(to.min.x, to.center().y + lane_offset),
                1.0,
            )
        } else {
            (
                Pos2::new(from.min.x, from.center().y + lane_offset),
                Pos2::new(to.max.x, to.center().y + lane_offset),
                -1.0,
            )
        };
        let pull = ((p3.x - p0.x).abs() * 0.42).max(40.0);
        let p1 = Pos2::new(p0.x + pull * sign, p0.y);
        let p2 = Pos2::new(p3.x - pull * sign, p3.y);
        (p0, p1, p2, p3)
    } else {
        // Diagonal / vertical connection (e.g. Top cards <-> Bottom Mini PC)
        let (p0, p3) = if dy >= 0.0 {
            (
                Pos2::new(from.center().x + lane_offset * 0.5, from.max.y),
                Pos2::new(
                    if dx >= 0.0 { to.min.x } else { to.max.x },
                    to.center().y + lane_offset * 0.5,
                ),
            )
        } else {
            (
                Pos2::new(from.center().x + lane_offset * 0.5, from.min.y),
                Pos2::new(
                    if dx >= 0.0 { to.min.x } else { to.max.x },
                    to.center().y + lane_offset * 0.5,
                ),
            )
        };
        let p1 = Pos2::new(p0.x, (p0.y + p3.y) * 0.5 + 32.0);
        let p2 = Pos2::new((p0.x + p3.x) * 0.5, p3.y);
        (p0, p1, p2, p3)
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_animated_dashed_bezier(
    painter: &egui::Painter,
    p0: Pos2,
    p1: Pos2,
    p2: Pos2,
    p3: Pos2,
    color: Color32,
    width: f32,
    phase_px: f32,
) {
    let steps = 48;
    let dash_len = 6.0f32;
    let gap_len = 6.0f32;
    let period = dash_len + gap_len;

    let mut prev = p0;
    let mut dist = 0.0f32;
    let stroke = Stroke::new(width, color.gamma_multiply(0.85));

    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let curr = eval_cubic_bezier(p0, p1, p2, p3, t);
        let seg_len = prev.distance(curr);
        let cycle = (dist - phase_px).rem_euclid(period);
        if cycle < dash_len {
            painter.line_segment([prev, curr], stroke);
        }
        dist += seg_len;
        prev = curr;
    }
}

fn protocol_color(protocol: TunnelProtocol) -> Color32 {
    match protocol {
        TunnelProtocol::Adb | TunnelProtocol::Dap | TunnelProtocol::VmService | TunnelProtocol::DevTools => {
            theme::STATUS_RUNNING
        }
        TunnelProtocol::AiApi => theme::STATUS_GPU,
        TunnelProtocol::LlamaRpc => theme::STATUS_WARNING,
        TunnelProtocol::Tcp => theme::STATUS_RUNTIME,
    }
}

fn canonical_pair(a: &NodeId, b: &NodeId) -> (NodeId, NodeId) {
    if a <= b {
        (a.clone(), b.clone())
    } else {
        (b.clone(), a.clone())
    }
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}
