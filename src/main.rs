#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod daemon;
mod hidpp;
mod icon;
mod input;
mod integrations;
mod lua_engine;
mod macros;
mod ui;
mod watcher;

use config::AppConfig;
use daemon::start_daemon;
use ui::HeroTuneApp;

fn main() -> eframe::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    if std::env::args().any(|a| a == "--probe") {
        hidpp::probe::run_probe();
        return Ok(());
    }
    if std::env::args().any(|a| a == "--verify-flash") {
        hidpp::probe::run_verify_flash();
        return Ok(());
    }

    let start_minimized = std::env::args().any(|a| a == "--tray" || a == "--minimized");
    let config_path = AppConfig::default_config_path();
    let daemon = start_daemon(config_path);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("HeroTune — Logitech G703 LIGHTSPEED (HERO)")
            .with_icon(icon::window_icon())
            .with_inner_size([1120.0, 740.0])
            .with_min_inner_size([920.0, 620.0]),
        ..Default::default()
    };

    let res = eframe::run_native(
        "HeroTune",
        options,
        Box::new(move |cc| Ok(Box::new(HeroTuneApp::new(cc, daemon, start_minimized)))),
    );
    if res.is_ok() {
        std::process::exit(0);
    }
    res
}
