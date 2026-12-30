//! 256px Left Sidebar — Project Modules Palette with search, collapsible groups, and drag source.

use egui::epaint::CornerRadius;
use egui::{Margin, RichText, Sense, Stroke, Ui, Vec2};
use rsnm_protocol::ModuleCategory;

use crate::app::RsnmApp;
use crate::icons::{self, ActionIcon};
use crate::state::{DragPayload, PaletteTemplate};
use crate::theme;

/// Renders the left Project Modules sidebar.
pub fn show(app: &mut RsnmApp, ui: &mut Ui) {
    // Top Header + Search
    egui::Frame::NONE
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Project Modules")
                        .font(theme::headline_font(14.0))
                        .color(theme::ON_SURFACE),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(app.palette.len().to_string())
                            .font(theme::mono_font(12.0))
                            .color(theme::ON_SURFACE_MUTED),
                    );
                });
            });

            ui.add_space(8.0);

            egui::Frame::NONE
                .fill(theme::SURFACE_LOWEST)
                .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(8, 5))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (icon_r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                        icons::paint_action_icon(
                            ui.painter(),
                            icon_r,
                            ActionIcon::Search,
                            theme::ON_SURFACE_MUTED,
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut app.module_search)
                                .hint_text("Filter modules...")
                                .font(theme::ui_font(12.0))
                                .frame(false)
                                .desired_width(f32::INFINITY),
                        );
                    });
                });
        });

    ui.separator();

    // Bottom pinned "+ Custom Command" button reserved cleanly above the footer separator.
    let available_h = (ui.available_height() - 62.0).max(80.0);
    egui::ScrollArea::vertical()
        .max_height(available_h)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    let query = app.module_search.trim().to_lowercase();
                    let templates = app.palette.clone();
                    let mut total_matches = 0usize;

                    for (idx, category) in [
                        ModuleCategory::AppDebug,
                        ModuleCategory::PortableRuntime,
                        ModuleCategory::AiGpu,
                    ]
                    .iter()
                    .enumerate()
                    {
                        let matching: Vec<&PaletteTemplate> = templates
                            .iter()
                            .filter(|t| t.category == *category)
                            .filter(|tpl| {
                                query.is_empty()
                                    || tpl.name.to_lowercase().contains(&query)
                                    || tpl.badge.to_lowercase().contains(&query)
                                    || tpl.default_command.to_lowercase().contains(&query)
                            })
                            .collect();

                        if !query.is_empty() && matching.is_empty() {
                            continue;
                        }
                        total_matches += matching.len();

                        let collapsed = app.collapsed_sections[idx];
                        let header_resp = ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(category.section_title())
                                    .font(theme::ui_font(11.0))
                                    .color(theme::ON_SURFACE_MUTED),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let (chev_r, resp) =
                                    ui.allocate_exact_size(Vec2::splat(14.0), Sense::click());
                                icons::paint_action_icon(
                                    ui.painter(),
                                    chev_r,
                                    if collapsed {
                                        ActionIcon::ChevronRight
                                    } else {
                                        ActionIcon::ChevronDown
                                    },
                                    theme::ON_SURFACE_MUTED,
                                );
                                resp
                            })
                            .inner
                        });

                        if header_resp.response.interact(Sense::click()).clicked()
                            || header_resp.inner.clicked()
                        {
                            app.collapsed_sections[idx] = !collapsed;
                        }

                        if !collapsed {
                            ui.add_space(4.0);
                            for tpl in matching {
                                render_palette_card(app, ui, tpl);
                                ui.add_space(4.0);
                            }
                        }
                        ui.add_space(10.0);
                    }

                    if total_matches == 0 && !query.is_empty() {
                        egui::Frame::NONE
                            .fill(theme::SURFACE_LOWEST)
                            .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::same(12))
                            .show(ui, |ui| {
                                ui.vertical_centered(|ui| {
                                    ui.label(
                                        RichText::new("No matching modules")
                                            .font(theme::ui_font(12.0))
                                            .color(theme::ON_SURFACE_MUTED),
                                    );
                                });
                            });
                    }
                });
        });

    ui.separator();

    egui::Frame::NONE
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            let btn = egui::Button::new(
                RichText::new(">_  + Custom Command")
                    .font(theme::ui_font(12.5))
                    .color(theme::ON_SURFACE),
            )
            .fill(theme::SURFACE_CONTAINER)
            .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
            .corner_radius(CornerRadius::same(6))
            .min_size(Vec2::new(ui.available_width(), 30.0));
            if ui.add(btn).clicked() {
                app.custom_cmd_modal.open = true;
            }
        });
}

fn render_palette_card(app: &mut RsnmApp, ui: &mut Ui, tpl: &PaletteTemplate) {
    let desired_size = Vec2::new(ui.available_width(), 44.0);
    let (rect, response) = ui.allocate_exact_size(desired_size, Sense::click_and_drag());

    let hovered = response.hovered();
    let bg = if hovered {
        theme::SURFACE_HIGH
    } else {
        theme::SURFACE_CONTAINER
    };
    let border = if hovered {
        theme::PRIMARY.gamma_multiply(0.65)
    } else {
        theme::OUTLINE_VARIANT
    };

    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(6), bg);
    theme::stroke_rect(painter, rect, 6, border);

    let (icon_color, badge_bg, badge_fg) = match tpl.category {
        ModuleCategory::AiGpu => (
            theme::STATUS_GPU,
            theme::STATUS_GPU_CONTAINER,
            theme::ON_STATUS_GPU,
        ),
        ModuleCategory::PortableRuntime => (
            theme::STATUS_RUNTIME,
            theme::STATUS_RUNTIME_CONTAINER,
            theme::ON_STATUS_RUNTIME,
        ),
        ModuleCategory::AppDebug if tpl.requires_gpu => (
            theme::STATUS_GPU,
            theme::STATUS_GPU_CONTAINER,
            theme::ON_STATUS_GPU,
        ),
        ModuleCategory::AppDebug => (
            theme::STATUS_RUNNING,
            theme::STATUS_IDLE_CONTAINER,
            theme::ON_STATUS_IDLE,
        ),
    };

    // Icon on left
    let icon_rect = egui::Rect::from_min_size(
        rect.min + Vec2::new(10.0, (rect.height() - 16.0) * 0.5),
        Vec2::splat(16.0),
    );
    icons::paint_module_icon(painter, icon_rect, tpl.kind, icon_color);

    // Module title + micro-badge
    let text_x = icon_rect.max.x + 8.0;
    painter.text(
        egui::Pos2::new(text_x, rect.min.y + 8.0),
        egui::Align2::LEFT_TOP,
        &tpl.name,
        theme::ui_font(12.0),
        theme::ON_SURFACE,
    );

    let badge_rect = egui::Rect::from_min_size(
        egui::Pos2::new(text_x, rect.min.y + 24.0),
        Vec2::new((tpl.badge.len() as f32 * 6.5).max(28.0) + 8.0, 15.0),
    );
    painter.rect_filled(badge_rect, CornerRadius::same(3), badge_bg);
    painter.text(
        badge_rect.center(),
        egui::Align2::CENTER_CENTER,
        &tpl.badge,
        theme::ui_font(10.0),
        badge_fg,
    );

    // Right-aligned monospace port
    painter.text(
        egui::Pos2::new(rect.max.x - 10.0, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        format!(":{}", tpl.default_port),
        theme::mono_font(11.5),
        theme::ON_SURFACE_MUTED,
    );

    if response.drag_started() {
        app.dragging = Some(DragPayload::PaletteTemplate(tpl.clone()));
    }

    // On mobile/touch screens (< 760dp), tapping a module assigns it directly to the selected machine.
    let is_mobile = ui.ctx().screen_rect().width() < 760.0;
    if is_mobile && response.clicked() {
        let target_node = match &app.selection {
            Some(crate::state::Selection::Machine(id)) => Some(id.clone()),
            Some(crate::state::Selection::Module(mid)) => app
                .graph
                .modules
                .iter()
                .find(|m| &m.id == mid)
                .map(|m| m.assigned_node_id.clone()),
            _ => app
                .graph
                .nodes
                .iter()
                .find(|n| !n.is_local)
                .or_else(|| app.graph.nodes.first())
                .map(|n| n.id.clone()),
        };
        if let Some(node_id) = target_node {
            let target_name = app
                .graph
                .nodes
                .iter()
                .find(|n| n.id == node_id)
                .map_or_else(|| "node".to_owned(), |n| n.name.clone());
            let instance = tpl.instantiate(node_id);
            let new_id = instance.id.clone();
            app.graph.modules.push(instance);
            app.graph.auto_wire_edges();
            app.selection = Some(crate::state::Selection::Module(new_id));
            app.inspector_tab = crate::state::InspectorTab::Module;
            app.mobile_tab = crate::state::MobileTab::Mesh;
            app.mesh_dirty = true;
            app.recompute_validation();
            app.status_toast = Some(format!("Added '{}' to {}", tpl.name, target_name));
        }
    }

    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }

    response.on_hover_text(if is_mobile {
        "Tap to assign onto selected Machine Card"
    } else {
        "Drag onto any Machine Card on the topology canvas"
    });
}
