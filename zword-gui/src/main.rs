#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod engine;
mod graph;
mod gui_mcp;
mod navigation;
mod panes;
mod session;
mod worker;

use anyhow::{Context, Result, ensure};
use eframe::egui;
use std::{env, ffi::OsStr, path::PathBuf};

fn data_directory() -> Result<PathBuf> {
    if let Some(dir) = env::var_os("ZWORD_GUI_DATA_DIR") {
        let dir = PathBuf::from(dir);
        ensure!(dir.is_absolute(), "ZWORD_GUI_DATA_DIR must be absolute.");
        return Ok(dir);
    }
    let root = if cfg!(windows) {
        env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Application Support"))
    } else {
        env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
    };
    Ok(root
        .context("Could not determine the desktop data directory")?
        .join("Zword GUI"))
}

fn main() -> Result<()> {
    let mut arguments = env::args_os().skip(1);
    let first = arguments.next();
    let (file, samples) = if first.as_deref() == Some(OsStr::new("--mcp")) {
        let root = arguments
            .next()
            .context("--mcp requires a dedicated samples directory")?;
        (None, Some(PathBuf::from(root)))
    } else {
        (first.map(PathBuf::from), None)
    };
    ensure!(
        arguments.next().is_none(),
        "Usage: zword-gui [binary-path] | zword-gui --mcp <samples-directory>"
    );
    let data = data_directory()?;
    let saved = session::Session::load(&data, samples.as_deref())?;
    let layout = saved.layout;
    let native = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(layout.size())
            .with_maximized(layout.maximized && layout.position_px.is_none())
            .with_min_inner_size([820.0, 480.0]),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "Zword GUI",
        native,
        Box::new(move |cc| {
            if let Some(window) = cc.winit_window() {
                layout.restore_position(window);
            }
            Ok(Box::new(app::Workspace::new(
                &cc.egui_ctx,
                data,
                file,
                saved,
            )?))
        }),
    )
    .map_err(|error| anyhow::anyhow!("{error}"))
}
