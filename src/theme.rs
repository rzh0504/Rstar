//! Color schemes (adapted from Winc's built-in palettes) and light/dark theme construction.

use cpui::{Color, Theme};

pub struct Scheme {
    pub id: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
    pub dark: bool,
    /// Solid chrome behind the title bar and sidebar.
    pub frame: u32,
    /// Main content background.
    pub card: u32,
    /// Cards, inputs and popups.
    pub popup: u32,
    pub text: u32,
    pub text_muted: u32,
    /// Filled accent (primary buttons, switches, selection tints).
    pub accent: u32,
    /// Thin accents: chart lines, icons, rings.
    pub accent_line: u32,
    pub selection: u32,
    pub error: u32,
    pub warning: u32,
    /// Success / "added" green.
    pub added: u32,
}

pub const LIGHT_SCHEMES: [Scheme; 3] = [
    Scheme {
        id: "winc-day",
        name: "晴昼",
        desc: "略带灰的白底 · 冷调",
        dark: false,
        frame: 0xE9EBEF,
        card: 0xFBFBFC,
        popup: 0xFFFFFF,
        text: 0x24272E,
        text_muted: 0x5C6370,
        accent: 0x2B66D2,
        accent_line: 0x2B66D2,
        selection: 0xC9DCFA,
        error: 0xC2373A,
        warning: 0x9A6200,
        added: 0x16805F,
    },
    Scheme {
        id: "winc-paper",
        name: "宣纸",
        desc: "米白纸底 · 暖调",
        dark: false,
        frame: 0xEAE6DE,
        card: 0xF7F4EE,
        popup: 0xFCFAF6,
        text: 0x2A2824,
        text_muted: 0x5F5A52,
        accent: 0x2A62C8,
        accent_line: 0x2A62C8,
        selection: 0xD6E0EE,
        error: 0xBB3434,
        warning: 0x935C00,
        added: 0x157A5A,
    },
    Scheme {
        id: "sky",
        name: "晴空",
        desc: "纯白底 · 经典蓝",
        dark: false,
        frame: 0xEBECF0,
        card: 0xFFFFFF,
        popup: 0xFFFFFF,
        text: 0x1E1F22,
        text_muted: 0x6C707E,
        accent: 0x3574F0,
        accent_line: 0x3574F0,
        selection: 0xA6D2FF,
        error: 0xE55765,
        warning: 0xC27D04,
        added: 0x3E8F48,
    },
];

pub const DARK_SCHEMES: [Scheme; 3] = [
    Scheme {
        id: "winc-night",
        name: "夜航",
        desc: "蓝灰炭底 · 默认深色",
        dark: true,
        frame: 0x15171C,
        card: 0x1B1E24,
        popup: 0x23272E,
        text: 0xD4D8DF,
        text_muted: 0x959CA8,
        accent: 0x3D6FC4,
        accent_line: 0x78AEF2,
        selection: 0x2C4468,
        error: 0xF07F7F,
        warning: 0xE2BA6A,
        added: 0x5FBFA0,
    },
    Scheme {
        id: "winc-slate",
        name: "远山",
        desc: "柔和岩灰 · 低反差",
        dark: true,
        frame: 0x1E2127,
        card: 0x252930,
        popup: 0x2C3038,
        text: 0xCED3DB,
        text_muted: 0x99A0AC,
        accent: 0x4472C2,
        accent_line: 0x7DB2F2,
        selection: 0x35496B,
        error: 0xF08585,
        warning: 0xE2BD70,
        added: 0x66C2A5,
    },
    Scheme {
        id: "ink",
        name: "墨蓝",
        desc: "近黑蓝灰 · 高对比",
        dark: true,
        frame: 0x101114,
        card: 0x181A1E,
        popup: 0x212328,
        text: 0xDFE1E5,
        text_muted: 0x8C9098,
        accent: 0x3574F0,
        accent_line: 0x548AF7,
        selection: 0x214283,
        error: 0xF75464,
        warning: 0xF2C55C,
        added: 0x73BD79,
    },
];

const WHITE: Color = Color::hex(0xffffff);
const BLACK: Color = Color::hex(0x000000);
const DARK_INK: Color = Color::hex(0x1a1b1f);

fn luminance(c: Color) -> f32 {
    let lin = |x: f32| {
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
}

fn contrast(a: Color, b: Color) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

fn ink_on(bg: Color) -> Color {
    if contrast(WHITE, bg) >= contrast(DARK_INK, bg) {
        WHITE
    } else {
        DARK_INK
    }
}

fn shade(c: Color, dark: bool, toward: f32) -> Color {
    let target = if dark { WHITE } else { BLACK };
    c.mix(target, toward)
}

/// Builds the cpui theme for `scheme` with the light or dark base metrics.
pub fn cpui_theme(s: &Scheme, font_size: f32) -> Theme {
    let dark = s.dark;
    let card = Color::hex(s.card);
    let popup = Color::hex(s.popup);
    let text = Color::hex(s.text);
    let muted_fg = Color::hex(s.text_muted);
    let accent = Color::hex(s.accent);
    let accent_line = Color::hex(s.accent_line);
    let ink = if dark { WHITE } else { BLACK };
    let base = if dark { Theme::dark() } else { Theme::light() };

    let danger = Color::hex(s.error);
    let success = Color::hex(s.added);
    let warning = Color::hex(s.warning);

    let theme = Theme {
        background: card,
        foreground: text,
        surface: popup,
        muted: card.mix(ink, if dark { 0.075 } else { 0.06 }),
        muted_foreground: muted_fg,
        border: card.mix(ink, if dark { 0.08 } else { 0.10 }),
        border_strong: card.mix(ink, if dark { 0.16 } else { 0.18 }),
        secondary: popup.mix(ink, if dark { 0.11 } else { 0.07 }),
        secondary_foreground: text,
        switch_thumb_off: WHITE,
        danger,
        danger_hover: shade(danger, dark, 0.14),
        danger_active: shade(danger, dark, 0.28),
        danger_foreground: ink_on(danger),
        success,
        success_foreground: ink_on(success),
        warning,
        warning_foreground: ink_on(warning),
        selection: Color::hex(s.selection),
        shadow: BLACK.alpha(if dark { 0.45 } else { 0.14 }),
        scrim: BLACK.alpha(if dark { 0.5 } else { 0.26 }),
        tooltip: if dark { popup.mix(WHITE, 0.14) } else { text },
        tooltip_foreground: if dark { text } else { card },
        ..base
    };
    let mut theme = theme
        .with_accent(accent)
        .with_font_size(font_size)
        .with_radius(6.0);
    // Winc pairs every filled accent with white text; keep that even when black scores higher.
    theme.accent_foreground = WHITE;
    theme.ring = accent_line.alpha(if dark { 0.4 } else { 0.28 });
    theme.selection = Color::hex(s.selection);
    theme
}

/// Solid frame behind the top bar and around the sidebar and content islands.
pub fn chrome_bg(s: &Scheme) -> Color {
    Color::hex(s.frame)
}

/// Local theme for the sidebar so the current item picks up the scheme's accent tint,
/// like Winc's selected rows.
pub fn sidebar_theme(s: &Scheme, main: Theme) -> Theme {
    let card = Color::hex(s.card);
    let accent = Color::hex(s.accent);
    let mut theme = Theme {
        muted: card.mix(accent, if s.dark { 0.32 } else { 0.16 }),
        radius_sm: 8.0,
        ..main
    };
    theme.font_size = main.font_size + 1.0;
    theme.font_size_sm = main.font_size_sm + 1.0;
    theme.row_height = main.row_height + 6.0;
    theme
}

/// Local theme for menus, giving the panel a slightly larger corner radius than controls.
pub fn menu_theme(main: &Theme) -> Theme {
    Theme {
        radius: 8.0,
        radius_sm: 6.0,
        ..*main
    }
}
