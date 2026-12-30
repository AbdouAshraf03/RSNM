//! Root `eframe::App` state and 4-zone workbench layout assembly.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::time::Duration;

use egui::epaint::Margin;
use egui::{Context, Stroke};
use rsnm_protocol::{
    LogEvent, MeshGraph, NodeId, OsKind, ValidationIssue, plan_execution,
};

use crate::controller::{ControllerCommand, ControllerHandle, ControllerSnapshot};
use crate::state::{
    AddMachineModal, CanvasCamera, ConfirmDialogs, CustomCommandModal, DragPayload, DrawerTab,
    InspectorFormState, InspectorTab, LogFilter, MobileTab, PaletteTemplate, SaveMeshModal,
    Selection, default_palette_templates,
};
use crate::{storage, theme, ui};

const MAX_LOG_LINES: usize = 500;
const DEFAULT_MESH_NAME: &str = "default-mesh";

/// Main Resource Share Node Mesh (R.S.N.M) desktop application state.
pub struct RsnmApp {
    pub controller: ControllerHandle,
    pub snapshot: ControllerSnapshot,
    pub graph: MeshGraph,
    pub saved_projects: BTreeMap<String, MeshGraph>,
    pub meshes_dir: Option<PathBuf>,
    pub mesh_dirty: bool,
    pub palette: Vec<PaletteTemplate>,
    pub module_search: String,
    pub collapsed_sections: [bool; 3],
    pub selection: Option<Selection>,
    pub inspector_tab: InspectorTab,
    pub inspector_form: InspectorFormState,
    pub drawer_tab: DrawerTab,
    pub drawer_collapsed: bool,
    pub mobile_tab: MobileTab,
    pub log_filter: LogFilter,
    pub log_node_filter: Option<String>,
    pub log_module_filter: Option<String>,
    pub log_search: String,
    pub log_auto_scroll: bool,
    pub logs: VecDeque<LogEvent>,
    pub camera: CanvasCamera,
    pub needs_initial_fit: bool,
    pub user_panned_canvas: bool,
    pub last_canvas_size: egui::Vec2,
    pub dragging: Option<DragPayload>,
    pub validation_issues: Vec<ValidationIssue>,
    pub add_machine_modal: AddMachineModal,
    pub custom_cmd_modal: CustomCommandModal,
    pub save_mesh_modal: SaveMeshModal,
    pub confirm_dialogs: ConfirmDialogs,
    pub status_toast: Option<String>,
}

impl std::fmt::Debug for RsnmApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RsnmApp")
            .field("project_name", &self.graph.project_name)
            .field("nodes", &self.graph.nodes.len())
            .field("modules", &self.graph.modules.len())
            .finish_non_exhaustive()
    }
}

impl RsnmApp {
    /// Initializes the Stitch-themed desktop app, loading any saved meshes from `~/.rsnm/meshes/`.
    #[must_use]
    pub fn new(cc: &eframe::CreationContext<'_>, controller: ControllerHandle) -> Self {
        theme::apply_stitch_theme(&cc.egui_ctx);
        let dir = storage::default_meshes_dir().ok();
        Self::new_with_controller_and_dir(controller, dir)
    }

    /// Initializes the Stitch-themed app anchored at an explicit writable data directory (Android).
    #[cfg(target_os = "android")]
    #[must_use]
    pub fn new_with_data_dir(
        cc: &eframe::CreationContext<'_>,
        controller: ControllerHandle,
        data_dir: PathBuf,
    ) -> Self {
        theme::apply_stitch_theme(&cc.egui_ctx);
        Self::new_with_controller_and_dir(controller, Some(data_dir.join("meshes")))
    }

    /// Initializes [`RsnmApp`] state without requiring an OS window (used by headless UI tests).
    #[cfg(test)]
    #[must_use]
    pub fn new_with_controller(controller: ControllerHandle) -> Self {
        Self::new_with_controller_and_dir(controller, None)
    }

    /// Initializes [`RsnmApp`] backed by an explicit mesh storage directory.
    #[must_use]
    pub fn new_with_controller_and_dir(
        controller: ControllerHandle,
        meshes_dir: Option<PathBuf>,
    ) -> Self {
        let snapshot = controller.snapshot_rx.borrow().clone();

        let (mut saved_projects, last_active) = meshes_dir
            .as_deref()
            .map(storage::load_meshes_from_dir)
            .unwrap_or_default();

        for g in saved_projects.values_mut() {
            sync_local_node_metadata(g, &snapshot);
        }

        let graph = last_active
            .as_deref()
            .and_then(|name| saved_projects.get(name).cloned())
            .or_else(|| saved_projects.values().next().cloned())
            .unwrap_or_else(|| {
                let mut g = MeshGraph::new_default(DEFAULT_MESH_NAME);
                sync_local_node_metadata(&mut g, &snapshot);
                saved_projects.insert(g.project_name.clone(), g.clone());
                g
            });

        let initial_selection = graph
            .modules
            .first()
            .map(|m| Selection::Module(m.id.clone()))
            .or_else(|| graph.nodes.first().map(|n| Selection::Machine(n.id.clone())));
        let initial_tab = match &initial_selection {
            Some(Selection::Module(_)) => InspectorTab::Module,
            _ => InspectorTab::HostMachine,
        };

        let mut app = Self {
            controller,
            snapshot,
            graph,
            saved_projects,
            meshes_dir,
            mesh_dirty: false,
            palette: default_palette_templates(),
            module_search: String::new(),
            collapsed_sections: [false; 3],
            selection: initial_selection,
            inspector_tab: initial_tab,
            inspector_form: InspectorFormState::default(),
            drawer_tab: DrawerTab::UnifiedLogs,
            drawer_collapsed: false,
            mobile_tab: MobileTab::Mesh,
            log_filter: LogFilter::All,
            log_node_filter: None,
            log_module_filter: None,
            log_search: String::new(),
            log_auto_scroll: true,
            logs: VecDeque::with_capacity(MAX_LOG_LINES),
            camera: CanvasCamera::default(),
            needs_initial_fit: true,
            user_panned_canvas: false,
            last_canvas_size: egui::Vec2::ZERO,
            dragging: None,
            validation_issues: Vec::new(),
            add_machine_modal: AddMachineModal::default(),
            custom_cmd_modal: CustomCommandModal::default(),
            save_mesh_modal: SaveMeshModal::default(),
            confirm_dialogs: ConfirmDialogs::default(),
            status_toast: None,
        };
        app.recompute_validation();
        app
    }

    /// Saves the current mesh topology to disk (`~/.rsnm/meshes/<name>.toml`).
    pub fn save_current_mesh(&mut self) -> bool {
        self.saved_projects
            .insert(self.graph.project_name.clone(), self.graph.clone());

        let Some(dir) = self.meshes_dir.clone() else {
            self.mesh_dirty = false;
            self.status_toast = Some(format!("Saved mesh '{}'", self.graph.project_name));
            return true;
        };

        match storage::save_mesh_to_dir(&dir, &self.graph) {
            Ok(path) => {
                self.mesh_dirty = false;
                self.status_toast = Some(format!(
                    "Saved mesh '{}' → {}",
                    self.graph.project_name,
                    path.display()
                ));
                true
            }
            Err(err) => {
                self.status_toast = Some(format!("Failed to save mesh: {err}"));
                false
            }
        }
    }

    /// Renames/saves a copy of the current mesh under `new_name` and persists it to disk.
    pub fn save_mesh_as(&mut self, new_name: &str) -> bool {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return false;
        }
        self.graph.project_name = trimmed.to_owned();
        self.save_current_mesh()
    }

    /// Creates a fresh blank mesh containing only the local machine, selects it, and saves it.
    pub fn create_new_mesh(&mut self, name: &str) -> bool {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return false;
        }
        self.saved_projects
            .insert(self.graph.project_name.clone(), self.graph.clone());
        let mut fresh = MeshGraph::new_default(trimmed);
        sync_local_node_metadata(&mut fresh, &self.snapshot);
        self.selection = fresh
            .nodes
            .first()
            .map(|n| Selection::Machine(n.id.clone()));
        self.inspector_tab = InspectorTab::HostMachine;
        self.graph = fresh;
        self.camera = CanvasCamera::default();
        self.needs_initial_fit = true;
        self.user_panned_canvas = false;
        self.recompute_validation();
        self.save_current_mesh()
    }

    /// Deletes a saved mesh from memory and disk, switching to another mesh if it was active.
    pub fn delete_saved_mesh(&mut self, project_name: &str) -> bool {
        if self.saved_projects.len() <= 1 {
            self.status_toast = Some("Cannot delete the only remaining mesh".to_owned());
            return false;
        }
        self.saved_projects.remove(project_name);
        if let Some(dir) = &self.meshes_dir {
            let _ = storage::delete_mesh_from_dir(dir, project_name);
        }
        if self.graph.project_name == project_name
            && let Some(next_name) = self.saved_projects.keys().next().cloned()
            && let Some(mut next) = self.saved_projects.get(&next_name).cloned()
        {
            sync_local_node_metadata(&mut next, &self.snapshot);
            self.graph = next;
            self.selection = self
                .graph
                .nodes
                .first()
                .map(|n| Selection::Machine(n.id.clone()));
            self.inspector_tab = InspectorTab::HostMachine;
            self.camera = CanvasCamera::default();
            self.needs_initial_fit = true;
            self.mesh_dirty = false;
            self.recompute_validation();
        }
        self.status_toast = Some(format!("Deleted saved mesh '{project_name}'"));
        true
    }

    /// Switches to another saved mesh, caching the current mesh state in memory first.
    pub fn switch_project(&mut self, project_name: &str) {
        if self.graph.project_name == project_name {
            return;
        }
        self.saved_projects
            .insert(self.graph.project_name.clone(), self.graph.clone());
        if let Some(mut next) = self.saved_projects.get(project_name).cloned() {
            sync_local_node_metadata(&mut next, &self.snapshot);
            self.selection = next
                .modules
                .first()
                .map(|m| Selection::Module(m.id.clone()))
                .or_else(|| next.nodes.first().map(|n| Selection::Machine(n.id.clone())));
            self.inspector_tab = match &self.selection {
                Some(Selection::Module(_)) => InspectorTab::Module,
                _ => InspectorTab::HostMachine,
            };
            self.graph = next;
            self.camera = CanvasCamera::default();
            self.needs_initial_fit = true;
            self.user_panned_canvas = false;
            self.mesh_dirty = false;
            self.recompute_validation();
            if let Some(dir) = &self.meshes_dir {
                let _ = storage::save_mesh_to_dir(dir, &self.graph);
            }
        }
    }

    /// Removes a non-local machine card from the canvas along with its assigned modules,
    /// edges, and active QUIC peer connection.
    pub fn remove_machine(&mut self, node_id: &NodeId) -> bool {
        let Some(pos) = self.graph.nodes.iter().position(|n| &n.id == node_id) else {
            return false;
        };
        if self.graph.nodes[pos].is_local {
            self.status_toast = Some("Local host machine cannot be deleted".to_owned());
            return false;
        }

        let removed_name = self.graph.nodes[pos].name.clone();
        self.graph.nodes.remove(pos);

        let removed_mod_ids: Vec<String> = self
            .graph
            .modules
            .iter()
            .filter(|m| &m.assigned_node_id == node_id)
            .map(|m| m.id.clone())
            .collect();
        self.graph.modules.retain(|m| &m.assigned_node_id != node_id);
        self.graph.edges.retain(|e| {
            &e.from_node_id != node_id
                && &e.to_node_id != node_id
                && !removed_mod_ids.contains(&e.from_module_id)
                && !removed_mod_ids.contains(&e.to_module_id)
        });

        self.controller.send(ControllerCommand::RemovePeer {
            node_id: node_id.clone(),
        });

        let should_clear = match &self.selection {
            Some(Selection::Machine(id)) => id == node_id,
            Some(Selection::Module(mid)) => removed_mod_ids.contains(mid),
            Some(Selection::Edge(eid)) => !self.graph.edges.iter().any(|e| &e.id == eid),
            None => false,
        };
        if should_clear {
            self.selection = self
                .graph
                .nodes
                .first()
                .map(|n| Selection::Machine(n.id.clone()));
            self.inspector_tab = InspectorTab::HostMachine;
        }

        self.mesh_dirty = true;
        self.recompute_validation();
        self.status_toast = Some(format!("Removed machine '{removed_name}'"));
        true
    }

    /// Removes a module from its assigned machine card, stopping it first if running.
    pub fn remove_module(&mut self, module_id: &str) -> bool {
        let Some(pos) = self.graph.modules.iter().position(|m| m.id == module_id) else {
            return false;
        };
        let removed = self.graph.modules.remove(pos);
        if self.snapshot.running_modules.contains(&removed.id) {
            self.controller.send(ControllerCommand::StopModule {
                node_id: removed.assigned_node_id.clone(),
                module_id: removed.id.clone(),
            });
        }

        self.graph
            .edges
            .retain(|e| e.from_module_id != module_id && e.to_module_id != module_id);

        if matches!(&self.selection, Some(Selection::Module(id)) if id == module_id) {
            self.selection = Some(Selection::Machine(removed.assigned_node_id));
            self.inspector_tab = InspectorTab::HostMachine;
        } else if matches!(&self.selection, Some(Selection::Edge(eid)) if !self.graph.edges.iter().any(|e| &e.id == eid))
        {
            self.selection = None;
        }

        self.mesh_dirty = true;
        self.recompute_validation();
        self.status_toast = Some(format!("Removed module '{}'", removed.name));
        true
    }

    /// Runs the topological pre-launch validator against live node telemetry.
    pub fn recompute_validation(&mut self) {
        match plan_execution(&self.graph, &self.snapshot.telemetry) {
            Ok(plan) => {
                self.validation_issues = plan.issues;
            }
            Err(err) => {
                self.validation_issues = vec![ValidationIssue {
                    severity: rsnm_protocol::ValidationSeverity::Error,
                    module_id: None,
                    node_id: None,
                    code: "GRAPH_CYCLE".to_owned(),
                    message: err.to_string(),
                }];
            }
        }
    }

    /// Drains non-blocking controller telemetry and log channels.
    pub fn poll_async_updates(&mut self) {
        if self.controller.snapshot_rx.has_changed().unwrap_or(false) {
            let next = self.controller.snapshot_rx.borrow_and_update().clone();
            if next.banner_message != self.snapshot.banner_message {
                self.status_toast = next.banner_message.clone();
            }
            self.snapshot = next;
            sync_local_node_metadata(&mut self.graph, &self.snapshot);
            self.recompute_validation();
        }

        while let Ok(log) = self.controller.log_rx.try_recv() {
            if self.logs.len() >= MAX_LOG_LINES {
                self.logs.pop_front();
            }
            self.logs.push_back(log);
        }
    }

    /// Renders one complete frame of the 4-zone R.S.N.M workbench.
    pub fn render_ui(&mut self, ctx: &Context) {
        self.poll_async_updates();

        // Keyboard shortcuts: Ctrl+S saves current mesh; Delete removes selected module or remote machine.
        let modal_open = self.add_machine_modal.open
            || self.custom_cmd_modal.open
            || self.save_mesh_modal.open
            || self.confirm_dialogs.clear_cache.is_some()
            || self.confirm_dialogs.exit_while_active;
        if !modal_open && !ctx.wants_keyboard_input() {
            let save_pressed = ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S));
            if save_pressed {
                self.save_current_mesh();
            }
            let delete_pressed = ctx.input(|i| i.key_pressed(egui::Key::Delete));
            if delete_pressed {
                match self.selection.clone() {
                    Some(Selection::Module(mid)) => {
                        self.remove_module(&mid);
                    }
                    Some(Selection::Machine(nid)) => {
                        self.remove_machine(&nid);
                    }
                    _ => {}
                }
            }
        }

        // Intercept OS window close when remote workloads/tunnels are active (TC-E2E-05).
        let has_active_workloads =
            self.snapshot.session_active || !self.snapshot.running_modules.is_empty();
        if ctx.input(|i| i.viewport().close_requested())
            && has_active_workloads
            && !self.confirm_dialogs.allow_exit
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm_dialogs.exit_while_active = true;
        }

        let is_mobile = ctx.screen_rect().width() < 760.0;

        if is_mobile {
            self.render_mobile_layout(ctx);
        } else {
            // 1. TOP 48px HEADER BAR
            egui::TopBottomPanel::top("top-header")
                .exact_height(48.0)
                .frame(
                    egui::Frame::NONE
                        .fill(theme::SURFACE_LOW)
                        .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
                        .inner_margin(Margin::symmetric(12, 6)),
                )
                .show(ctx, |ui| {
                    ui::top_bar::show(self, ui);
                });

            // 2. BOTTOM COLLAPSIBLE & RESIZABLE TELEMETRY DRAWER (TC-DRW-01)
            let drawer_frame = egui::Frame::NONE
                .fill(theme::SURFACE_LOW)
                .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT));
            if self.drawer_collapsed {
                egui::TopBottomPanel::bottom("bottom-drawer")
                    .exact_height(36.0)
                    .resizable(false)
                    .frame(drawer_frame)
                    .show(ctx, |ui| {
                        ui::drawer::show(self, ui);
                    });
            } else {
                egui::TopBottomPanel::bottom("bottom-drawer")
                    .resizable(true)
                    .default_height(216.0)
                    .height_range(120.0..=420.0)
                    .frame(drawer_frame)
                    .show(ctx, |ui| {
                        ui::drawer::show(self, ui);
                    });
            }

            // 3. LEFT 256px PROJECT MODULES PALETTE
            egui::SidePanel::left("left-palette")
                .exact_width(256.0)
                .resizable(false)
                .frame(
                    egui::Frame::NONE
                        .fill(theme::SURFACE_LOW)
                        .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT)),
                )
                .show(ctx, |ui| {
                    ui::palette::show(self, ui);
                });

            // 4. RIGHT 312px CONTEXTUAL INSPECTOR
            egui::SidePanel::right("right-inspector")
                .exact_width(312.0)
                .resizable(false)
                .frame(
                    egui::Frame::NONE
                        .fill(theme::SURFACE_LOW)
                        .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT)),
                )
                .show(ctx, |ui| {
                    ui::inspector::show(self, ui);
                });

            // 5. CENTER FLUID DOT-GRID TOPOLOGY CANVAS
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(theme::SURFACE_LOWEST))
                .show(ctx, |ui| {
                    ui::canvas::show(self, ui);
                });
        }

        // Modals (`+ Add Machine`, `+ Custom Command`, `Save / New Mesh`, Clear Cache, Exit)
        ui::modals::show(self, ctx);

        // Subtle status toast banner at top-center of canvas when controller or save triggers feedback.
        if let Some(msg) = self.status_toast.clone() {
            egui::Area::new(egui::Id::new("status-toast"))
                .anchor(egui::Align2::CENTER_TOP, egui::Vec2::new(0.0, 58.0))
                .show(ctx, |ui| {
                    egui::Frame::NONE
                        .fill(theme::SURFACE_HIGH)
                        .stroke(Stroke::new(1.0_f32, theme::PRIMARY.gamma_multiply(0.7)))
                        .corner_radius(egui::CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(&msg)
                                        .font(theme::ui_font(12.0))
                                        .color(theme::ON_SURFACE),
                                );
                                if ui
                                    .add(
                                        egui::Button::new(
                                            egui::RichText::new("×")
                                                .font(theme::mono_font(12.0))
                                                .color(theme::ON_SURFACE_MUTED),
                                        )
                                        .frame(false),
                                    )
                                    .clicked()
                                {
                                    self.status_toast = None;
                                }
                            });
                        });
                });
        }

        // Periodic UI refresh so live 2-second telemetry and logs paint immediately.
        ctx.request_repaint_after(Duration::from_millis(250));
    }

    /// Touch-friendly responsive mobile workbench for Android phones and narrow displays (`< 760dp`).
    fn render_mobile_layout(&mut self, ctx: &Context) {
        // 1. Compact 52px Mobile Top Header
        egui::TopBottomPanel::top("mobile-header")
            .exact_height(52.0)
            .frame(
                egui::Frame::NONE
                    .fill(theme::SURFACE_LOW)
                    .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
                    .inner_margin(Margin::symmetric(10, 8)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let (logo_r, _) =
                        ui.allocate_exact_size(egui::Vec2::splat(26.0), egui::Sense::hover());
                    ui.painter().rect_filled(
                        logo_r,
                        egui::CornerRadius::same(6),
                        theme::PRIMARY.gamma_multiply(0.18),
                    );
                    theme::stroke_rect(
                        ui.painter(),
                        logo_r,
                        6,
                        theme::PRIMARY.gamma_multiply(0.45),
                    );
                    crate::icons::paint_mesh_logo(ui.painter(), logo_r.shrink(4.5), theme::PRIMARY);
                    ui.label(
                        egui::RichText::new("R.S.N.M")
                            .font(theme::headline_font(14.5))
                            .color(theme::ON_SURFACE),
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        if self.snapshot.session_active {
                            if theme::destructive_button(ui, "■ Stop").clicked() {
                                self.controller.send(ControllerCommand::StopAll);
                            }
                        } else if theme::primary_button(ui, "▶ Start").clicked() {
                            self.recompute_validation();
                            self.controller.send(ControllerCommand::StartSession {
                                graph: self.graph.clone(),
                            });
                        }

                        if theme::secondary_button(ui, "+ Node").clicked() {
                            self.add_machine_modal.open = true;
                            self.add_machine_modal.replace_slot_id = None;
                            self.add_machine_modal.status_msg = None;
                        }

                        let save_lbl = if self.mesh_dirty { "Save •" } else { "Save" };
                        if theme::secondary_button(ui, save_lbl).clicked() {
                            self.save_current_mesh();
                        }
                    });
                });
            });

        // 2. Touch-Friendly 54px Bottom Navigation Bar
        egui::TopBottomPanel::bottom("mobile-nav")
            .exact_height(54.0)
            .frame(
                egui::Frame::NONE
                    .fill(theme::SURFACE_LOW)
                    .stroke(Stroke::new(1.0_f32, theme::OUTLINE_VARIANT))
                    .inner_margin(Margin::symmetric(6, 6)),
            )
            .show(ctx, |ui| {
                let tab_w = ((ui.available_width() - 18.0) * 0.25).max(64.0);
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for (tab, label) in [
                        (MobileTab::Mesh, "Mesh"),
                        (MobileTab::Modules, "Modules"),
                        (MobileTab::Inspector, "Inspect"),
                        (MobileTab::Logs, "Logs"),
                    ] {
                        let active = self.mobile_tab == tab;
                        let btn = egui::Button::new(
                            egui::RichText::new(label)
                                .font(theme::ui_font(12.5))
                                .color(if active {
                                    theme::ON_SURFACE
                                } else {
                                    theme::ON_SURFACE_MUTED
                                }),
                        )
                        .fill(if active {
                            theme::PRIMARY.gamma_multiply(0.24)
                        } else {
                            theme::SURFACE_CONTAINER
                        })
                        .stroke(Stroke::new(
                            1.0_f32,
                            if active {
                                theme::PRIMARY
                            } else {
                                theme::OUTLINE_VARIANT
                            },
                        ))
                        .corner_radius(egui::CornerRadius::same(8))
                        .min_size(egui::Vec2::new(tab_w, 40.0));
                        if ui.add(btn).clicked() {
                            self.mobile_tab = tab;
                        }
                    }
                });
            });

        // 3. Full-Bleed Active Mobile View
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(match self.mobile_tab {
                MobileTab::Mesh => theme::SURFACE_LOWEST,
                _ => theme::SURFACE_LOW,
            }))
            .show(ctx, |ui| match self.mobile_tab {
                MobileTab::Mesh => ui::canvas::show(self, ui),
                MobileTab::Modules => ui::palette::show(self, ui),
                MobileTab::Inspector => ui::inspector::show(self, ui),
                MobileTab::Logs => {
                    self.drawer_collapsed = false;
                    ui::drawer::show(self, ui);
                }
            });
    }
}

impl eframe::App for RsnmApp {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.render_ui(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.controller.shutdown();
    }
}

fn sync_local_node_metadata(graph: &mut MeshGraph, snapshot: &ControllerSnapshot) {
    for node in &mut graph.nodes {
        if node.is_local {
            node.os = OsKind::current();
            node.address = snapshot.local_addr.clone();
            if let Some(name) = snapshot.peer_names.get(&node.id) {
                node.name = format!("{name} — {}", OsKind::current().short_label());
            }
        }
        if let Some(&state) = snapshot.peer_states.get(&node.id) {
            node.state = state;
        }
    }
}
