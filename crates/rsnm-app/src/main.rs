//! Native pure-Rust `eframe`/`egui` desktop entrypoint for Resource Share Node Mesh (R.S.N.M).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

fn main() -> anyhow::Result<()> {
    rsnm_app::run_desktop()
}
