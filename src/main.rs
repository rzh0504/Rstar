#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod code_editor;
mod code_format;
mod core;
mod downloads;
mod group_icons;
mod icon;
mod instance;
mod logfile;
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
use cpui::{FontSet, FontSpec, FontStack, Options};

const FLAG_FONT: &[u8] = include_bytes!("../assets/TwemojiCountryFlags.ttf");

fn main() -> Result<(), cpui::Error> {
    let Some(_instance) = instance::acquire() else {
        return Ok(());
    };
    sysproxy::install_panic_hook();
    let mut state = Rstar::new();
    state.start_core();
    let show = !(cfg!(windows) && state.settings.start_minimized)
        || std::env::args().any(|arg| arg == "--show");
    let (light, dark) = state.themes();
    let mut fonts = FontSet::default();
    if let Some(spec) = app::font_spec(&state.settings.ui_font) {
        fonts.ui.push(spec);
    }
    let _ = fonts.add(FontStack::proportional(vec![FontSpec::Bytes(FLAG_FONT)]));
    let options = Options::new("Rstar")
        .app_id("com.rstar.client")
        .size(1140.0, 740.0)
        .min_size(940.0, 640.0)
        .centered()
        .decorations(false)
        .visible(show)
        .appearance(state.appearance)
        .icon(icon::APP_ICON.clone())
        .themes(light, dark)
        .fonts(fonts);
    cpui::run(options, state)
}
