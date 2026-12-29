//! Root `eframe::App` state and 4-zone workbench layout assembly.

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use egui::epaint::Margin;
use egui::{Context, Stroke};
use rsnm_protocol::{
    LogEvent, MeshGraph, OsKind, PresetKind, ValidationIssue, load_builtin_preset, plan_execution,
};

use crate::controller::{ControllerHandle, ControllerSnapshot};
use crate::state::{
    AddMachineModal, CanvasCamera, ConfirmDialogs, CustomCommandModal, DragPayload, DrawerTab,
    InspectorFormState, InspectorTab, LogFilter, PaletteTemplate, Selection,
    default_palette_templates,
};
use crate::{theme, ui};

const MAX_LOG_LINES: usize = 500;

/// Main Resource Share Node Mesh (R.S.N.M) desktop application state.
pub struct RsnmApp {
    pub controller: ControllerHandle,
    pub snapshot: ControllerSnapshot,
    pub graph: MeshGraph,
    pub saved_projects: BTreeMap<String, MeshGraph>,
    pub palette: Vec<PaletteTemplate>,
    pub module_search: String,
    pub collapsed_sections: [bool; 3],
    pub selection: Option<Selection>,
    pub inspector_tab: InspectorTab,
    pub inspector_form: InspectorFormState,
    pub drawer_tab: DrawerTab,
    pub drawer_collapsed: bool,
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
    /// Initializes the Stitch-themed desktop app with the default `Flutter Split` preset.
    #[must_use]
    pub fn new(cc: &eframe::CreationContext<'_>, controller: ControllerHandle) -> Self {
        theme::apply_stitch_theme(&cc.egui_ctx);
        Self::new_with_controller(controller)
    }

    /// Initializes [`RsnmApp`] state without requiring an OS window (used by both GUI & headless UI tests).
    #[must_use]
    pub fn new_with_controller(controller: ControllerHandle) -> Self {
        let snapshot = controller.snapshot_rx.borrow().clone();

        let mut saved_projects = BTreeMap::new();
        for preset in [
            PresetKind::FlutterSplit,
            PresetKind::MultiService,
            PresetKind::DistributedAi,
        ] {
            if let Ok(mut g) = load_builtin_preset(preset) {
                sync_local_node_metadata(&mut g, &snapshot);
                saved_projects.insert(g.project_name.clone(), g);
            }
        }

        let graph = saved_projects
            .get("flutter-ai")
            .cloned()
            .unwrap_or_else(|| MeshGraph {
                project_name: "flutter-ai".to_owned(),
                project_root: ".".to_owned(),
                active_preset: PresetKind::Custom,
                nodes: Vec::new(),
                modules: Vec::new(),
                edges: Vec::new(),
            });

        let initial_selection = graph
            .modules
            .iter()
            .find(|m| m.id == "mod-emulator")
            .or_else(|| graph.modules.first())
            .map(|m| Selection::Module(m.id.clone()));

        let mut app = Self {
            controller,
            snapshot,
            graph,
            saved_projects,
            palette: default_palette_templates(),
            module_search: String::new(),
            collapsed_sections: [false; 3],
            selection: initial_selection,
            inspector_tab: InspectorTab::Module,
            inspector_form: InspectorFormState::default(),
            drawer_tab: DrawerTab::UnifiedLogs,
            drawer_collapsed: false,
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
            confirm_dialogs: ConfirmDialogs::default(),
            status_toast: None,
        };
        app.recompute_validation();
        app
    }

    /// Switches to another saved project, persisting the current project's graph state first.
    pub fn switch_project(&mut self, project_name: &str) {
        if self.graph.project_name == project_name {
            return;
        }
        self.saved_projects
            .insert(self.graph.project_name.clone(), self.graph.clone());
        if let Some(mut next) = self.saved_projects.get(project_name).cloned() {
            sync_local_node_metadata(&mut next, &self.snapshot);
            self.selection = next.modules.first().map(|m| Selection::Module(m.id.clone()));
            self.graph = next;
            self.camera = CanvasCamera::default();
            self.needs_initial_fit = true;
            self.user_panned_canvas = false;
            self.recompute_validation();
        }
    }

    /// Loads one of the built-in declarative presets while preserving the live local node metadata.
    pub fn load_preset(&mut self, preset: PresetKind) {
        self.saved_projects
            .insert(self.graph.project_name.clone(), self.graph.clone());
        if let Ok(mut next) = load_builtin_preset(preset) {
            sync_local_node_metadata(&mut next, &self.snapshot);
            self.selection = next.modules.first().map(|m| Selection::Module(m.id.clone()));
            self.saved_projects
                .insert(next.project_name.clone(), next.clone());
            self.graph = next;
            self.camera = CanvasCamera::default();
            self.needs_initial_fit = true;
            self.user_panned_canvas = false;
            self.recompute_validation();
        }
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

        // Modals (`+ Add Machine`, `+ Custom Command`, Clear Cache Confirm, Exit Confirm)
        ui::modals::show(self, ctx);

        // Subtle status toast banner at top-center of canvas when controller or copy triggers feedback.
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
