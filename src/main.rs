mod app;
mod icon;
mod mock;
mod pages;
mod store;
mod theme;
mod widgets;

use app::Rstar;
use cpui::Options;

fn main() -> Result<(), cpui::Error> {
    let state = Rstar::new();
    let (light, dark) = state.themes();
    let options = Options::new("Rstar")
        .app_id("com.rstar.client")
        .size(1140.0, 740.0)
        .min_size(940.0, 640.0)
        .centered()
        .decorations(false)
        .appearance(state.appearance)
        .icon(icon::app_icon())
        .themes(light, dark);
    cpui::run(options, state)
}
