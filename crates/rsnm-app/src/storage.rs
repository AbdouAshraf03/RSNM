//! Persistent TOML storage for user-saved R.S.N.M mesh topologies under `~/.rsnm/meshes/`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use rsnm_protocol::MeshGraph;

const ACTIVE_MESH_MARKER: &str = ".active";

/// Returns the default user storage directory for saved meshes (`~/.rsnm/meshes`).
pub fn default_meshes_dir() -> Result<PathBuf> {
    let paths = rsnm_node::NodePaths::default_home()?;
    Ok(paths.root().join("meshes"))
}

/// Converts a user mesh name into a safe filesystem slug (no traversal or invalid path chars).
#[must_use]
pub fn sanitize_mesh_slug(name: &str) -> String {
    let mut slug = String::with_capacity(name.len());
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            slug.push(ch.to_ascii_lowercase());
        } else if ch.is_whitespace() || ch == '.' {
            slug.push('-');
        }
    }
    let trimmed = slug.trim_matches('-').to_owned();
    if trimmed.is_empty() {
        "mesh".to_owned()
    } else {
        trimmed
    }
}

/// Saves `graph` atomically as pretty-formatted TOML inside `dir` and marks it as the active mesh.
pub fn save_mesh_to_dir(dir: &Path, graph: &MeshGraph) -> Result<PathBuf> {
    let name = graph.project_name.trim();
    if name.is_empty() {
        bail!("mesh name cannot be empty");
    }
    std::fs::create_dir_all(dir)
        .with_context(|| format!("failed to create meshes dir {}", dir.display()))?;

    let slug = sanitize_mesh_slug(name);
    let target = dir.join(format!("{slug}.toml"));
    let tmp = dir.join(format!(".{slug}.toml.tmp"));

    let serialized =
        toml::to_string_pretty(graph).context("failed to serialize mesh graph to TOML")?;
    std::fs::write(&tmp, serialized)
        .with_context(|| format!("failed to write temp mesh file {}", tmp.display()))?;
    std::fs::rename(&tmp, &target)
        .with_context(|| format!("failed to commit saved mesh {}", target.display()))?;

    let _ = std::fs::write(dir.join(ACTIVE_MESH_MARKER), name);
    Ok(target)
}

/// Loads all saved `.toml` meshes from `dir` along with the last active mesh name (if present).
#[must_use]
pub fn load_meshes_from_dir(dir: &Path) -> (BTreeMap<String, MeshGraph>, Option<String>) {
    let mut meshes = BTreeMap::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (meshes, None);
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("toml") {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Ok(graph) = toml::from_str::<MeshGraph>(&raw)
            && !graph.project_name.trim().is_empty()
        {
            meshes.insert(graph.project_name.clone(), graph);
        }
    }

    let active = std::fs::read_to_string(dir.join(ACTIVE_MESH_MARKER))
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && meshes.contains_key(s));

    (meshes, active)
}

/// Deletes a saved mesh `.toml` file from `dir` if it exists.
pub fn delete_mesh_from_dir(dir: &Path, project_name: &str) -> Result<()> {
    let slug = sanitize_mesh_slug(project_name);
    let target = dir.join(format!("{slug}.toml"));
    if target.exists() {
        std::fs::remove_file(&target)
            .with_context(|| format!("failed to remove saved mesh {}", target.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rsnm_protocol::{
        ModuleCategory, ModuleInstance, ModuleKind, ModuleStatus, NodeCard, NodeConnectionState,
        NodeId, OsKind,
    };

    use super::*;

    #[test]
    fn save_load_and_delete_mesh_roundtrip() {
        let Ok(tmp) = tempfile::tempdir() else {
            panic!("tempdir failed");
        };
        let mut graph = MeshGraph::new_default("Home Lab Mesh");
        graph.nodes.push(NodeCard {
            id: NodeId::new("node-win"),
            name: "MyPc".to_owned(),
            address: "192.168.1.17:47470".to_owned(),
            os: OsKind::Windows,
            is_local: false,
            position: [560.0, 140.0],
            state: NodeConnectionState::Offline,
        });
        graph.modules.push(ModuleInstance {
            id: "mod-1".to_owned(),
            name: "Worker".to_owned(),
            kind: ModuleKind::CustomCommand,
            category: ModuleCategory::AppDebug,
            assigned_node_id: NodeId::new("node-win"),
            command: "echo hi".to_owned(),
            working_dir: ".".to_owned(),
            required_toolchain: None,
            sdk_version: String::new(),
            isolated_cache: true,
            cpu_limit_pct: 100,
            ram_limit_mb: 0,
            requires_gpu: false,
            ports: Vec::new(),
            env: BTreeMap::new(),
            gpu_acceleration: false,
            mirror_screen: false,
            sync_workspace: false,
            status: ModuleStatus::Idle,
            warning: None,
        });

        let saved_path = save_mesh_to_dir(tmp.path(), &graph);
        assert!(saved_path.is_ok());

        let (loaded, active) = load_meshes_from_dir(tmp.path());
        assert_eq!(active.as_deref(), Some("Home Lab Mesh"));
        let Some(restored) = loaded.get("Home Lab Mesh") else {
            panic!("saved mesh should reload");
        };
        assert_eq!(restored.nodes.len(), 2);
        assert_eq!(restored.modules.len(), 1);
        assert_eq!(restored.nodes[1].address, "192.168.1.17:47470");

        assert!(delete_mesh_from_dir(tmp.path(), "Home Lab Mesh").is_ok());
        let (after_del, _) = load_meshes_from_dir(tmp.path());
        assert!(after_del.is_empty());
    }
}
