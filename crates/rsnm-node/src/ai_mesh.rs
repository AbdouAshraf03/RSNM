//! Built-in GPU offloading (Mode A) & Multi-Node Distributed LLM RPC wiring (Mode B).

use std::collections::BTreeMap;

use rsnm_protocol::{ModuleInstance, ModuleKind};

/// Prepares the final command string and GPU environment variables for AI/LLM workloads.
///
/// - **Mode A (Remote AI API Offloading)**: Ensures `CUDA_VISIBLE_DEVICES` is set when GPU
///   acceleration is enabled so portable `llama-server` / Ollama / Python tasks bind cleanly to the GPU.
/// - **Mode B (Multi-Node Distributed Inference)**: When `rpc_endpoints` are supplied for a
///   [`ModuleKind::RemoteLlmServer`], injects `--rpc host1:port,host2:port` so `llama-server`
///   distributes model layers across combined VRAM/RAM of mesh workers.
#[must_use]
pub fn prepare_ai_module_launch(
    module: &ModuleInstance,
    rpc_endpoints: &[String],
) -> (String, BTreeMap<String, String>) {
    let mut command = module.command.clone();
    let mut env = module.env.clone();

    if module.gpu_acceleration && !env.contains_key("CUDA_VISIBLE_DEVICES") {
        env.insert("CUDA_VISIBLE_DEVICES".to_owned(), "0".to_owned());
    }

    if module.kind == ModuleKind::RemoteLlmServer
        && !rpc_endpoints.is_empty()
        && !command.contains("--rpc")
    {
        let joined = rpc_endpoints.join(",");
        command.push_str(" --rpc ");
        command.push_str(&joined);
    }

    (command, env)
}

#[cfg(test)]
mod tests {
    use rsnm_protocol::{ModuleCategory, ModuleStatus, NodeId};

    use super::*;

    #[test]
    fn injects_rpc_workers_and_cuda_env_for_distributed_llm() {
        let module = ModuleInstance {
            id: "mod-llm".to_owned(),
            name: "Llama Master".to_owned(),
            kind: ModuleKind::RemoteLlmServer,
            category: ModuleCategory::AiGpu,
            assigned_node_id: NodeId::new("node-1"),
            command: "llama-server --host 127.0.0.1 --port 11434 -ngl 99".to_owned(),
            working_dir: ".".to_owned(),
            required_toolchain: None,
            sdk_version: String::new(),
            isolated_cache: true,
            cpu_limit_pct: 100,
            ram_limit_mb: 0,
            requires_gpu: true,
            ports: Vec::new(),
            env: BTreeMap::new(),
            gpu_acceleration: true,
            mirror_screen: false,
            sync_workspace: false,
            status: ModuleStatus::Idle,
            warning: None,
        };

        let (cmd, env) = prepare_ai_module_launch(
            &module,
            &["127.0.0.1:50052".to_owned(), "127.0.0.1:50053".to_owned()],
        );
        assert!(cmd.ends_with("--rpc 127.0.0.1:50052,127.0.0.1:50053"));
        assert_eq!(env.get("CUDA_VISIBLE_DEVICES").map(String::as_str), Some("0"));
    }
}
