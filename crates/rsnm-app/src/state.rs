//! UI state models, palette templates, canvas camera transforms, and drag-and-drop payloads.

use std::collections::BTreeMap;

use egui::{Pos2, Rect, Vec2};
use rsnm_protocol::{
    ModuleCategory, ModuleInstance, ModuleKind, ModuleStatus, NodeId, PortMapping, ToolchainKind,
    TunnelDirection, TunnelProtocol,
};

/// Active selection synchronized between the topology canvas and the right Inspector panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    Module(String),
    Machine(NodeId),
    Edge(String),
}

/// Active tab inside the right Inspector panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InspectorTab {
    #[default]
    Module,
    HostMachine,
}

/// Active tab inside the collapsible bottom drawer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DrawerTab {
    #[default]
    UnifiedLogs,
    ActiveTunnels,
    ToolchainsWorkloads,
}

/// Active screen tab when running on compact mobile displays (e.g. Android phone `< 760dp`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MobileTab {
    #[default]
    Mesh,
    Modules,
    Inspector,
    Logs,
}

/// Category filter pills inside the Unified Logs drawer tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogFilter {
    #[default]
    All,
    Adb,
    AiGpu,
    Runtime,
}

impl LogFilter {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Adb => "ADB",
            Self::AiGpu => "AI / GPU",
            Self::Runtime => "Runtime",
        }
    }
}

/// Draggable item currently held by the pointer (either from the left palette or an existing card).
#[derive(Debug, Clone)]
pub enum DragPayload {
    PaletteTemplate(PaletteTemplate),
    AssignedModule { module_id: String, name: String },
}

/// Template card shown in the left "Project Modules" sidebar palette.
#[derive(Debug, Clone)]
pub struct PaletteTemplate {
    pub name: String,
    pub badge: String,
    pub kind: ModuleKind,
    pub category: ModuleCategory,
    pub default_port: u16,
    pub protocol: TunnelProtocol,
    pub default_command: String,
    pub required_toolchain: Option<ToolchainKind>,
    pub requires_gpu: bool,
    pub sync_workspace: bool,
}

impl PaletteTemplate {
    /// Instantiates a fresh [`ModuleInstance`] assigned to `node_id`.
    #[must_use]
    pub fn instantiate(&self, node_id: NodeId) -> ModuleInstance {
        let short_id = &uuid::Uuid::new_v4().simple().to_string()[..8];
        let mut env = BTreeMap::new();
        if self.requires_gpu {
            env.insert("CUDA_VISIBLE_DEVICES".to_owned(), "0".to_owned());
        }
        ModuleInstance {
            id: format!("mod-{short_id}"),
            name: self.name.clone(),
            kind: self.kind,
            category: self.category,
            assigned_node_id: node_id,
            command: self.default_command.clone(),
            working_dir: ".".to_owned(),
            required_toolchain: self.required_toolchain,
            sdk_version: self
                .required_toolchain
                .map_or_else(String::new, |t| t.default_version().to_owned()),
            isolated_cache: true,
            cpu_limit_pct: 100,
            ram_limit_mb: 0,
            requires_gpu: self.requires_gpu,
            ports: vec![PortMapping {
                local_port: self.default_port,
                remote_port: self.default_port,
                protocol: self.protocol,
                direction: TunnelDirection::LocalForward,
            }],
            env,
            gpu_acceleration: self.requires_gpu,
            mirror_screen: self.kind == ModuleKind::AndroidEmulator,
            sync_workspace: self.sync_workspace,
            status: ModuleStatus::Idle,
            warning: None,
        }
    }
}

/// Default 9-module palette faithfully matching the Stitch 3-section sidebar.
#[must_use]
pub fn default_palette_templates() -> Vec<PaletteTemplate> {
    vec![
        // Section 1: APP & DEBUG
        PaletteTemplate {
            name: "IDE / Editor".to_owned(),
            badge: "CPU".to_owned(),
            kind: ModuleKind::IdeEditor,
            category: ModuleCategory::AppDebug,
            default_port: 3030,
            protocol: TunnelProtocol::VmService,
            default_command: "flutter attach --debug-port 8888".to_owned(),
            required_toolchain: Some(ToolchainKind::FlutterSdk),
            requires_gpu: false,
            sync_workspace: true,
        },
        PaletteTemplate {
            name: "Build & Compiler".to_owned(),
            badge: "CPU".to_owned(),
            kind: ModuleKind::BuildCompiler,
            category: ModuleCategory::AppDebug,
            default_port: 4040,
            protocol: TunnelProtocol::Tcp,
            default_command: "cargo build --release".to_owned(),
            required_toolchain: Some(ToolchainKind::RustCargo),
            requires_gpu: false,
            sync_workspace: true,
        },
        PaletteTemplate {
            name: "Android Emulator".to_owned(),
            badge: "GPU".to_owned(),
            kind: ModuleKind::AndroidEmulator,
            category: ModuleCategory::AppDebug,
            default_port: 5555,
            protocol: TunnelProtocol::Adb,
            default_command: "emulator -avd Pixel_8_API_35 -gpu host -grpc 8554".to_owned(),
            required_toolchain: Some(ToolchainKind::AndroidCmdlineTools),
            requires_gpu: true,
            sync_workspace: false,
        },
        PaletteTemplate {
            name: "DevTools & Profiler".to_owned(),
            badge: "CPU".to_owned(),
            kind: ModuleKind::DevToolsProfiler,
            category: ModuleCategory::AppDebug,
            default_port: 9100,
            protocol: TunnelProtocol::DevTools,
            default_command: "dart devtools --port 9100".to_owned(),
            required_toolchain: Some(ToolchainKind::DartSdk),
            requires_gpu: false,
            sync_workspace: false,
        },
        // Section 2: PORTABLE RUNTIMES
        PaletteTemplate {
            name: "Isolated DB / Service".to_owned(),
            badge: "Runtime".to_owned(),
            kind: ModuleKind::PortableService,
            category: ModuleCategory::PortableRuntime,
            default_port: 5432,
            protocol: TunnelProtocol::Tcp,
            default_command: "postgres -D ~/.rsnm/caches/pgdata -p 5432".to_owned(),
            required_toolchain: None,
            requires_gpu: false,
            sync_workspace: false,
        },
        PaletteTemplate {
            name: "Backend API Runtime".to_owned(),
            badge: "Runtime".to_owned(),
            kind: ModuleKind::BackendServer,
            category: ModuleCategory::PortableRuntime,
            default_port: 8080,
            protocol: TunnelProtocol::Tcp,
            default_command: "node server.js --port 8080".to_owned(),
            required_toolchain: Some(ToolchainKind::NodeJs),
            requires_gpu: false,
            sync_workspace: true,
        },
        // Section 3: AI & GPU
        PaletteTemplate {
            name: "Remote LLM Server".to_owned(),
            badge: "GPU".to_owned(),
            kind: ModuleKind::RemoteLlmServer,
            category: ModuleCategory::AiGpu,
            default_port: 11434,
            protocol: TunnelProtocol::AiApi,
            default_command: "llama-server --host 127.0.0.1 --port 11434 -ngl 99".to_owned(),
            required_toolchain: Some(ToolchainKind::LlamaCpp),
            requires_gpu: true,
            sync_workspace: false,
        },
        PaletteTemplate {
            name: "GPU RPC Worker".to_owned(),
            badge: "GPU".to_owned(),
            kind: ModuleKind::GpuRpcWorker,
            category: ModuleCategory::AiGpu,
            default_port: 50052,
            protocol: TunnelProtocol::LlamaRpc,
            default_command: "rpc-server -H 127.0.0.1 -p 50052".to_owned(),
            required_toolchain: Some(ToolchainKind::LlamaCpp),
            requires_gpu: true,
            sync_workspace: false,
        },
        PaletteTemplate {
            name: "PyTorch / ML Task".to_owned(),
            badge: "GPU".to_owned(),
            kind: ModuleKind::PythonMlTask,
            category: ModuleCategory::AiGpu,
            default_port: 6006,
            protocol: TunnelProtocol::AiApi,
            default_command: "python3 train.py --device cuda".to_owned(),
            required_toolchain: Some(ToolchainKind::PythonStandalone),
            requires_gpu: true,
            sync_workspace: true,
        },
    ]
}

/// Pan & zoom camera for the center interactive topology canvas.
#[derive(Debug, Clone, Copy)]
pub struct CanvasCamera {
    pub pan: Vec2,
    pub zoom: f32,
}

impl Default for CanvasCamera {
    fn default() -> Self {
        Self {
            pan: Vec2::new(36.0, 24.0),
            zoom: 1.0,
        }
    }
}

impl CanvasCamera {
    /// Converts logical canvas coordinates into screen coordinates within `viewport`.
    #[must_use]
    pub fn to_screen(self, viewport: Rect, world: Pos2) -> Pos2 {
        viewport.min + self.pan + world.to_vec2() * self.zoom
    }

    /// Converts screen coordinates back into logical canvas coordinates.
    #[cfg(test)]
    #[must_use]
    pub fn to_world(self, viewport: Rect, screen: Pos2) -> Pos2 {
        let rel = (screen - viewport.min - self.pan) / self.zoom.max(0.1);
        Pos2::new(rel.x, rel.y)
    }

    /// Clamps zoom to ergonomic desktop range (50%..=180%).
    pub fn set_zoom(&mut self, next: f32) {
        self.zoom = next.clamp(0.5, 1.8);
    }

    /// Fits all node bounding boxes comfortably into `viewport`.
    pub fn fit_nodes(&mut self, viewport: Rect, node_positions: &[[f32; 2]]) {
        if node_positions.is_empty() {
            *self = Self::default();
            return;
        }
        let card_w = 280.0;
        let card_h = 224.0;
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for pos in node_positions {
            min_x = min_x.min(pos[0]);
            min_y = min_y.min(pos[1]);
            max_x = max_x.max(pos[0] + card_w);
            max_y = max_y.max(pos[1] + card_h);
        }
        let content_w = (max_x - min_x).max(280.0);
        let content_h = (max_y - min_y).max(224.0);
        let pad_x = 32.0;
        let pad_top = 48.0;
        let pad_bot = 38.0;
        let sx = ((viewport.width() - pad_x * 2.0) / content_w).max(0.5);
        let sy = ((viewport.height() - pad_top - pad_bot) / content_h).max(0.5);
        self.zoom = sx.min(sy).clamp(0.55, 1.05);
        let scaled_w = content_w * self.zoom;
        let scaled_h = content_h * self.zoom;
        self.pan = Vec2::new(
            (viewport.width() - scaled_w) * 0.5 - min_x * self.zoom,
            (viewport.height() - scaled_h) * 0.5 - min_y * self.zoom + 8.0,
        );
    }
}

/// Evaluates a cubic Bezier curve at parameter `t` in `[0.0, 1.0]`.
#[must_use]
pub fn eval_cubic_bezier(p0: Pos2, p1: Pos2, p2: Pos2, p3: Pos2, t: f32) -> Pos2 {
    let u = 1.0 - t;
    let tt = t * t;
    let uu = u * u;
    let uuu = uu * u;
    let ttt = tt * t;

    Pos2::new(
        uuu * p0.x + 3.0 * uu * t * p1.x + 3.0 * u * tt * p2.x + ttt * p3.x,
        uuu * p0.y + 3.0 * uu * t * p1.y + 3.0 * u * tt * p2.y + ttt * p3.y,
    )
}

/// Modal state for `+ Add Machine` (manual IP pairing + live mDNS discovered peer list).
#[derive(Debug, Clone)]
pub struct AddMachineModal {
    pub open: bool,
    pub address: String,
    pub token: String,
    pub replace_slot_id: Option<NodeId>,
    pub status_msg: Option<String>,
}

/// Confirmation modal state for Clear Cache and Active-Session Exit warnings.
#[derive(Debug, Clone, Default)]
pub struct ConfirmDialogs {
    /// Pending Clear Cache confirmation `(node_id, optional toolchain kind, label)`.
    pub clear_cache: Option<(NodeId, Option<ToolchainKind>, String)>,
    /// True when the user clicked window close (`X`) while remote workloads/tunnels are active.
    pub exit_while_active: bool,
    /// True once the user confirmed exit so the next close request proceeds cleanly.
    pub allow_exit: bool,
}

/// Inspector inline form state for adding ports and environment variables with validation.
#[derive(Debug, Clone)]
pub struct InspectorFormState {
    pub new_local_port: String,
    pub new_remote_port: String,
    pub port_error: Option<String>,
    pub new_env_key: String,
    pub new_env_val: String,
}

impl Default for InspectorFormState {
    fn default() -> Self {
        Self {
            new_local_port: "9100".to_owned(),
            new_remote_port: "9100".to_owned(),
            port_error: None,
            new_env_key: String::new(),
            new_env_val: String::new(),
        }
    }
}

impl Default for AddMachineModal {
    fn default() -> Self {
        Self {
            open: false,
            address: "127.0.0.1:47471".to_owned(),
            token: rsnm_node::DEFAULT_PAIRING_TOKEN.to_owned(),
            replace_slot_id: None,
            status_msg: None,
        }
    }
}

/// Modal state for creating or saving a named mesh configuration (`Save As` / `New Mesh`).
#[derive(Debug, Clone, Default)]
pub struct SaveMeshModal {
    pub open: bool,
    pub create_blank: bool,
    pub name: String,
    pub error_msg: Option<String>,
}

/// Modal state for `+ Custom Command` in the left palette.
#[derive(Debug, Clone)]
pub struct CustomCommandModal {
    pub open: bool,
    pub name: String,
    pub command: String,
    pub port: String,
    pub requires_gpu: bool,
    pub sync_workspace: bool,
    pub toolchain: Option<ToolchainKind>,
}

impl Default for CustomCommandModal {
    fn default() -> Self {
        Self {
            open: false,
            name: "Custom Worker".to_owned(),
            command: "echo Hello from R.S.N.M sandbox".to_owned(),
            port: "8000".to_owned(),
            requires_gpu: false,
            sync_workspace: false,
            toolchain: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_world_screen_roundtrip_and_bezier_midpoint() {
        let vp = Rect::from_min_size(Pos2::new(260.0, 48.0), Vec2::new(860.0, 620.0));
        let cam = CanvasCamera {
            pan: Vec2::new(40.0, 20.0),
            zoom: 1.25,
        };
        let world = Pos2::new(120.0, 80.0);
        let screen = cam.to_screen(vp, world);
        let back = cam.to_world(vp, screen);
        assert!((back.x - world.x).abs() < 0.01);
        assert!((back.y - world.y).abs() < 0.01);

        let mid = eval_cubic_bezier(
            Pos2::new(0.0, 0.0),
            Pos2::new(50.0, 0.0),
            Pos2::new(50.0, 100.0),
            Pos2::new(100.0, 100.0),
            0.5,
        );
        assert!((mid.x - 50.0).abs() < 0.01);
        assert!((mid.y - 50.0).abs() < 0.01);
    }
}
