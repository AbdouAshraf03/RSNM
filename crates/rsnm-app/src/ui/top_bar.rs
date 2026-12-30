//! 48px Top Command Header faithfully reproducing the Stitch NodeMesh header bar.

use egui::epaint::CornerRadius;
use egui::{Margin, RichText, Sense, Stroke, Ui, Vec2};
use rsnm_protocol::NodeConnectionState;

use crate::app::RsnmApp;
use crate::controller::ControllerCommand;
use crate::icons;
use crate::theme;

/// Renders the 48px top header bar.
pub fn show(app: &mut RsnmApp, ui: &mut Ui) {
    let total_width = ui.available_width();
    let show_cluster_pill = total_width >= 1040.0;

    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;

        // === Left: Logo + Saved Mesh Switcher + Save Mesh ===
        let (logo_rect, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
        ui.painter().rect_filled(
            logo_rect,
            CornerRadius::same(6),
            theme::PRIMARY.gamma_multiply(0.18),
        );
        theme::stroke_rect(
            ui.painter(),
            logo_rect,
            6,
            theme::PRIMARY.gamma_multiply(0.45),
        );
        icons::paint_mesh_logo(ui.painter(), logo_rect.shrink(5.0), theme::PRIMARY);

        ui.label(
            RichText::new("R.S.N.M")
                .font(theme::headline_font(15.0))
                .color(theme::ON_SURFACE),
        );

        vertical_divider(ui, 18.0);

        // Saved Mesh Switcher Dropdown (+ New Mesh / Save As)
        let current_project = app.graph.project_name.clone();
        let project_names: Vec<String> = app.saved_projects.keys().cloned().collect();
        let mut switch_to: Option<String> = None;
        let mut open_new_mesh = false;
        let mut open_save_as = false;
        let mut delete_current_mesh = false;

        egui::Frame::NONE
            .fill(theme::SURFACE_CONTAINER)
            .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(6, 2))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let (dot_r, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                    let dot_col = if app.snapshot.session_active {
                        theme::STATUS_RUNNING
                    } else if app.mesh_dirty {
                        theme::STATUS_WARNING
                    } else {
                        theme::PRIMARY
                    };
                    ui.painter().circle_filled(dot_r.center(), 3.5, dot_col);
                    egui::ComboBox::from_id_salt("project-switcher")
                        .selected_text(
                            RichText::new(&current_project)
                                .font(theme::mono_font(12.0))
                                .color(theme::ON_SURFACE),
                        )
                        .width(136.0)
                        .show_ui(ui, |ui| {
                            for name in &project_names {
                                let selected = name == &current_project;
                                if ui.selectable_label(selected, name).clicked() && !selected {
                                    switch_to = Some(name.clone());
                                }
                            }
                            ui.separator();
                            if ui
                                .selectable_label(
                                    false,
                                    RichText::new("+ New Blank Mesh...").color(theme::SECONDARY),
                                )
                                .clicked()
                            {
                                open_new_mesh = true;
                            }
                            if ui
                                .selectable_label(
                                    false,
                                    RichText::new("Save Mesh As...").color(theme::ON_SURFACE),
                                )
                                .clicked()
                            {
                                open_save_as = true;
                            }
                            if project_names.len() > 1
                                && ui
                                    .selectable_label(
                                        false,
                                        RichText::new("Delete Current Mesh")
                                            .color(theme::ON_STATUS_ERROR),
                                    )
                                    .clicked()
                            {
                                delete_current_mesh = true;
                            }
                        });
                });
            });

        if let Some(target_proj) = switch_to {
            app.switch_project(&target_proj);
        }
        if delete_current_mesh {
            let name = app.graph.project_name.clone();
            app.delete_saved_mesh(&name);
        }
        if open_new_mesh {
            app.save_mesh_modal.open = true;
            app.save_mesh_modal.create_blank = true;
            app.save_mesh_modal.name = String::new();
            app.save_mesh_modal.error_msg = None;
        }
        if open_save_as {
            app.save_mesh_modal.open = true;
            app.save_mesh_modal.create_blank = false;
            app.save_mesh_modal.name = app.graph.project_name.clone();
            app.save_mesh_modal.error_msg = None;
        }

        // Save Mesh Button (persists to ~/.rsnm/meshes/<name>.toml)
        let save_label = if app.mesh_dirty {
            "Save Mesh •"
        } else {
            "Save Mesh"
        };
        if theme::secondary_button(ui, save_label)
            .on_hover_text("Save current mesh topology to ~/.rsnm/meshes/ (Ctrl+S)")
            .clicked()
        {
            app.save_current_mesh();
        }

        // === Right: Session Actions + Cluster Telemetry Summary Pill ===
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;

            // Rightmost: Primary Start Session button
            let start_label = if app.snapshot.session_active {
                "▶ Restart Session"
            } else {
                "▶ Start Session"
            };
            if theme::primary_button(ui, start_label).clicked() {
                app.recompute_validation();
                app.controller.send(ControllerCommand::StartSession {
                    graph: app.graph.clone(),
                });
            }

            // Stop All button
            if theme::destructive_button(ui, "■ Stop All").clicked() {
                app.controller.send(ControllerCommand::StopAll);
            }

            // Add Machine button
            if theme::secondary_button(ui, "+ Add Machine").clicked() {
                app.add_machine_modal.open = true;
                app.add_machine_modal.replace_slot_id = None;
                app.add_machine_modal.status_msg = None;
            }

            if show_cluster_pill {
                ui.add_space(6.0);

                // Cluster Summary Pill (shows live combined Nodes, RAM, VRAM, and avg RTT)
                let (ready_count, ram_used_g, ram_total_g, vram_used_g, vram_total_g, avg_rtt) =
                    compute_cluster_totals(app);

                egui::Frame::NONE
                    .fill(theme::SURFACE_CONTAINER)
                    .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(Margin::symmetric(12, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;

                            // Avg RTT
                            ui.label(
                                RichText::new(format!("{avg_rtt:.1} ms"))
                                    .font(theme::mono_font(11.5))
                                    .color(theme::ON_STATUS_RUNNING),
                            );

                            vertical_divider(ui, 12.0);

                            // VRAM
                            ui.label(
                                RichText::new(format!("{vram_used_g:.1}/{vram_total_g:.0}G"))
                                    .font(theme::mono_font(11.5))
                                    .color(theme::ON_STATUS_GPU),
                            );
                            ui.label(
                                RichText::new("VRAM")
                                    .font(theme::ui_font(11.0))
                                    .color(theme::ON_SURFACE_MUTED),
                            );

                            vertical_divider(ui, 12.0);

                            // RAM
                            ui.label(
                                RichText::new(format!("{ram_used_g:.1}/{ram_total_g:.0}G"))
                                    .font(theme::mono_font(11.5))
                                    .color(theme::ON_SURFACE),
                            );
                            ui.label(
                                RichText::new("RAM")
                                    .font(theme::ui_font(11.0))
                                    .color(theme::ON_SURFACE_MUTED),
                            );

                            vertical_divider(ui, 12.0);

                            // Node Count + Green Dot
                            ui.label(
                                RichText::new(format!(
                                    "{}/{} Nodes",
                                    ready_count,
                                    app.graph.nodes.len()
                                ))
                                .font(theme::ui_font(11.5))
                                .color(theme::ON_SURFACE),
                            );
                            let (dot_r, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                            ui.painter().circle_filled(
                                dot_r.center(),
                                3.5,
                                if ready_count > 0 {
                                    theme::STATUS_RUNNING
                                } else {
                                    theme::STATUS_IDLE
                                },
                            );
                        });
                    });
            }
        });
    });
}

fn vertical_divider(ui: &mut Ui, height: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(1.0, height), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme::OUTLINE_VARIANT);
}

fn compute_cluster_totals(app: &RsnmApp) -> (usize, f64, f64, f64, f64, f32) {
    let mut ready = 0usize;
    let mut ram_used_mb = 0u64;
    let mut ram_total_mb = 0u64;
    let mut vram_used_mb = 0u64;
    let mut vram_total_mb = 0u64;
    let mut rtt_sum = 0.0f32;
    let mut rtt_count = 0usize;

    for node in &app.graph.nodes {
        let state = app
            .snapshot
            .peer_states
            .get(&node.id)
            .copied()
            .unwrap_or(node.state);
        if matches!(state, NodeConnectionState::Ready | NodeConnectionState::Syncing) {
            ready += 1;
        }
        if let Some(tel) = app.snapshot.telemetry.get(&node.id) {
            ram_used_mb = ram_used_mb.saturating_add(tel.ram_used_mb);
            ram_total_mb = ram_total_mb.saturating_add(tel.ram_total_mb);
            if let Some(gpu) = &tel.gpu {
                vram_used_mb = vram_used_mb.saturating_add(gpu.vram_used_mb);
                vram_total_mb = vram_total_mb.saturating_add(gpu.vram_total_mb);
            }
            if tel.rtt_ms > 0.0 {
                rtt_sum += tel.rtt_ms;
                rtt_count += 1;
            }
        }
    }

    let avg_rtt = if rtt_count > 0 {
        rtt_sum / rtt_count as f32
    } else {
        0.4
    };

    (
        ready,
        ram_used_mb as f64 / 1024.0,
        ram_total_mb as f64 / 1024.0,
        vram_used_mb as f64 / 1024.0,
        vram_total_mb as f64 / 1024.0,
        avg_rtt,
    )
}
