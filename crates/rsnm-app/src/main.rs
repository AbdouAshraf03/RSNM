//! Native pure-Rust `eframe`/`egui` desktop entrypoint for Resource Share Node Mesh (R.S.N.M).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

mod app;
mod controller;
mod icons;
mod state;
mod storage;
mod theme;
mod ui;
#[cfg(test)]
mod ui_test_matrix;

use anyhow::{Context, Result};
use tracing_subscriber::EnvFilter;

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("rsnm-tokio")
        .build()
        .context("failed to build Tokio async runtime")?;

    let controller = controller::spawn_mesh_controller(runtime.handle())?;

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Resource Share Node Mesh (R.S.N.M)")
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([1120.0, 700.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Resource Share Node Mesh (R.S.N.M)",
        native_options,
        Box::new(move |cc| Ok(Box::new(app::RsnmApp::new(cc, controller)))),
    )
    .map_err(|err| anyhow::anyhow!("eframe desktop runtime error: {err}"))?;

    drop(runtime);
    Ok(())
}
