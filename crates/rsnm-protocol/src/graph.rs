//! Visual node-mesh topology graph, presets, validation, and topological execution planner.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::auth::NodeId;
use crate::error::ProtocolError;
use crate::telemetry::{HardwareTelemetry, OsKind};
use crate::toolchain::ToolchainKind;
use crate::tunnel::{TunnelDirection, TunnelProtocol};

/// Mesh preset classification (custom user-authored topologies).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PresetKind {
    #[default]
    #[serde(other)]
    Custom,
}

/// Live connection state of a machine node in the mesh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NodeConnectionState {
    Ready,
    Syncing,
    #[default]
    Offline,
    Error,
}

impl NodeConnectionState {
    /// Concise badge label for the machine card header pill.
    #[must_use]
    pub const fn badge_label(self) -> &'static str {
        match self {
            Self::Ready => "Mesh Ready",
            Self::Syncing => "Syncing",
            Self::Offline => "Offline",
            Self::Error => "Error",
        }
    }
}

/// A physical or virtual machine card on the topology canvas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeCard {
    pub id: NodeId,
    pub name: String,
    pub address: String,
    #[serde(default)]
    pub os: OsKind,
    #[serde(default)]
    pub is_local: bool,
    /// Logical canvas coordinates `(x, y)` in unscaled canvas pixels.
    #[serde(default)]
    pub position: [f32; 2],
    #[serde(default)]
    pub state: NodeConnectionState,
}

/// Palette section grouping matching the 3-group Stitch sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleCategory {
    AppDebug,
    PortableRuntime,
    AiGpu,
}

impl ModuleCategory {
    /// Uppercase micro-section title for the left palette.
    #[must_use]
    pub const fn section_title(self) -> &'static str {
        match self {
            Self::AppDebug => "APP & DEBUG",
            Self::PortableRuntime => "PORTABLE RUNTIMES",
            Self::AiGpu => "AI & GPU",
        }
    }
}

/// Concrete workload archetype draggable onto any machine node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleKind {
    IdeEditor,
    BuildCompiler,
    AndroidEmulator,
    DevToolsProfiler,
    PortableService,
    BackendServer,
    RemoteLlmServer,
    GpuRpcWorker,
    PythonMlTask,
    CustomCommand,
}

/// Execution lifecycle state of a module assigned to a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ModuleStatus {
    #[default]
    Idle,
    Provisioning,
    Running,
    Warning,
    Failed,
}

impl ModuleStatus {
    /// Status badge label shown in the right Inspector header.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Provisioning => "Provisioning",
            Self::Running => "Running",
            Self::Warning => "Warning",
            Self::Failed => "Failed",
        }
    }
}

/// Port forwarding rule owned by a module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortMapping {
    pub local_port: u16,
    pub remote_port: u16,
    #[serde(default)]
    pub protocol: TunnelProtocol,
    #[serde(default)]
    pub direction: TunnelDirection,
}

/// A configured module instance assigned to a node in the mesh graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleInstance {
    pub id: String,
    pub name: String,
    pub kind: ModuleKind,
    pub category: ModuleCategory,
    pub assigned_node_id: NodeId,
    pub command: String,
    #[serde(default = "default_working_dir")]
    pub working_dir: String,
    #[serde(default)]
    pub required_toolchain: Option<ToolchainKind>,
    #[serde(default)]
    pub sdk_version: String,
    #[serde(default = "default_true")]
    pub isolated_cache: bool,
    #[serde(default = "default_cpu_limit")]
    pub cpu_limit_pct: u8,
    #[serde(default)]
    pub ram_limit_mb: u64,
    #[serde(default)]
    pub requires_gpu: bool,
    #[serde(default)]
    pub ports: Vec<PortMapping>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub gpu_acceleration: bool,
    #[serde(default)]
    pub mirror_screen: bool,
    #[serde(default)]
    pub sync_workspace: bool,
    #[serde(default)]
    pub status: ModuleStatus,
    #[serde(default)]
    pub warning: Option<String>,
}

fn default_working_dir() -> String {
    ".".to_owned()
}

const fn default_true() -> bool {
    true
}

const fn default_cpu_limit() -> u8 {
    100
}

impl ModuleInstance {
    /// Primary display port badge (e.g. `:5555`), if any ports are configured.
    #[must_use]
    pub fn primary_port(&self) -> Option<u16> {
        self.ports.first().map(|p| p.remote_port)
    }
}

/// Directed animated tunnel edge connecting two modules/nodes on the canvas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunnelEdge {
    pub id: String,
    pub from_node_id: NodeId,
    pub to_node_id: NodeId,
    pub from_module_id: String,
    pub to_module_id: String,
    pub label: String,
    #[serde(default)]
    pub protocol: TunnelProtocol,
    #[serde(default)]
    pub direction: TunnelDirection,
    pub local_port: u16,
    pub remote_port: u16,
    #[serde(default)]
    pub active: bool,
}

/// Complete serializable topology graph for an R.S.N.M workspace session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeshGraph {
    pub project_name: String,
    #[serde(default = "default_working_dir")]
    pub project_root: String,
    #[serde(default)]
    pub active_preset: PresetKind,
    #[serde(default)]
    pub nodes: Vec<NodeCard>,
    #[serde(default)]
    pub modules: Vec<ModuleInstance>,
    #[serde(default)]
    pub edges: Vec<TunnelEdge>,
}

impl MeshGraph {
    /// Recomputes edge endpoints after a module is dragged to a different machine card.
    pub fn reassign_module(&mut self, module_id: &str, target_node_id: &NodeId) -> bool {
        let Some(module) = self.modules.iter_mut().find(|m| m.id == module_id) else {
            return false;
        };
        if &module.assigned_node_id == target_node_id {
            return false;
        }
        module.assigned_node_id = target_node_id.clone();

        for edge in &mut self.edges {
            if edge.from_module_id == module_id {
                edge.from_node_id = target_node_id.clone();
            }
            if edge.to_module_id == module_id {
                edge.to_node_id = target_node_id.clone();
            }
        }
        self.auto_wire_edges();
        true
    }

    /// Automatically creates missing tunnel edges between compatible modules placed on distinct nodes
    /// (e.g., `IdeEditor` on Node A <-> `AndroidEmulator` on Node B creates `ADB :5555 → Local`).
    pub fn auto_wire_edges(&mut self) {
        let mut new_edges = Vec::new();
        for consumer in &self.modules {
            for provider in &self.modules {
                if consumer.id == provider.id
                    || consumer.assigned_node_id == provider.assigned_node_id
                {
                    continue;
                }
                let maybe_rule = match (consumer.kind, provider.kind) {
                    (ModuleKind::IdeEditor, ModuleKind::AndroidEmulator) => Some((
                        "ADB :5555 → Local",
                        TunnelProtocol::Adb,
                        TunnelDirection::LocalForward,
                        5555u16,
                    )),
                    (ModuleKind::IdeEditor, ModuleKind::RemoteLlmServer) => Some((
                        "LLM API :11434",
                        TunnelProtocol::AiApi,
                        TunnelDirection::LocalForward,
                        11434u16,
                    )),
                    (ModuleKind::RemoteLlmServer, ModuleKind::GpuRpcWorker) => Some((
                        "GPU RPC :50052",
                        TunnelProtocol::LlamaRpc,
                        TunnelDirection::PeerToPeer,
                        50052u16,
                    )),
                    (
                        ModuleKind::IdeEditor | ModuleKind::BackendServer | ModuleKind::BuildCompiler,
                        ModuleKind::PortableService,
                    ) => Some((
                        "Service :5432",
                        TunnelProtocol::Tcp,
                        TunnelDirection::LocalForward,
                        provider.primary_port().unwrap_or(5432),
                    )),
                    _ => None,
                };

                if let Some((label, protocol, direction, default_port)) = maybe_rule {
                    let already_exists = self.edges.iter().any(|e| {
                        e.from_module_id == consumer.id && e.to_module_id == provider.id
                    }) || new_edges.iter().any(|e: &TunnelEdge| {
                        e.from_module_id == consumer.id && e.to_module_id == provider.id
                    });
                    if !already_exists {
                        let port = provider.primary_port().unwrap_or(default_port);
                        new_edges.push(TunnelEdge {
                            id: format!("edge-auto-{}-{}", consumer.id, provider.id),
                            from_node_id: consumer.assigned_node_id.clone(),
                            to_node_id: provider.assigned_node_id.clone(),
                            from_module_id: consumer.id.clone(),
                            to_module_id: provider.id.clone(),
                            label: label.to_owned(),
                            protocol,
                            direction,
                            local_port: port,
                            remote_port: port,
                            active: false,
                        });
                    }
                }
            }
        }
        self.edges.extend(new_edges);
    }
}

/// Severity of a pre-launch validation finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValidationSeverity {
    Warning,
    Error,
}

/// Pre-launch diagnostic produced by [`plan_execution`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationIssue {
    pub severity: ValidationSeverity,
    pub module_id: Option<String>,
    pub node_id: Option<NodeId>,
    pub code: String,
    pub message: String,
}

impl fmt::Display for ValidationIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

/// Ordered action in a compiled topological execution plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExecutionStep {
    /// Incrementally sync local project workspace to a remote node.
    SyncWorkspace {
        node_id: NodeId,
        project_id: String,
    },
    /// Provision (same-OS peer sync or cross-OS portable download) a required toolchain.
    EnsureToolchain {
        node_id: NodeId,
        toolchain: ToolchainKind,
    },
    /// Launch an isolated module process on its assigned node.
    StartModule {
        node_id: NodeId,
        module_id: String,
        /// Optional `--rpc host1:port,host2:port` endpoints injected for Mode B distributed LLM inference.
        rpc_endpoints: Vec<String>,
    },
    /// Open a bidirectional mesh tunnel between nodes.
    OpenTunnel {
        edge_id: String,
        from_node_id: NodeId,
        to_node_id: NodeId,
        direction: TunnelDirection,
        protocol: TunnelProtocol,
        local_port: u16,
        remote_port: u16,
    },
}

/// Compiled pre-launch validation results and topological launch sequence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionPlan {
    pub issues: Vec<ValidationIssue>,
    pub steps: Vec<ExecutionStep>,
}

impl ExecutionPlan {
    /// Returns true if any blocking error prevents launching the session.
    #[must_use]
    pub fn has_errors(&self) -> bool {
        self.issues
            .iter()
            .any(|i| i.severity == ValidationSeverity::Error)
    }
}

/// Validates a [`MeshGraph`] against live node telemetry and builds a topologically ordered [`ExecutionPlan`].
pub fn plan_execution(
    graph: &MeshGraph,
    telemetry: &HashMap<NodeId, HardwareTelemetry>,
) -> Result<ExecutionPlan, ProtocolError> {
    let mut issues = Vec::new();
    let node_map: HashMap<&NodeId, &NodeCard> = graph.nodes.iter().map(|n| (&n.id, n)).collect();
    let module_map: HashMap<&str, &ModuleInstance> =
        graph.modules.iter().map(|m| (m.id.as_str(), m)).collect();

    // 1. Validate GPU compatibility, offline hosts, and port collisions.
    let mut host_ports: HashMap<(&NodeId, u16), &str> = HashMap::new();

    for module in &graph.modules {
        match node_map.get(&module.assigned_node_id) {
            None => {
                issues.push(ValidationIssue {
                    severity: ValidationSeverity::Error,
                    module_id: Some(module.id.clone()),
                    node_id: Some(module.assigned_node_id.clone()),
                    code: "MISSING_NODE".to_owned(),
                    message: format!(
                        "module '{}' is assigned to unknown node '{}'",
                        module.name, module.assigned_node_id
                    ),
                });
            }
            Some(node) => {
                if node.state == NodeConnectionState::Offline {
                    issues.push(ValidationIssue {
                        severity: ValidationSeverity::Warning,
                        module_id: Some(module.id.clone()),
                        node_id: Some(node.id.clone()),
                        code: "NODE_OFFLINE".to_owned(),
                        message: format!(
                            "node '{}' is offline; pair it before starting '{}'",
                            node.name, module.name
                        ),
                    });
                }

                if module.requires_gpu {
                    let has_gpu = telemetry
                        .get(&node.id)
                        .map(HardwareTelemetry::has_dedicated_gpu)
                        .unwrap_or_else(|| {
                            // Heuristic for offline preset cards before telemetry arrives.
                            let lower = node.name.to_lowercase();
                            lower.contains("rtx") || lower.contains("gpu")
                        });
                    if !has_gpu {
                        issues.push(ValidationIssue {
                            severity: ValidationSeverity::Warning,
                            module_id: Some(module.id.clone()),
                            node_id: Some(node.id.clone()),
                            code: "NO_GPU".to_owned(),
                            message: format!(
                                "module '{}' requires a dedicated GPU, but '{}' has no dedicated GPU",
                                module.name, node.name
                            ),
                        });
                    }
                }
            }
        }

        for port in &module.ports {
            if let Some(existing) = host_ports.insert((&module.assigned_node_id, port.remote_port), &module.id)
                && existing != module.id.as_str()
            {
                issues.push(ValidationIssue {
                    severity: ValidationSeverity::Error,
                    module_id: Some(module.id.clone()),
                    node_id: Some(module.assigned_node_id.clone()),
                    code: "PORT_COLLISION".to_owned(),
                    message: format!(
                        "port :{} on node '{}' is claimed by both '{}' and '{}'",
                        port.remote_port, module.assigned_node_id, existing, module.id
                    ),
                });
            }
        }
    }

    // 2. Build dependency DAG among modules: if edge goes from A -> B, A depends on B starting first
    // (e.g. IDE -> Emulator, LlamaMaster -> GpuRpcWorker, Frontend -> Backend -> DB).
    let mut in_degree: HashMap<&str, usize> = graph
        .modules
        .iter()
        .map(|m| (m.id.as_str(), 0usize))
        .collect();
    let mut dependents: HashMap<&str, Vec<&str>> = HashMap::new();

    for edge in &graph.edges {
        if edge.from_module_id == edge.to_module_id {
            continue;
        }
        if module_map.contains_key(edge.from_module_id.as_str())
            && module_map.contains_key(edge.to_module_id.as_str())
        {
            dependents
                .entry(edge.to_module_id.as_str())
                .or_default()
                .push(edge.from_module_id.as_str());
            if let Some(deg) = in_degree.get_mut(edge.from_module_id.as_str()) {
                *deg += 1;
            }
        }
    }

    // Kahn's topological sort (providers first, consumers after).
    let mut queue: VecDeque<&str> = graph
        .modules
        .iter()
        .filter(|m| in_degree.get(m.id.as_str()).copied().unwrap_or(0) == 0)
        .map(|m| m.id.as_str())
        .collect();

    let mut ordered_modules: Vec<&str> = Vec::with_capacity(graph.modules.len());
    while let Some(mod_id) = queue.pop_front() {
        ordered_modules.push(mod_id);
        if let Some(next_list) = dependents.get(mod_id) {
            for &dependent in next_list {
                if let Some(deg) = in_degree.get_mut(dependent) {
                    *deg = deg.saturating_sub(1);
                    if *deg == 0 {
                        queue.push_back(dependent);
                    }
                }
            }
        }
    }

    if ordered_modules.len() != graph.modules.len() {
        let cyclic: Vec<&str> = in_degree
            .into_iter()
            .filter_map(|(k, d)| (d > 0).then_some(k))
            .collect();
        return Err(ProtocolError::CycleDetected(cyclic.join(", ")));
    }

    // 3. Emit ordered execution steps.
    let mut steps = Vec::new();
    let mut synced_nodes: HashSet<NodeId> = HashSet::new();
    let mut ensured_toolchains: HashSet<(NodeId, ToolchainKind)> = HashSet::new();

    // Step Phase A: Workspace syncs to remote nodes requiring project source.
    for module in &graph.modules {
        let is_remote = node_map
            .get(&module.assigned_node_id)
            .is_some_and(|n| !n.is_local);
        if module.sync_workspace && is_remote && synced_nodes.insert(module.assigned_node_id.clone())
        {
            steps.push(ExecutionStep::SyncWorkspace {
                node_id: module.assigned_node_id.clone(),
                project_id: graph.project_name.clone(),
            });
        }
    }

    // Step Phase B: Provision required portable toolchains on assigned nodes.
    for module in &graph.modules {
        if let Some(tc) = module.required_toolchain
            && ensured_toolchains.insert((module.assigned_node_id.clone(), tc))
        {
            steps.push(ExecutionStep::EnsureToolchain {
                node_id: module.assigned_node_id.clone(),
                toolchain: tc,
            });
        }
    }

    // Collect Mode B Llama RPC worker endpoints keyed by master module id.
    let mut rpc_map: HashMap<&str, Vec<String>> = HashMap::new();
    for edge in &graph.edges {
        if edge.protocol == TunnelProtocol::LlamaRpc {
            rpc_map
                .entry(edge.from_module_id.as_str())
                .or_default()
                .push(format!("127.0.0.1:{}", edge.local_port));
        }
    }

    // Step Phase C: Start provider modules & open tunnels as their provider becomes live.
    let local_node_id = graph
        .nodes
        .iter()
        .find(|n| n.is_local)
        .map(|n| n.id.clone());
    let mut opened_edges: HashSet<&str> = HashSet::new();
    let mut opened_ports: HashSet<(NodeId, u16, u16)> = HashSet::new();

    for mod_id in ordered_modules {
        let Some(module) = module_map.get(mod_id) else {
            continue;
        };

        let rpc_endpoints = rpc_map.remove(mod_id).unwrap_or_default();
        steps.push(ExecutionStep::StartModule {
            node_id: module.assigned_node_id.clone(),
            module_id: module.id.clone(),
            rpc_endpoints,
        });

        // Immediately open any explicit edge tunnel whose target provider module just started.
        for edge in &graph.edges {
            if edge.to_module_id == mod_id
                && edge.from_node_id != edge.to_node_id
                && opened_edges.insert(edge.id.as_str())
            {
                opened_ports.insert((
                    edge.to_node_id.clone(),
                    edge.local_port,
                    edge.remote_port,
                ));
                steps.push(ExecutionStep::OpenTunnel {
                    edge_id: edge.id.clone(),
                    from_node_id: edge.from_node_id.clone(),
                    to_node_id: edge.to_node_id.clone(),
                    direction: edge.direction,
                    protocol: edge.protocol,
                    local_port: edge.local_port,
                    remote_port: edge.remote_port,
                });
            }
        }

        // Also open declared port forwards for standalone remote modules not already wired by an edge
        // (e.g., Remote LLM API :11434, DevTools :9100, or custom forwarded services).
        let is_remote = node_map
            .get(&module.assigned_node_id)
            .is_some_and(|n| !n.is_local);
        if is_remote && let Some(ref local_id) = local_node_id {
            for port in &module.ports {
                if port.local_port == 0 || port.remote_port == 0 {
                    continue;
                }
                let key = (
                    module.assigned_node_id.clone(),
                    port.local_port,
                    port.remote_port,
                );
                if opened_ports.insert(key) {
                    steps.push(ExecutionStep::OpenTunnel {
                        edge_id: format!("port-{}-{}", module.id, port.local_port),
                        from_node_id: local_id.clone(),
                        to_node_id: module.assigned_node_id.clone(),
                        direction: port.direction,
                        protocol: port.protocol,
                        local_port: port.local_port,
                        remote_port: port.remote_port,
                    });
                }
            }
        }
    }

    Ok(ExecutionPlan { issues, steps })
}

impl MeshGraph {
    /// Creates a clean default mesh containing only the local machine card.
    #[must_use]
    pub fn new_default(project_name: impl Into<String>) -> Self {
        Self {
            project_name: project_name.into(),
            project_root: ".".to_owned(),
            active_preset: PresetKind::Custom,
            nodes: vec![NodeCard {
                id: NodeId::new("node-local"),
                name: format!("Local Host — {}", OsKind::current().short_label()),
                address: "127.0.0.1:47470".to_owned(),
                os: OsKind::current(),
                is_local: true,
                position: [240.0, 140.0],
                state: NodeConnectionState::Ready,
            }],
            modules: Vec::new(),
            edges: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_module(id: &str, node: &str, kind: ModuleKind, requires_gpu: bool) -> ModuleInstance {
        ModuleInstance {
            id: id.to_owned(),
            name: id.to_owned(),
            kind,
            category: if requires_gpu {
                ModuleCategory::AiGpu
            } else {
                ModuleCategory::AppDebug
            },
            assigned_node_id: NodeId::new(node),
            command: "echo ok".to_owned(),
            working_dir: ".".to_owned(),
            required_toolchain: None,
            sdk_version: String::new(),
            isolated_cache: true,
            cpu_limit_pct: 100,
            ram_limit_mb: 0,
            requires_gpu,
            ports: Vec::new(),
            env: BTreeMap::new(),
            gpu_acceleration: requires_gpu,
            mirror_screen: false,
            sync_workspace: false,
            status: ModuleStatus::Idle,
            warning: None,
        }
    }

    #[test]
    fn default_mesh_creates_local_node_and_plans_cleanly() {
        let graph = MeshGraph::new_default("my-mesh");
        assert_eq!(graph.project_name, "my-mesh");
        assert_eq!(graph.nodes.len(), 1);
        assert!(graph.nodes[0].is_local);
        assert!(graph.modules.is_empty());
        assert!(graph.edges.is_empty());
        let plan = plan_execution(&graph, &HashMap::new());
        assert!(plan.is_ok());
    }

    #[test]
    fn planner_warns_when_gpu_module_placed_on_cpu_only_node_and_orders_rpc_first() {
        let mut graph = MeshGraph::new_default("ai-test");
        graph.nodes.push(NodeCard {
            id: NodeId::new("node-worker"),
            name: "Worker".to_owned(),
            address: "192.168.1.50:47470".to_owned(),
            os: OsKind::Linux,
            is_local: false,
            position: [560.0, 140.0],
            state: NodeConnectionState::Ready,
        });
        graph.modules.push(test_module(
            "mod-llm-server",
            "node-local",
            ModuleKind::RemoteLlmServer,
            true,
        ));
        graph.modules.push(test_module(
            "mod-gpu-rpc",
            "node-worker",
            ModuleKind::GpuRpcWorker,
            true,
        ));
        graph.edges.push(TunnelEdge {
            id: "edge-rpc".to_owned(),
            from_node_id: NodeId::new("node-local"),
            to_node_id: NodeId::new("node-worker"),
            from_module_id: "mod-llm-server".to_owned(),
            to_module_id: "mod-gpu-rpc".to_owned(),
            label: "RPC :50052".to_owned(),
            protocol: TunnelProtocol::LlamaRpc,
            direction: TunnelDirection::LocalForward,
            local_port: 50052,
            remote_port: 50052,
            active: false,
        });

        let Ok(plan) = plan_execution(&graph, &HashMap::new()) else {
            panic!("plan should succeed");
        };

        assert!(plan.issues.iter().any(|i| i.code == "NO_GPU"));

        // Verify GpuRpcWorker starts BEFORE Llama.cpp LLM master.
        let rpc_pos = plan.steps.iter().position(|s| {
            matches!(s, ExecutionStep::StartModule { module_id, .. } if module_id == "mod-gpu-rpc")
        });
        let llm_pos = plan.steps.iter().position(|s| {
            matches!(s, ExecutionStep::StartModule { module_id, .. } if module_id == "mod-llm-server")
        });
        assert!(rpc_pos.is_some() && llm_pos.is_some());
        assert!(rpc_pos < llm_pos);
    }

    #[test]
    fn planner_detects_dependency_cycles() {
        let mut graph = MeshGraph::new_default("cycle-test");
        graph.modules.push(test_module(
            "mod-a",
            "node-local",
            ModuleKind::CustomCommand,
            false,
        ));
        graph.modules.push(test_module(
            "mod-b",
            "node-local",
            ModuleKind::CustomCommand,
            false,
        ));
        graph.edges.push(TunnelEdge {
            id: "edge-ab".to_owned(),
            from_node_id: NodeId::new("node-local"),
            to_node_id: NodeId::new("node-local"),
            from_module_id: "mod-a".to_owned(),
            to_module_id: "mod-b".to_owned(),
            label: "A->B".to_owned(),
            protocol: TunnelProtocol::Tcp,
            direction: TunnelDirection::LocalForward,
            local_port: 8001,
            remote_port: 8001,
            active: false,
        });
        graph.edges.push(TunnelEdge {
            id: "edge-ba".to_owned(),
            from_node_id: NodeId::new("node-local"),
            to_node_id: NodeId::new("node-local"),
            from_module_id: "mod-b".to_owned(),
            to_module_id: "mod-a".to_owned(),
            label: "B->A".to_owned(),
            protocol: TunnelProtocol::Tcp,
            direction: TunnelDirection::LocalForward,
            local_port: 8002,
            remote_port: 8002,
            active: false,
        });

        let err = plan_execution(&graph, &HashMap::new());
        assert!(matches!(err, Err(ProtocolError::CycleDetected(_))));
    }
}
