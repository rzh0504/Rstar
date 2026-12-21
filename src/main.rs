#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod code_editor;
mod core;
mod icon;
mod instance;
mod model;
mod pages;
mod store;
mod sysproxy;
mod theme;
mod tray;
mod update;
mod widgets;
mod winutil;

use app::Rstar;
use cpui::Options;

fn main() -> Result<(), cpui::Error> {
    let Some(_instance) = instance::acquire() else {
        return Ok(());
    };
    let mut state = Rstar::new();
    state.start_core();
    let show = !(cfg!(windows) && state.settings.start_minimized);
    let (light, dark) = state.themes();
    let mut options = Options::new("Rstar")
        .app_id("com.rstar.client")
        .size(1140.0, 740.0)
        .min_size(940.0, 640.0)
        .centered()
        .decorations(false)
        .visible(show)
        .appearance(state.appearance)
        .icon(icon::app_icon())
        .themes(light, dark);
    if let Some(spec) = app::font_spec(&state.settings.ui_font) {
        options = options.font(spec);
    }
    cpui::run(options, state)
}
