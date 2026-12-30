//! Native pure-Rust `eframe`/`egui` workbench library for Resource Share Node Mesh (R.S.N.M).
//!
//! Shared across Linux, Windows, and Android (`NativeActivity`).

#![forbid(unsafe_code)]

pub mod app;
pub mod controller;
pub mod icons;
pub mod state;
pub mod storage;
pub mod theme;
pub mod ui;
#[cfg(test)]
mod ui_test_matrix;

use anyhow::{Context, Result};
use tracing_subscriber::EnvFilter;

/// Launches the native desktop GUI (`Linux` X11/Wayland and `Windows` MSVC).
pub fn run_desktop() -> Result<()> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .try_init();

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

/// Launches the native Android GUI + embedded mesh agent inside an Android `NativeActivity`.
#[cfg(target_os = "android")]
pub fn run_android(android_app: android_activity::AndroidApp) -> Result<()> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::new("info"))
        .with_ansi(false)
        .try_init();

    let data_dir = android_app
        .internal_data_path()
        .unwrap_or_else(|| std::env::temp_dir().join("rsnm"))
        .join("rsnm");
    std::fs::create_dir_all(&data_dir).context("failed to create Android app data dir")?;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("rsnm-android-tokio")
        .build()
        .context("failed to build Tokio runtime on Android")?;

    let controller = controller::spawn_mesh_controller_at(runtime.handle(), data_dir.clone())?;

    let native_options = eframe::NativeOptions {
        android_app: Some(android_app),
        ..Default::default()
    };

    eframe::run_native(
        "R.S.N.M",
        native_options,
        Box::new(move |cc| {
            Ok(Box::new(app::RsnmApp::new_with_data_dir(
                cc,
                controller,
                data_dir,
            )))
        }),
    )
    .map_err(|err| anyhow::anyhow!("eframe Android runtime error: {err}"))?;

    drop(runtime);
    Ok(())
}
