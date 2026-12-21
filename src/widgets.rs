//! Reusable custom widgets and small drawing helpers built on `ui.canvas`.

use cpui::{
    Color, ColorStop, Container, CursorIcon, FillRule, Font, FontWeight, GradientShape, IconName,
    Painter, Path, Rect, Response, Sizing, StrokeStyle, Style, Theme, Ui, Widget,
};

use crate::mock::fmt_speed;

/// Background of the persistent chrome (title bar and sidebar).
pub fn sidebar_bg(t: &Theme) -> Color {
    crate::theme::sidebar_bg(t)
}

/// A flat card: surface, hairline border, no drop shadow.
pub trait CardExt<'a> {
    fn card_flat(&mut self) -> Container<'_, 'a>;
}

impl<'a> CardExt<'a> for Ui<'a> {
    fn card_flat(&mut self) -> Container<'_, 'a> {
        let t = self.theme();
        self.container(
            Style::column()
                .w_fill()
                .p(t.spacing * 2.0)
                .gap(t.spacing * 1.5)
                .bg(t.surface)
                .border(1.0, t.border)
                .rounded(t.radius_lg),
        )
    }
}

pub fn delay_color(t: &Theme, delay: Option<u32>) -> Color {
    match delay {
        None => t.danger,
        Some(d) if d <= 120 => t.success,
        Some(d) if d <= 250 => t.warning,
        Some(_) => t.danger,
    }
}

pub fn status_dot(ui: &mut Ui<'_>, color: Color, size: f32) -> Response {
    ui.canvas(size, size).paint(|p| {
        p.rounded(Rect::new(0.0, 0.0, size, size), size / 2.0, color);
    })
}

pub fn page_header(
    ui: &mut Ui<'_>,
    title: &str,
    subtitle: &str,
    actions: impl FnOnce(&mut Ui<'_>),
) {
    ui.row()
        .w_fill()
        .items_center()
        .justify_between()
        .gap(16)
        .children(|ui| {
            ui.column().gap(3).children(|ui| {
                ui.heading(title);
                ui.text(subtitle).text_sm().muted();
            });
            ui.row().gap(8).items_center().children(actions);
        });
}

/// A label on the left and a control on the right, for settings pages.
pub fn setting_row(
    ui: &mut Ui<'_>,
    title: &str,
    description: &str,
    control: impl FnOnce(&mut Ui<'_>),
) {
    ui.row()
        .w_fill()
        .gap(16)
        .items_center()
        .justify_between()
        .children(|ui| {
            ui.column().gap(2).children(|ui| {
                ui.text(title);
                ui.text(description).text_sm().muted();
            });
            ui.row().gap(8).items_center().children(control);
        });
}

const SWATCH: f32 = 26.0;

/// A round color button that grows on hover and is ringed when selected.
pub struct Swatch {
    pub color: Color,
    pub selected: bool,
}

impl Widget for Swatch {
    fn show(self, ui: &mut Ui<'_>) -> Response {
        let response = ui.canvas(SWATCH, SWATCH).paint(|p| {
            let state = p.response();
            let inset = match (state.pressed(), state.hovered()) {
                (true, _) => 5.5,
                (false, true) => 3.0,
                (false, false) => 4.5,
            };
            let side = SWATCH - 2.0 * inset;
            p.rounded(Rect::new(inset, inset, side, side), side / 2.0, self.color);
            if self.selected {
                let ring = p.theme().foreground;
                let center = (SWATCH / 2.0, SWATCH / 2.0);
                p.circle(center, SWATCH / 2.0 - 0.75, 1.5, ring);
            }
        });
        if response.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        response
    }
}

fn star_path(cx: f32, cy: f32, r: f32) -> Path {
    let k = r * 0.17;
    let mut path = Path::new();
    path.move_to(cx, cy - r);
    path.quad_to(cx + k, cy - k, cx + r, cy);
    path.quad_to(cx + k, cy + k, cx, cy + r);
    path.quad_to(cx - k, cy + k, cx - r, cy);
    path.quad_to(cx - k, cy - k, cx, cy - r);
    path.close();
    path
}

/// The Rstar mark: an indigo tile with a white sparkle.
pub struct BrandMark {
    pub size: f32,
}

impl Widget for BrandMark {
    fn show(self, ui: &mut Ui<'_>) -> Response {
        ui.canvas(self.size, self.size).paint(|p| {
            let s = self.size;
            let stops = [
                ColorStop::new(Color::hex(0x6a6cf7), 0.0),
                ColorStop::new(Color::hex(0x4036cc), 1.0),
            ];
            p.fill_gradient(
                Rect::new(0.0, 0.0, s, s),
                s * 0.27,
                GradientShape::Linear(155.0),
                &stops,
            );
            p.fill_path(&star_path(s * 0.5, s * 0.48, s * 0.30), FillRule::NonZero, Color::hex(0xffffff));
            p.fill_path(
                &star_path(s * 0.74, s * 0.72, s * 0.115),
                FillRule::NonZero,
                Color::hex(0xffffff).alpha(0.95),
            );
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Caption {
    Minimize,
    Maximize,
    Close,
}

/// A Windows 11 style caption button for the custom title bar.
pub struct CaptionButton {
    pub kind: Caption,
    pub maximized: bool,
    pub focused: bool,
}

impl CaptionButton {
    pub fn new(kind: Caption, maximized: bool, focused: bool) -> Self {
        CaptionButton {
            kind,
            maximized,
            focused,
        }
    }
}

impl Widget for CaptionButton {
    fn show(self, ui: &mut Ui<'_>) -> Response {
        let (w, h) = (44.0, 40.0);
        let r = ui.canvas(w, h).paint(|p| {
            let resp = p.response();
            let t = *p.theme();
            let hovered = resp.hovered();
            let pressed = resp.pressed();
            let close = self.kind == Caption::Close;
            let rect = Rect::new(3.0, 5.0, w - 6.0, h - 10.0);
            if hovered {
                let bg = if close {
                    if pressed { Color::hex(0xa0231a) } else { Color::hex(0xc42b1c) }
                } else if pressed {
                    t.border
                } else {
                    t.muted
                };
                p.rounded(rect, 6.0, bg);
            }
            let fg = if hovered && close {
                Color::hex(0xffffff)
            } else if self.focused {
                t.foreground
            } else {
                t.muted_foreground
            };
            let icon = match self.kind {
                Caption::Minimize => IconName::Minus,
                Caption::Maximize if self.maximized => IconName::WindowRestore,
                Caption::Maximize => IconName::WindowMaximize,
                Caption::Close => IconName::Close,
            };
            let size = 14.0;
            p.icon(
                icon,
                Rect::new((w - size) / 2.0, (h - size) / 2.0, size, size),
                fg,
            );
        });
        if r.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        r
    }
}

fn truncate(p: &Painter<'_>, font: Font, text: &str, max_w: f32) -> String {
    if p.measure(font, text) <= max_w {
        return text.to_string();
    }
    let ellipsis = p.measure(font, "…");
    let mut out = String::new();
    for ch in text.chars() {
        let mut trial = out.clone();
        trial.push(ch);
        if p.measure(font, &trial) + ellipsis > max_w {
            break;
        }
        out = trial;
    }
    out.push('…');
    out
}

/// A selectable proxy node tile shown inside a proxy group card.
pub struct NodeTile<'a> {
    pub name: &'a str,
    pub proto: &'a str,
    pub delay: Option<u32>,
    pub selected: bool,
    pub testing: bool,
}

impl Widget for NodeTile<'_> {
    fn show(self, ui: &mut Ui<'_>) -> Response {
        let r = ui.canvas(Sizing::FILL, 48.0).paint(|p| {
            let resp = p.response();
            let t = *p.theme();
            let (w, h) = p.size();
            if w <= 1.0 {
                return;
            }
            let hovered = resp.hovered();
            let radius = t.radius + 2.0;
            let border = if self.selected {
                t.accent.alpha(0.62)
            } else if hovered {
                t.border_strong
            } else {
                t.border
            };
            let fill = if self.selected {
                t.accent.mix(t.surface, if t.is_dark() { 0.80 } else { 0.90 })
            } else if hovered {
                t.muted
            } else {
                t.surface
            };
            p.rounded(Rect::new(0.0, 0.0, w, h), radius, border);
            p.rounded(
                Rect::new(1.0, 1.0, (w - 2.0).max(0.0), (h - 2.0).max(0.0)),
                radius - 1.0,
                fill,
            );

            let c = (22.0, h / 2.0);
            if self.selected {
                p.rounded(Rect::new(c.0 - 8.0, c.1 - 8.0, 16.0, 16.0), 8.0, t.accent);
                p.icon(
                    IconName::Check,
                    Rect::new(c.0 - 5.0, c.1 - 5.0, 10.0, 10.0),
                    t.accent_foreground,
                );
            } else {
                p.circle(c, 7.0, 1.5, if hovered { t.border_strong } else { t.border });
            }

            let scale = p.theme().text_scale;
            let name_font = Font::ui(13.0 * scale).weight(FontWeight(560));
            let proto_font = Font::ui(11.0 * scale);
            let delay_font = Font::ui(12.0 * scale)
                .weight(FontWeight(560))
                .tabular_nums();

            let room = (w - 42.0 - 12.0 - 72.0).max(40.0);
            let name = truncate(p, name_font, self.name, room);
            p.text(name_font, (42.0, h / 2.0 - 8.0 * scale - 1.0), name, t.foreground);
            p.text(proto_font, (42.0, h / 2.0 + 5.0 * scale), self.proto, t.muted_foreground);

            let (label, color) = if self.testing {
                ("测速中…".to_string(), t.muted_foreground)
            } else {
                match self.delay {
                    Some(d) => (format!("{d} ms"), delay_color(&t, Some(d))),
                    None => ("超时".to_string(), t.danger),
                }
            };
            let tw = p.measure(delay_font, &label);
            p.text(
                delay_font,
                (w - 12.0 - tw, h / 2.0 - 8.5 * scale),
                label,
                color,
            );
        });
        if r.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        r
    }
}

fn curve_path(points: &[(f32, f32)]) -> Option<Path> {
    if points.len() < 2 {
        return None;
    }
    let mut path = Path::new();
    path.move_to(points[0].0, points[0].1);
    for i in 1..points.len() - 1 {
        let (cx, cy) = points[i];
        let (nx, ny) = points[i + 1];
        path.quad_to(cx, cy, (cx + nx) * 0.5, (cy + ny) * 0.5);
    }
    let last = points[points.len() - 1];
    path.line_to(last.0, last.1);
    Some(path)
}

#[allow(clippy::too_many_arguments)]
fn draw_series(
    p: &mut Painter<'_>,
    pts: &[(f32, f32)],
    color: Color,
    area_x: f32,
    area_y: f32,
    area_w: f32,
    area_h: f32,
    line_w: f32,
) {
    let Some(curve) = curve_path(pts) else {
        return;
    };
    let mut area = curve.clone();
    let first = pts[0];
    let last = pts[pts.len() - 1];
    area.line_to(last.0, area_y + area_h);
    area.line_to(first.0, area_y + area_h);
    area.close();
    let stops = [
        ColorStop::new(color.alpha(0.22), 0.0),
        ColorStop::new(color.alpha(0.0), 1.0),
    ];
    p.fill_path_gradient(
        &area,
        FillRule::NonZero,
        GradientShape::Linear(180.0),
        &stops,
        Rect::new(area_x, area_y, area_w, area_h),
    );
    p.stroke_path(&curve, StrokeStyle::new(line_w), color);
}

/// Real-time download/upload chart. Speeds are in KB/s.
pub fn traffic_chart(ui: &mut Ui<'_>, down: &[f32], up: &[f32]) {
    ui.canvas(Sizing::FILL, 176.0).paint(|p| {
        let (w, h) = p.size();
        let t = *p.theme();
        if w <= 1.0 || h <= 1.0 {
            return;
        }
        let pad_t = 16.0;
        let pad_b = 20.0;
        let cw = w;
        let ch = (h - pad_t - pad_b).max(1.0);

        for i in 0..=3 {
            let y = pad_t + ch * i as f32 / 3.0;
            p.line((0.0, y), (cw, y), 1.0, t.border.alpha(0.75));
        }

        let max_down = down.iter().copied().fold(0.0f32, f32::max);
        let max_up = up.iter().copied().fold(0.0f32, f32::max);
        let top = (max_down.max(max_up) * 1.18).max(64.0);

        let to_points = |samples: &[f32]| -> Vec<(f32, f32)> {
            let n = samples.len();
            if n < 2 {
                return Vec::new();
            }
            samples
                .iter()
                .enumerate()
                .map(|(i, &v)| {
                    let x = i as f32 / (n - 1) as f32 * cw;
                    let y = pad_t + ch * (1.0 - (v / top).clamp(0.0, 1.0));
                    (x, y)
                })
                .collect()
        };

        let down_pts = to_points(down);
        let up_pts = to_points(up);
        draw_series(p, &down_pts, t.accent, 0.0, pad_t, cw, ch, 2.0);
        draw_series(p, &up_pts, t.success, 0.0, pad_t, cw, ch, 1.75);

        let font = Font::ui(p.theme().text_size(11.0));
        let peak = fmt_speed(top);
        let pw = p.measure(font, &peak);
        p.text(font, (cw - pw, 0.0), peak, t.muted_foreground);
        p.text(font, (0.0, h - 14.0), "60 秒前", t.muted_foreground);
        let now_w = p.measure(font, "现在");
        p.text(font, (cw - now_w, h - 14.0), "现在", t.muted_foreground);
    });
}
