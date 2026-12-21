//! App theme: accent presets and light/dark theme construction.

use cpui::{BaseColor, Color, Theme};

pub const ACCENTS: [(&str, u32); 6] = [
    ("靛蓝", 0x4f46e5),
    ("群青", 0x2563eb),
    ("紫罗兰", 0x7c3aed),
    ("翡翠", 0x059669),
    ("落日", 0xea580c),
    ("玫瑰", 0xe11d48),
];

pub const DEFAULT_ACCENT: usize = 0;

pub fn themes(accent: usize, compact: bool) -> (Theme, Theme) {
    let color = Color::hex(ACCENTS.get(accent).map_or(0x4f46e5, |a| a.1));
    let tune = |base: Theme| {
        let theme = base
            .with_base_color(BaseColor::Zinc)
            .with_accent(color)
            .with_radius(6.0);
        if compact { theme.compact() } else { theme }
    };
    (tune(Theme::light()), tune(Theme::dark()))
}

/// Solid chrome (title bar and sidebar) that layers against the content background.
pub fn sidebar_bg(t: &Theme) -> Color {
    if t.is_dark() {
        Color::hex(0x202024)
    } else {
        Color::hex(0xf2f2f3)
    }
}

/// Local theme for controls drawn on the chrome, so selected and hovered items stay legible.
pub fn chrome_theme(t: Theme) -> Theme {
    if t.is_dark() {
        Theme {
            muted: Color::hex(0x303036),
            surface: Color::hex(0x28282d),
            border: Color::hex(0x34343a),
            ..t
        }
    } else {
        Theme {
            muted: Color::hex(0xe4e4e8),
            surface: Color::hex(0xffffff),
            border: Color::hex(0xdfdfe3),
            ..t
        }
    }
}
