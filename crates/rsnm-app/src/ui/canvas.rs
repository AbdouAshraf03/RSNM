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

    // 2. Compute screen rects of every Machine Card with true uniform zoom scaling.
    // Every element inside a card uses fixed logical coordinates multiplied by `z`, so zooming
    // in or out scales the card purely bigger/smaller with zero reflow or layout shifting.
    let z = app.camera.zoom;
    let mut card_rects: HashMap<NodeId, Rect> = HashMap::with_capacity(app.graph.nodes.len());
    for node in &app.graph.nodes {
        let mod_count = app
            .graph
            .modules
            .iter()
            .filter(|m| m.assigned_node_id == node.id)
            .count();
        let logical_h = 132.0 + (mod_count.max(1) as f32) * 38.0 + 8.0;
        let top_left = app
            .camera
            .to_screen(viewport, Pos2::new(node.position[0], node.position[1]));
        let size = Vec2::new(CARD_LOGICAL_WIDTH * z, logical_h * z);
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
    let mut remove_node_cmd: Option<NodeId> = None;
    let mut remove_module_cmd: Option<String> = None;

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

        // Subtle ambient drop shadow + card body (all radii/strokes scale uniformly with `z`)
        let card_round = (10.0 * z).round().clamp(3.0, 20.0) as u8;
        let shadow_rect = card_rect.translate(Vec2::new(0.0, 4.0 * z));
        painter.rect_filled(
            shadow_rect,
            CornerRadius::same(card_round),
            Color32::from_black_alpha(90),
        );
        painter.rect_filled(
            card_rect,
            CornerRadius::same(card_round),
            theme::SURFACE_CONTAINER,
        );
        painter.rect_stroke(
            card_rect,
            CornerRadius::same(card_round),
            Stroke::new(
                (if is_drop_hovered { 1.8_f32 } else { 1.0_f32 }) * z.max(0.75),
                card_border,
            ),
            StrokeKind::Inside,
        );

        // Header drag region for moving the card smoothly on canvas (leaving top-right delete button free).
        let header_w = if node.is_local {
            card_rect.width()
        } else {
            (card_rect.width() - 32.0 * z).max(20.0)
        };
        let header_rect = Rect::from_min_size(card_rect.min, Vec2::new(header_w, 54.0 * z));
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
            card_drag_deltas.push((idx, header_resp.drag_delta() / z));
        }

        // Paint static zoom-invariant card contents directly inside `card_rect` clipped to viewport.
        let card_painter = ui.painter_at(card_rect.intersect(viewport));
        render_static_machine_card(
            app,
            ui,
            &card_painter,
            card_rect,
            z,
            &node,
            is_drop_hovered,
            &mut toggle_module_cmd,
            &mut remove_node_cmd,
            &mut remove_module_cmd,
        );
    }

    // Apply card drags after loop
    if !card_drag_deltas.is_empty() {
        app.mesh_dirty = true;
    }
    for (idx, delta) in card_drag_deltas {
        if let Some(node) = app.graph.nodes.get_mut(idx) {
            node.position[0] += delta.x;
            node.position[1] += delta.y;
        }
    }

    // 4b. Paint Clickable Tunnel Midpoint Pills ABOVE cards (uniformly scaled with `z`)
    let mut clicked_edge: Option<String> = None;
    let pill_h = 22.0 * z;
    let pill_round = (11.0 * z).round().clamp(4.0, 22.0) as u8;
    for (edge_id, label, mid, color, is_selected) in pill_draws {
        let pill_w = (label.len() as f32 * 6.8 + 26.0).max(86.0) * z;
        let pill_rect = Rect::from_center_size(mid, Vec2::new(pill_w, pill_h));
        let pill_resp = ui.interact(
            pill_rect,
            ui.id().with(("edge-pill", &edge_id)),
            Sense::click(),
        );
        painter.rect_filled(
            pill_rect,
            CornerRadius::same(pill_round),
            theme::SURFACE_CONTAINER,
        );
        theme::stroke_rect(
            &painter,
            pill_rect,
            pill_round,
            if is_selected || pill_resp.hovered() {
                color
            } else {
                color.gamma_multiply(0.55)
            },
        );
        painter.circle_filled(
            Pos2::new(pill_rect.min.x + 10.0 * z, pill_rect.center().y),
            3.0 * z,
            color,
        );
        painter.text(
            Pos2::new(pill_rect.min.x + 18.0 * z, pill_rect.center().y),
            egui::Align2::LEFT_CENTER,
            &label,
            theme::mono_font((11.0 * z).max(6.0)),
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

    // Apply module Play/Stop clicks & card/module deletion actions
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
    if let Some(mod_id) = remove_module_cmd {
        app.remove_module(&mod_id);
    }
    if let Some(node_id) = remove_node_cmd {
        app.remove_machine(&node_id);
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
                app.mesh_dirty = true;
                app.recompute_validation();
            }
            DragPayload::AssignedModule { module_id, .. } => {
                if app.graph.reassign_module(&module_id, &target_node_id) {
                    app.selection = Some(Selection::Module(module_id));
                    app.inspector_tab = InspectorTab::Module;
                    app.mesh_dirty = true;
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
                    app.user_panned_canvas = true;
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
                    app.user_panned_canvas = true;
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

/// Renders a 100% static, zoom-invariant Machine Card whose internal geometry, fonts,
/// icons, progress bars, badges, and module rows scale strictly uniformly by `z`.
#[allow(clippy::too_many_arguments)]
fn render_static_machine_card(
    app: &mut RsnmApp,
    ui: &mut Ui,
    painter: &egui::Painter,
    card_rect: Rect,
    z: f32,
    node: &NodeCard,
    is_drop_hovered: bool,
    toggle_module_cmd: &mut Option<(NodeId, String, bool)>,
    remove_node_cmd: &mut Option<NodeId>,
    remove_module_cmd: &mut Option<String>,
) {
    let srect = |x: f32, y: f32, w: f32, h: f32| -> Rect {
        Rect::from_min_size(
            Pos2::new(card_rect.min.x + x * z, card_rect.min.y + y * z),
            Vec2::new(w * z, h * z),
        )
    };
    let spos = |x: f32, y: f32| -> Pos2 {
        Pos2::new(card_rect.min.x + x * z, card_rect.min.y + y * z)
    };
    let round_u8 = |r: f32| -> u8 { (r * z).round().clamp(1.0, 24.0) as u8 };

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
    } else if tel
        .as_ref()
        .is_some_and(rsnm_protocol::HardwareTelemetry::has_dedicated_gpu)
        || display_name.to_lowercase().contains("rtx")
    {
        theme::STATUS_GPU
    } else {
        theme::PRIMARY
    };

    // === Row 1: OS Icon + Title + Status Pill ===
    let icon_box = srect(10.0, 10.0, 24.0, 24.0);
    let r5 = round_u8(5.0);
    painter.rect_filled(icon_box, CornerRadius::same(r5), theme::SURFACE_HIGH);
    theme::stroke_rect(painter, icon_box, r5, theme::OUTLINE_VARIANT);
    icons::paint_os_icon(
        painter,
        icon_box.shrink(5.0 * z),
        tel.as_ref().map_or(node.os, |t| t.os),
        is_mini,
        os_icon_color,
    );

    painter.text(
        spos(40.0, 22.0),
        egui::Align2::LEFT_CENTER,
        truncate_str(&display_name, 16),
        theme::headline_font((13.0 * z).max(6.0)),
        theme::ON_SURFACE,
    );

    // Compact right-aligned Status Pill (`● Mesh Ready` / `● Offline` / `● Error`)
    let (pill_bg, pill_fg, pill_dot) = match state {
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
    // Optional top-right Delete Machine button (`×`) for non-local nodes
    let pill_right_x = if node.is_local {
        270.0_f32
    } else {
        let del_rect = srect(250.0, 12.0, 20.0, 20.0);
        let del_resp = ui
            .interact(
                del_rect,
                ui.id().with(("node-delete", &node.id)),
                Sense::click(),
            )
            .on_hover_text("Remove machine from mesh");
        let r4 = round_u8(4.0);
        if del_resp.hovered() {
            painter.rect_filled(del_rect, CornerRadius::same(r4), theme::STATUS_ERROR_CONTAINER);
            theme::stroke_rect(painter, del_rect, r4, theme::STATUS_ERROR.gamma_multiply(0.5));
        }
        painter.text(
            del_rect.center(),
            egui::Align2::CENTER_CENTER,
            "×",
            theme::mono_font((13.0 * z).max(6.5)),
            if del_resp.hovered() {
                theme::ON_STATUS_ERROR
            } else {
                theme::ON_SURFACE_MUTED
            },
        );
        if del_resp.clicked() {
            *remove_node_cmd = Some(node.id.clone());
        }
        245.0_f32
    };

    let badge_text = state.badge_label();
    let badge_galley = painter.layout_no_wrap(
        badge_text.to_owned(),
        theme::ui_font((10.5 * z).max(5.5)),
        pill_fg,
    );
    let badge_w = badge_galley.size().x + 24.0 * z;
    let badge_h = 18.0 * z;
    let badge_rect = Rect::from_min_size(
        Pos2::new(spos(pill_right_x, 0.0).x - badge_w, spos(0.0, 13.0).y),
        Vec2::new(badge_w, badge_h),
    );
    let pill_r = round_u8(9.0);
    painter.rect_filled(badge_rect, CornerRadius::same(pill_r), pill_bg);
    theme::stroke_rect(painter, badge_rect, pill_r, pill_dot.gamma_multiply(0.35));
    painter.circle_filled(
        Pos2::new(badge_rect.min.x + 9.0 * z, badge_rect.center().y),
        2.8 * z,
        pill_dot,
    );
    painter.galley(
        Pos2::new(
            badge_rect.min.x + 16.0 * z,
            badge_rect.center().y - badge_galley.size().y * 0.5,
        ),
        badge_galley,
        pill_fg,
    );

    // === Row 2: IP Address + RTT Latency ===
    let ip_only = display_addr.split(':').next().unwrap_or(&display_addr);
    painter.text(
        spos(40.0, 42.0),
        egui::Align2::LEFT_CENTER,
        ip_only,
        theme::mono_font((10.5 * z).max(5.5)),
        theme::ON_SURFACE_MUTED,
    );
    let rtt = tel.as_ref().map_or(0.0, |t| t.rtt_ms);
    let rtt_str = if state == NodeConnectionState::Offline {
        "offline".to_owned()
    } else if state == NodeConnectionState::Error {
        "lost".to_owned()
    } else if node.is_local {
        "0.2 ms".to_owned()
    } else {
        format!("{rtt:.1} ms")
    };
    painter.text(
        spos(270.0, 42.0),
        egui::Align2::RIGHT_CENTER,
        rtt_str,
        theme::mono_font((10.5 * z).max(5.5)),
        match state {
            NodeConnectionState::Offline => theme::ON_SURFACE_MUTED,
            NodeConnectionState::Error => theme::STATUS_ERROR,
            _ => theme::STATUS_RUNNING,
        },
    );

    // === Row 3: Live Resource Telemetry Strip (`CPU`, `RAM`, `GPU`) ===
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

    let strip_rect = srect(10.0, 56.0, 260.0, 68.0);
    let r6 = round_u8(6.0);
    painter.rect_filled(strip_rect, CornerRadius::same(r6), theme::SURFACE_LOW);
    theme::stroke_rect(painter, strip_rect, r6, theme::OUTLINE_VARIANT);

    let bar_r = round_u8(3.0);
    let rows = [
        ("CPU", 69.0_f32, cpu_frac, theme::PRIMARY, cpu_txt.as_str(), theme::ON_SURFACE),
        ("RAM", 90.0_f32, ram_frac, theme::STATUS_RUNTIME, ram_txt.as_str(), theme::ON_SURFACE),
        (
            "GPU",
            111.0_f32,
            gpu_frac,
            gpu_color,
            gpu_txt.as_str(),
            if gpu_color == theme::STATUS_GPU {
                theme::ON_STATUS_GPU
            } else {
                theme::ON_SURFACE_MUTED
            },
        ),
    ];
    for (lbl, row_y, frac, col, val, val_col) in rows {
        painter.text(
            spos(18.0, row_y),
            egui::Align2::LEFT_CENTER,
            lbl,
            theme::ui_font((10.0 * z).max(5.0)),
            theme::ON_SURFACE_MUTED,
        );
        let track = srect(48.0, row_y - 3.0, 134.0, 6.0);
        painter.rect_filled(track, CornerRadius::same(bar_r), theme::SURFACE_HIGHEST);
        let clamped = frac.clamp(0.0, 1.0);
        if clamped > 0.005 {
            let fill = Rect::from_min_size(
                track.min,
                Vec2::new(track.width() * clamped, track.height()),
            );
            painter.rect_filled(fill, CornerRadius::same(bar_r), col);
        }
        painter.text(
            spos(262.0, row_y),
            egui::Align2::RIGHT_CENTER,
            val,
            theme::mono_font((10.5 * z).max(5.5)),
            val_col,
        );
    }

    // === Row 4: Assigned Modules Drop Zone ===
    let assigned_modules: Vec<ModuleInstance> = app
        .graph
        .modules
        .iter()
        .filter(|m| m.assigned_node_id == node.id)
        .cloned()
        .collect();

    if assigned_modules.is_empty() {
        let drop_rect = srect(10.0, 132.0, 260.0, 32.0);
        painter.rect_filled(drop_rect, CornerRadius::same(r6), theme::SURFACE_LOW);
        theme::stroke_rect(
            painter,
            drop_rect,
            r6,
            if is_drop_hovered {
                theme::PRIMARY
            } else {
                theme::OUTLINE_VARIANT
            },
        );
        painter.text(
            drop_rect.center(),
            egui::Align2::CENTER_CENTER,
            if is_drop_hovered {
                "Release to assign module here"
            } else {
                "Drop modules here"
            },
            theme::ui_font((11.0 * z).max(5.5)),
            if is_drop_hovered {
                theme::SECONDARY
            } else {
                theme::ON_SURFACE_MUTED
            },
        );
    } else {
        for (mi, module) in assigned_modules.iter().enumerate() {
            let row_y = 132.0 + (mi as f32) * 38.0;
            let row_rect = srect(10.0, row_y, 260.0, 32.0);
            render_static_module_row(
                app,
                ui,
                painter,
                row_rect,
                z,
                node,
                module,
                toggle_module_cmd,
                remove_module_cmd,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_static_module_row(
    app: &mut RsnmApp,
    ui: &mut Ui,
    painter: &egui::Painter,
    row_rect: Rect,
    z: f32,
    node: &NodeCard,
    module: &ModuleInstance,
    toggle_module_cmd: &mut Option<(NodeId, String, bool)>,
    remove_module_cmd: &mut Option<String>,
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

    let row_resp = ui.interact(
        row_rect,
        ui.id().with(("mod-row", &module.id)),
        Sense::click_and_drag(),
    );

    let r6 = (6.0 * z).round().clamp(2.0, 14.0) as u8;
    painter.rect_filled(row_rect, CornerRadius::same(r6), theme::SURFACE_HIGH);
    theme::stroke_rect(
        painter,
        row_rect,
        r6,
        if row_resp.hovered() && !is_selected {
            theme::PRIMARY.gamma_multiply(0.6)
        } else {
            border_col
        },
    );

    // Drag grip + status dot + module name
    let grip_rect = Rect::from_min_size(
        row_rect.min + Vec2::new(6.0 * z, 9.0 * z),
        Vec2::splat(14.0 * z),
    );
    icons::paint_action_icon(painter, grip_rect, ActionIcon::DragGrip, theme::ON_SURFACE_MUTED);
    painter.circle_filled(
        Pos2::new(grip_rect.max.x + 6.0 * z, row_rect.center().y),
        3.5 * z,
        dot_col,
    );

    painter.text(
        Pos2::new(grip_rect.max.x + 15.0 * z, row_rect.center().y),
        egui::Align2::LEFT_CENTER,
        truncate_str(&module.name, 15),
        theme::ui_font((11.5 * z).max(5.5)),
        theme::ON_SURFACE,
    );

    // Rightmost Delete (`×`) button on the module row
    let r4 = (4.0 * z).round().clamp(1.0, 10.0) as u8;
    let del_rect = Rect::from_min_size(
        Pos2::new(row_rect.max.x - 22.0 * z, row_rect.center().y - 9.0 * z),
        Vec2::splat(18.0 * z),
    );
    let del_resp = ui
        .interact(
            del_rect,
            ui.id().with(("mod-delete", &module.id)),
            Sense::click(),
        )
        .on_hover_text("Remove module from machine");
    if del_resp.hovered() {
        painter.rect_filled(del_rect, CornerRadius::same(r4), theme::STATUS_ERROR_CONTAINER);
    }
    painter.text(
        del_rect.center(),
        egui::Align2::CENTER_CENTER,
        "×",
        theme::mono_font((12.0 * z).max(6.0)),
        if del_resp.hovered() {
            theme::ON_STATUS_ERROR
        } else {
            theme::ON_SURFACE_MUTED
        },
    );
    if del_resp.clicked() {
        *remove_module_cmd = Some(module.id.clone());
    }

    // Play/Stop button to the left of Delete (`×`)
    let btn_rect = Rect::from_min_size(
        Pos2::new(del_rect.min.x - 20.0 * z, row_rect.center().y - 9.0 * z),
        Vec2::splat(18.0 * z),
    );
    let btn_resp = ui.interact(
        btn_rect,
        ui.id().with(("mod-action", &module.id)),
        Sense::click(),
    );
    if btn_resp.hovered() {
        painter.rect_filled(btn_rect, CornerRadius::same(r4), theme::SURFACE_BRIGHT);
    }
    icons::paint_action_icon(
        painter,
        btn_rect.shrink(3.5 * z),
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
            Pos2::new(btn_rect.min.x - 62.0 * z, row_rect.center().y - 9.0 * z),
            Vec2::new(58.0 * z, 18.0 * z),
        );
        painter.rect_filled(warn_rect, CornerRadius::same(r4), theme::STATUS_WARNING_CONTAINER);
        theme::stroke_rect(
            painter,
            warn_rect,
            r4,
            theme::STATUS_WARNING.gamma_multiply(0.45),
        );
        let tri = Rect::from_min_size(
            warn_rect.min + Vec2::new(4.0 * z, 3.0 * z),
            Vec2::splat(11.0 * z),
        );
        icons::paint_action_icon(painter, tri, ActionIcon::Warning, theme::ON_STATUS_WARNING);
        painter.text(
            Pos2::new(tri.max.x + 3.0 * z, warn_rect.center().y),
            egui::Align2::LEFT_CENTER,
            "No GPU",
            theme::ui_font((10.0 * z).max(5.0)),
            theme::ON_STATUS_WARNING,
        );
    } else if let Some(port) = module.primary_port() {
        let port_col = match module.category {
            ModuleCategory::AiGpu => theme::ON_STATUS_GPU,
            ModuleCategory::PortableRuntime => theme::ON_STATUS_RUNTIME,
            ModuleCategory::AppDebug => theme::ON_SURFACE_MUTED,
        };
        painter.text(
            Pos2::new(btn_rect.min.x - 5.0 * z, row_rect.center().y),
            egui::Align2::RIGHT_CENTER,
            format!(":{port}"),
            theme::mono_font((10.5 * z).max(5.5)),
            port_col,
        );
    }

    if row_resp.clicked() && !btn_resp.clicked() && !del_resp.clicked() {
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
