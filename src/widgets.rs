//! Reusable custom widgets and small drawing helpers built on `ui.canvas`.

use cpui::{
    Color, ColorStop, CursorIcon, FillRule, Font, FontWeight, GradientShape, IconName, Painter,
    Path, Rect, Response, Sizing, StrokeStyle, Style, Theme, Ui, Widget,
};

use crate::model::{Delay, HISTORY, fmt_speed};

/// Tinted, borderless block fill used for cards and groups.
pub fn soft_bg(t: &Theme) -> Color {
    group_colors(t).0
}

/// A flat card: borderless tinted block (an optional 1px `border` for highlighted cards).
pub fn card_flat(ui: &mut Ui<'_>, border: Option<Color>, content: impl FnOnce(&mut Ui<'_>)) {
    let t = ui.theme();
    let mut style = Style::column()
        .w_fill()
        .p(t.spacing * 2.0)
        .gap(t.spacing * 1.5)
        .bg(soft_bg(&t))
        .rounded(t.radius_lg + 2.0);
    if let Some(color) = border {
        style = style.border(1.0, color);
    }
    ui.container(style).children(content);
}

pub fn delay_color(t: &Theme, delay: Delay) -> Color {
    match delay {
        Delay::Untested => t.muted_foreground,
        Delay::Timeout => t.danger,
        Delay::Ms(d) if d <= 120 => t.success,
        Delay::Ms(d) if d <= 250 => t.warning,
        Delay::Ms(_) => t.danger,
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

/// Colors of a settings group: the tinted group fill, the rounded row hover fill, and the
/// hairline between rows (all derived like Winc's group_bg / hover / separator tokens).
fn group_colors(t: &Theme) -> (Color, Color, Color) {
    let dark = t.is_dark();
    let ink = if dark {
        Color::hex(0xffffff)
    } else {
        Color::hex(0x000000)
    };
    (
        t.background.mix(ink, if dark { 0.045 } else { 0.035 }),
        ink.alpha(if dark { 0.055 } else { 0.05 }),
        ink.alpha(if dark { 0.075 } else { 0.08 }),
    )
}

/// Padding between a settings group's fill and its rows.
const GROUP_PAD: f32 = 4.0;
/// The settings group's corner radius beyond `theme.radius_lg`.
const GROUP_RADIUS_BONUS: f32 = 2.0;

/// A settings group: a muted title above a borderless rounded fill that lists its rows.
pub fn settings_group(ui: &mut Ui<'_>, title: &str, rows: impl FnOnce(&mut Ui<'_>)) {
    let t = ui.theme();
    let (bg, _, _) = group_colors(&t);
    ui.column().w_fill().gap(8.0).children(|ui| {
        ui.text(title).text_sm().muted().font_medium();
        let group = Style::column()
            .w_fill()
            .p(GROUP_PAD)
            .bg(bg)
            .rounded(t.radius_lg + GROUP_RADIUS_BONUS);
        ui.container(group).children(rows);
    });
}

/// A hairline between the rows of a settings group.
pub fn row_divider(ui: &mut Ui<'_>) {
    let t = ui.theme();
    let (_, _, sep) = group_colors(&t);
    ui.row().w_fill().px(12.0).children(|ui| {
        ui.container(Style::row().w_fill().h(1.0).bg(sep));
    });
}

/// A row of a settings group: the title (with an info icon carrying `tip` as a tooltip, and a
/// "恢复默认" link when `modified`) and `control` on the right. Hovering fills a rounded row.
/// Returns true when reset was clicked.
pub fn setting_row(
    ui: &mut Ui<'_>,
    title: &str,
    tip: Option<&str>,
    modified: bool,
    control: impl FnOnce(&mut Ui<'_>),
) -> bool {
    let t = ui.theme();
    let (_, hover, _) = group_colors(&t);
    let row = Style::row()
        .w_fill()
        .gap(16.0)
        .px(12.0)
        .py(10.0)
        .items_center()
        .justify_between()
        .rounded(t.radius_lg + GROUP_RADIUS_BONUS - GROUP_PAD);
    let mut reset = false;
    ui.container(row).hover(|s| s.bg(hover)).children(|ui| {
        ui.row().gap(6.0).items_center().children(|ui| {
            ui.text(title);
            if modified && ui.button("恢复默认").link().small().clicked() {
                reset = true;
            }
            if let Some(tip) = tip {
                ui.icon(IconName::Info)
                    .size(14.0)
                    .text_color(t.muted_foreground)
                    .tooltip(tip);
            }
        });
        ui.row().gap(8.0).items_center().children(control);
    });
    reset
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
                    t.foreground.alpha(if t.is_dark() { 0.16 } else { 0.12 })
                } else {
                    t.foreground.alpha(if t.is_dark() { 0.10 } else { 0.08 })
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
    let budget = max_w - ellipsis;
    let count = text.chars().count();
    let mut lo = 0usize;
    let mut hi = count;
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let end = char_boundary(text, mid);
        if p.measure(font, &text[..end]) <= budget {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let end = char_boundary(text, lo);
    let mut out = String::with_capacity(end + 3);
    out.push_str(&text[..end]);
    out.push('…');
    out
}

fn char_boundary(text: &str, chars: usize) -> usize {
    text.char_indices().nth(chars).map_or(text.len(), |(i, _)| i)
}

/// A selectable proxy node tile shown inside a proxy group card.
pub struct NodeTile<'a> {
    pub name: &'a str,
    pub proto: &'a str,
    pub delay: Delay,
    pub selected: bool,
    pub testing: bool,
    pub selectable: bool,
}

impl Widget for NodeTile<'_> {
    fn show(self, ui: &mut Ui<'_>) -> Response {
        let r = ui.canvas(Sizing::FILL, 44.0).paint(|p| {
            let resp = p.response();
            let t = *p.theme();
            let (w, h) = p.size();
            if w <= 1.0 || h <= 1.0 {
                return;
            }
            let hovered = resp.hovered() && self.selectable;
            let radius = t.radius + 2.0;
            // Borderless tile: only the hovered or selected tile gets a rounded fill.
            if self.selected {
                let fill = soft_bg(&t).mix(t.accent, if t.is_dark() { 0.30 } else { 0.14 });
                p.rounded(Rect::new(0.0, 0.0, w, h), radius, fill);
            } else if hovered {
                let ink = if t.is_dark() {
                    Color::hex(0xffffff)
                } else {
                    Color::hex(0x000000)
                };
                p.rounded(
                    Rect::new(0.0, 0.0, w, h),
                    radius,
                    ink.alpha(if t.is_dark() { 0.055 } else { 0.05 }),
                );
            }

            let c = (21.0, h / 2.0);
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

            let scale = p.theme().text_scale * (p.theme().font_size / 14.0);
            let name_font = Font::ui(13.0 * scale).weight(FontWeight(560));
            let proto_font = Font::ui(11.0 * scale);
            let delay_font = Font::ui(12.0 * scale)
                .weight(FontWeight(560))
                .tabular_nums();

            let (label, color) = if self.testing {
                ("测速中…".to_string(), t.muted_foreground)
            } else {
                (self.delay.label(), delay_color(&t, self.delay))
            };
            let tw = p.measure(delay_font, &label);
            let delay_x = w - 12.0 - tw;
            p.text(delay_font, (delay_x, h / 2.0 - 8.0 * scale), label, color);

            // One line: [radio] name protocol ........... delay. The protocol drops out when the
            // tile is too narrow to show it beside the name.
            let name_x = 41.0;
            let right = delay_x - 10.0 * scale;
            let proto_w = p.measure(proto_font, self.proto);
            let gap = 7.0 * scale;
            let show_proto = right - name_x - gap - proto_w >= 64.0 * scale;
            let name_room = if show_proto {
                right - name_x - gap - proto_w
            } else {
                right - name_x
            }
            .max(24.0);
            let name = truncate(p, name_font, self.name, name_room);
            let name_w = p.measure(name_font, &name);
            p.text(name_font, (name_x, h / 2.0 - 8.5 * scale), name, t.foreground);
            if show_proto {
                p.text(
                    proto_font,
                    (name_x + name_w + gap, h / 2.0 - 7.0 * scale),
                    self.proto,
                    t.muted_foreground,
                );
            }
        });
        if self.selectable && r.hovered() {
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

/// Real-time download/upload chart. Speeds are in KB/s; `accent_line` draws the download series
/// while the upload series uses the theme's warning color.
pub fn traffic_chart(ui: &mut Ui<'_>, down: &[f32], up: &[f32], accent_line: Color) {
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
        draw_series(p, &down_pts, accent_line, 0.0, pad_t, cw, ch, 2.0);
        draw_series(p, &up_pts, t.warning, 0.0, pad_t, cw, ch, 1.75);

        let font = Font::ui(p.theme().text_size(11.0 * p.theme().font_size / 14.0));
        let peak = fmt_speed(top);
        let pw = p.measure(font, &peak);
        p.text(font, (cw - pw, 0.0), peak, t.muted_foreground);
        p.text(
            font,
            (0.0, h - 14.0),
            format!("{HISTORY} 秒前"),
            t.muted_foreground,
        );
        let now_w = p.measure(font, "现在");
        p.text(font, (cw - now_w, h - 14.0), "现在", t.muted_foreground);
    });
}

const TILE_W: f32 = 128.0;
const TILE_H: f32 = 96.0;

/// A color scheme tile: a miniature Rstar window drawn in the scheme's own palette, name below.
pub struct SchemeTile {
    pub scheme: &'static crate::theme::Scheme,
    pub selected: bool,
    /// Accent line color of the scheme currently in effect, for the selection ring.
    pub accent: Color,
}

impl Widget for SchemeTile {
    fn show(self, ui: &mut Ui<'_>) -> Response {
        let s = self.scheme;
        let r = ui.canvas(TILE_W, TILE_H).paint(|p| {
            let resp = p.response();
            let t = *p.theme();
            let hovered = resp.hovered();
            let thumb = Rect::new(4.0, 4.0, TILE_W - 8.0, 64.0);
            let radius = 7.0;

            if self.selected || hovered {
                let ring = if self.selected {
                    self.accent
                } else {
                    t.foreground.alpha(0.28)
                };
                p.rounded(thumb.inset(-3.0, -3.0), radius + 3.0, ring);
                p.rounded(thumb.inset(-1.0, -1.0), radius + 1.0, t.background);
            }

            let frame = Color::hex(s.frame);
            let card = Color::hex(s.card);
            let text = Color::hex(s.text);
            let muted = Color::hex(s.text_muted);
            let accent = Color::hex(s.accent_line);
            let warning = Color::hex(s.warning);
            let ink = if s.dark { Color::hex(0xffffff) } else { Color::hex(0x000000) };
            let selected_row = card.mix(Color::hex(s.accent), if s.dark { 0.34 } else { 0.16 });

            p.rounded(thumb, radius, frame);

            let (x, y, w, h) = (thumb.x, thumb.y, thumb.w, thumb.h);
            for i in 0..3 {
                let d = 2.2;
                p.rounded(
                    Rect::new(x + 6.0 + i as f32 * 4.2, y + 5.0, d, d),
                    d / 2.0,
                    ink.alpha(0.35),
                );
            }

            let side = Rect::new(x + 5.0, y + 13.0, 28.0, h - 18.0);
            p.rounded(side, 3.0, card);
            let row = |p: &mut Painter<'_>, ry: f32, rw: f32, c: Color| {
                p.rounded(Rect::new(side.x + 4.0, ry, rw, 2.4), 1.2, c);
            };
            row(p, side.y + 5.0, 16.0, muted.alpha(0.75));
            row(p, side.y + 11.0, 12.0, muted.alpha(0.75));
            p.rounded(
                Rect::new(side.x + 2.5, side.y + 16.5, side.w - 5.0, 7.0),
                2.0,
                selected_row,
            );
            row(p, side.y + 19.5, 15.0, text.alpha(0.9));
            row(p, side.y + 28.0, 17.0, muted.alpha(0.6));
            row(p, side.y + 34.0, 11.0, muted.alpha(0.6));

            let main = Rect::new(
                side.right() + 4.0,
                y + 13.0,
                x + w - 5.0 - (side.right() + 4.0),
                h - 18.0,
            );
            p.rounded(main, 3.0, card);
            let chart_x = main.x + 4.0;
            let chart_w = (main.w - 8.0).max(1.0);
            p.rounded(Rect::new(chart_x, main.y + 4.5, 16.0, 2.4), 1.2, accent);
            p.rounded(
                Rect::new(chart_x + chart_w - 12.0, main.y + 4.5, 12.0, 2.4),
                1.2,
                muted.alpha(0.5),
            );

            let base_y = main.y + main.h - 8.5;
            let pts_a: [(f32, f32); 6] = [
                (chart_x, base_y - 3.0),
                (chart_x + chart_w * 0.2, base_y - 7.0),
                (chart_x + chart_w * 0.4, base_y - 4.0),
                (chart_x + chart_w * 0.6, base_y - 10.0),
                (chart_x + chart_w * 0.8, base_y - 6.0),
                (chart_x + chart_w, base_y - 12.0),
            ];
            for pair in pts_a.windows(2) {
                p.line(pair[0], pair[1], 1.6, accent);
            }
            let pts_b: [(f32, f32); 5] = [
                (chart_x, base_y + 3.0),
                (chart_x + chart_w * 0.25, base_y + 1.5),
                (chart_x + chart_w * 0.5, base_y + 4.0),
                (chart_x + chart_w * 0.75, base_y + 2.0),
                (chart_x + chart_w, base_y + 5.0),
            ];
            for pair in pts_b.windows(2) {
                p.line(pair[0], pair[1], 1.3, warning.alpha(0.85));
            }

            let label_size = 12.0 * p.theme().font_size / 14.0;
            let font = Font::ui(p.theme().text_size(label_size)).weight(if self.selected {
                FontWeight(560)
            } else {
                FontWeight(450)
            });
            let tw = p.measure(font, s.name);
            let color = if self.selected {
                t.foreground
            } else {
                t.muted_foreground
            };
            p.text(font, ((TILE_W - tw) / 2.0, thumb.y + thumb.h + 6.0), s.name, color);
        });
        if r.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        r
    }
}
