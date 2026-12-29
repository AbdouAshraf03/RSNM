//! Standalone zero-setup single-binary R.S.N.M headless node agent.

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::Result;
use clap::Parser;
use rsnm_node::{DEFAULT_PAIRING_TOKEN, DEFAULT_QUIC_PORT, NodeAgent, NodeConfig, NodePaths};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "rsnm-node",
    version,
    about = "Resource Share Node Mesh (R.S.N.M) — standalone zero-setup headless mesh agent"
)]
struct Cli {
    /// Human-readable node name advertised on the mesh.
    #[arg(long)]
    name: Option<String>,

    /// UDP bind address for the encrypted QUIC mesh listener.
    #[arg(long, default_value_t = SocketAddr::from(([0, 0, 0, 0], DEFAULT_QUIC_PORT)))]
    bind: SocketAddr,

    /// Optional port override (binds `0.0.0.0:<port>`).
    #[arg(long)]
    port: Option<u16>,

    /// Pairing token required for peers to authenticate with this node.
    #[arg(long, env = "RSNM_TOKEN", default_value = DEFAULT_PAIRING_TOKEN)]
    token: String,

    /// Custom `~/.rsnm` storage directory.
    #[arg(long)]
    data_dir: Option<PathBuf>,

    /// Disable automatic mDNS LAN advertisement/discovery.
    #[arg(long)]
    no_mdns: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    let bind_addr = cli
        .port
        .map_or(cli.bind, |p| SocketAddr::from(([0, 0, 0, 0], p)));
    let paths = match cli.data_dir {
        Some(dir) => NodePaths::from_root(dir)?,
        None => NodePaths::default_home()?,
    };
    let display_name = cli.name.unwrap_or_else(|| {
        sysinfo::System::host_name().unwrap_or_else(|| "rsnm-node".to_owned())
    });

    let config = NodeConfig {
        display_name,
        bind_addr,
        pairing_token: cli.token,
        paths,
        enable_mdns: !cli.no_mdns,
    };

    let agent = NodeAgent::start(config)?;
    let tel = agent.telemetry_receiver().borrow().clone();
    let gpu_desc = tel
        .gpu
        .as_ref()
        .map_or_else(|| "No Dedicated GPU".to_owned(), |g| format!("{} ({} MiB)", g.name, g.vram_total_mb));

    tracing::info!(
        node_id = %agent.node_id(),
        name = %agent.display_name(),
        bind = %agent.local_addr(),
        os = %tel.os_version,
        cpu_cores = tel.cpu_cores,
        ram_mb = tel.ram_total_mb,
        gpu = %gpu_desc,
        storage = %agent.paths().root().display(),
        "R.S.N.M headless node agent online (press Ctrl+C to stop)"
    );

    tokio::signal::ctrl_c().await?;
    tracing::info!("Shutting down R.S.N.M node agent and cleaning up process trees...");
    agent.shutdown().await;
    Ok(())
}
