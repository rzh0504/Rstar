//! Reusable custom widgets and small drawing helpers built on `ui.canvas`.

use cpui::{
    Color, ColorStop, CursorIcon, FillRule, Font, FontWeight, GradientShape, IconName, Motion,
    Painter, Path, Rect, Response, Sizing, StrokeStyle, Style, Theme, Ui, Widget,
};

use crate::model::Delay;

/// Tinted, borderless block fill used for cards and groups.
pub fn soft_bg(t: &Theme) -> Color {
    group_colors(t).0
}

/// Container fill for proxy group cards: slightly recessed in dark themes so the
/// `t.muted` node tiles read clearly on top of it.
pub fn group_surface(t: &Theme) -> Color {
    if t.is_dark() {
        t.background.mix(t.muted, 0.12)
    } else {
        soft_bg(t)
    }
}

/// A flat card: borderless block fill, optionally tinted with `fill` instead of the default.
pub fn card_flat(
    ui: &mut Ui<'_>,
    fill: Option<Color>,
    content: impl FnOnce(&mut Ui<'_>),
) -> Response {
    let t = ui.theme();
    let style = Style::column()
        .w_fill()
        .p(t.spacing * 2.0)
        .gap(t.spacing * 1.5)
        .bg(fill.unwrap_or_else(|| soft_bg(&t)))
        .rounded(t.radius_lg + 2.0);
    ui.container(style).children_with_response(content).1
}

pub fn delay_color(t: &Theme, delay: Delay) -> Color {
    match delay {
        Delay::Untested => t.muted_foreground,
        Delay::Timeout => t.danger,
        Delay::Ms(d) if d < 250 => t.success,
        Delay::Ms(d) if d < 500 => t.warning,
        Delay::Ms(_) => t.danger,
    }
}

pub fn status_dot(ui: &mut Ui<'_>, color: Color, size: f32) -> Response {
    ui.canvas(size, size).paint(|p| {
        p.rounded(Rect::new(0.0, 0.0, size, size), size / 2.0, color);
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TagTone {
    Neutral,
    SolidAccent,
}

/// A small rounded tag with a calm fill, an alternative to pill-shaped badges.
pub fn tag(ui: &mut Ui<'_>, text: impl std::fmt::Display, tone: TagTone) -> Response {
    let t = ui.theme();
    let (bg, fg) = match tone {
        TagTone::Neutral => {
            let ink = if t.is_dark() {
                Color::hex(0xffffff)
            } else {
                Color::hex(0x000000)
            };
            (ink.alpha(if t.is_dark() { 0.08 } else { 0.055 }), t.foreground.alpha(0.78))
        }
        TagTone::SolidAccent => (t.accent, t.accent_foreground),
    };
    let size = t.font_size_sm;
    let style = Style::row()
        .h((size + 8.0).round())
        .px(6.0)
        .items_center()
        .justify_center()
        .bg(bg)
        .rounded(t.radius_sm + 1.0);
    ui.container(style)
        .children_with_response(|ui| {
            ui.text(text)
                .text_size(size)
                .font_medium()
                .tabular_nums(true)
                .text_color(fg);
        })
        .1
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
        ui.text(title)
            .text_sm()
            .font_semibold()
            .text_color(t.muted_foreground);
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

/// A row of a settings group: the title (with an info icon carrying `tip` as a tooltip) and
/// `control` on the right. Hovering fills a rounded row.
pub fn setting_row(
    ui: &mut Ui<'_>,
    title: &str,
    tip: Option<&str>,
    control: impl FnOnce(&mut Ui<'_>),
) {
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
    ui.container(row).hover(|s| s.bg(hover)).children(|ui| {
        ui.row().gap(6.0).items_center().children(|ui| {
            ui.text(title);
            if let Some(tip) = tip {
                ui.icon(IconName::Info)
                    .size(14.0)
                    .text_color(t.muted_foreground)
                    .tooltip(tip);
            }
        });
        ui.row().gap(8.0).items_center().children(control);
    });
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

/// A selectable proxy node card shown inside a proxy group card.
pub struct NodeTile<'a> {
    pub name: &'a str,
    pub proto: &'a str,
    pub tags: &'a [&'static str],
    pub delay: Delay,
    pub selected: bool,
    pub pinned: bool,
    pub testing: bool,
    pub selectable: bool,
}

const NODE_TILE_HEIGHT: f32 = 58.0;

impl Widget for NodeTile<'_> {
    fn show(self, ui: &mut Ui<'_>) -> Response {
        let motion = Motion::new(0.16).cubic_bezier(0.2, 0.0, 0.0, 1.0);
        let selected_t = ui.animate_with(
            ("node-selected", self.name),
            if self.selected { 1.0 } else { 0.0 },
            motion,
        );
        let hovered_last = ui.local(("node-hovered", self.name), || false);
        let hover_t = ui.animate_with(
            ("node-hover", self.name),
            if hovered_last { 1.0 } else { 0.0 },
            Motion::new(0.12),
        );
        let name = self.name;
        let proto = self.proto;
        let tags = self.tags;
        let delay = self.delay;
        let pinned = self.pinned;
        let testing = self.testing;
        let selectable = self.selectable;
        let layout_theme = ui.theme();
        let layout_scale = layout_theme.text_scale * (layout_theme.font_size / 14.0);
        let height = NODE_TILE_HEIGHT * layout_scale;
        let r = ui.canvas(Sizing::FILL, height).paint(move |p| {
            let t = *p.theme();
            let (w, h) = p.size();
            if w <= 1.0 || h <= 1.0 {
                return;
            }
            let scale = layout_scale;
            let radius = t.radius + 2.0;
            let pad = 12.0 * scale;
            let dark = t.is_dark();
            let ink = if dark {
                Color::hex(0xffffff)
            } else {
                Color::hex(0x000000)
            };
            let mut fill = if dark { t.muted } else { t.surface };
            if hover_t > 0.001 && selected_t < 0.999 {
                let alpha = if dark { 0.055 } else { 0.045 };
                fill = fill.mix(ink, alpha * hover_t);
            }
            if selected_t > 0.001 {
                let tint = if dark { 0.38 } else { 0.18 };
                fill = fill.mix(t.accent, tint * selected_t);
            }
            p.rounded(Rect::new(0.0, 0.0, w, h), radius, fill);

            let name_font = Font::ui(14.5 * scale).weight(FontWeight(600));
            let badge_font = Font::ui(9.0 * scale).weight(FontWeight(500));
            let delay_font = Font::ui(13.5 * scale)
                .weight(FontWeight(600))
                .tabular_nums();

            let (delay_label, delay_color) = if testing {
                ("测速中…".to_string(), t.muted_foreground)
            } else {
                let label = match delay {
                    Delay::Ms(ms) => ms.to_string(),
                    Delay::Timeout => "超时".to_string(),
                    Delay::Untested => "—".to_string(),
                };
                (label, delay_color(&t, delay))
            };
            let delay_w = p.measure(delay_font, &delay_label);
            let delay_x = w - pad - delay_w;
            p.text(
                delay_font,
                (delay_x, h / 2.0 - 8.5 * scale),
                &delay_label,
                delay_color,
            );

            let name_room = (delay_x - 8.0 * scale - pad).max(24.0);
            let shown = truncate(p, name_font, name, name_room);
            p.text(name_font, (pad, 9.0 * scale), shown, t.foreground);

            let badge_h = 15.0 * scale;
            let badge_pad = 4.0 * scale;
            let badge_gap = 4.0 * scale;
            let badge_y = h - 9.0 * scale - badge_h;
            let badge_text = t.foreground.alpha(0.68 + 0.18 * selected_t);
            let badge_border = t.foreground.alpha(0.18 + 0.08 * selected_t);
            let badge_text_y = badge_y + (badge_h - 12.0 * scale) / 2.0;
            let mut x = pad;
            for tag in std::iter::once(proto).chain(tags.iter().copied()) {
                if tag.is_empty() {
                    continue;
                }
                let text_w = p.measure(badge_font, tag);
                let pill_w = text_w + badge_pad * 2.0;
                if x + pill_w > w - pad + 0.5 {
                    break;
                }
                let rect = Rect::new(x, badge_y, pill_w, badge_h);
                let mut path = Path::new();
                path.rounded_rect(rect, 4.0 * scale);
                p.stroke_path(&path, StrokeStyle::new(1.0), badge_border);
                p.text(
                    badge_font,
                    (x + badge_pad, badge_text_y),
                    tag,
                    badge_text,
                );
                x += pill_w + badge_gap;
            }

            if pinned {
                let pin = 10.5 * scale;
                p.icon(
                    IconName::Pin,
                    Rect::new(w - pad - pin, 4.0 * scale, pin, pin),
                    t.foreground.alpha(0.78),
                );
            }
        });
        let hovered = r.hovered() && selectable;
        if hovered != hovered_last {
            ui.local_mut(("node-hovered", self.name), || false, |state| {
                *state = hovered;
            });
            ui.request_repaint();
        }
        if selectable && hovered {
            ui.set_cursor(CursorIcon::Pointer);
        }
        r
    }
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
        let motion = Motion::new(0.16).cubic_bezier(0.2, 0.0, 0.0, 1.0);
        let selected_t = ui.animate_with(
            ("scheme-selected", s.id),
            if self.selected { 1.0 } else { 0.0 },
            motion,
        );
        let hovered_last = ui.local(("scheme-hovered", s.id), || false);
        let hover_t = ui.animate_with(
            ("scheme-hover", s.id),
            if hovered_last { 1.0 } else { 0.0 },
            Motion::new(0.12),
        );
        let accent = self.accent;
        let r = ui.canvas(TILE_W, TILE_H).paint(move |p| {
            let t = *p.theme();
            let thumb = Rect::new(4.0, 4.0, TILE_W - 8.0, 64.0);
            let radius = 7.0;

            if selected_t > 0.001 {
                let mut ring = Path::new();
                ring.rounded_rect(thumb.inset(-2.0, -2.0), radius + 2.0);
                p.stroke_path(&ring, StrokeStyle::new(2.0), accent.alpha(selected_t));
            }
            if selected_t < 0.999 && hover_t > 0.001 {
                let mut ring = Path::new();
                ring.rounded_rect(thumb.inset(-2.0, -2.0), radius + 2.0);
                p.stroke_path(
                    &ring,
                    StrokeStyle::new(1.5),
                    t.foreground.alpha(0.25 * hover_t * (1.0 - selected_t)),
                );
            }

            let frame = Color::hex(s.frame);
            let card = Color::hex(s.card);
            let text = Color::hex(s.text);
            let muted = Color::hex(s.text_muted);
            let accent = Color::hex(s.accent);
            let success = Color::hex(s.added);
            let ink = if s.dark { Color::hex(0xffffff) } else { Color::hex(0x000000) };
            let selected_row = card.mix(accent, if s.dark { 0.34 } else { 0.16 });
            let tile_bg = card.mix(ink, if s.dark { 0.07 } else { 0.045 });

            p.rounded(thumb, radius, frame);

            let (x, y, w, h) = (thumb.x, thumb.y, thumb.w, thumb.h);
            p.rounded(Rect::new(x + 6.0, y + 3.0, 4.5, 4.5), 1.2, accent);
            p.rounded(Rect::new(x + 13.0, y + 4.5, 14.0, 2.0), 1.0, text.alpha(0.65));

            let side = Rect::new(x + 5.0, y + 11.0, 27.0, h - 16.0);
            p.rounded(side, 3.5, card);
            p.rounded(Rect::new(side.x + 4.5, side.y + 5.0, 9.0, 1.8), 0.9, muted.alpha(0.45));
            p.rounded(Rect::new(side.x + 4.5, side.y + 10.5, 13.0, 2.2), 1.1, muted.alpha(0.7));
            p.rounded(
                Rect::new(side.x + 2.5, side.y + 15.5, side.w - 5.0, 7.0),
                2.0,
                selected_row,
            );
            p.rounded(Rect::new(side.x + 4.5, side.y + 17.8, 13.0, 2.4), 1.2, text.alpha(0.92));
            p.rounded(Rect::new(side.x + 4.5, side.y + 26.5, 12.0, 2.2), 1.1, muted.alpha(0.7));
            p.rounded(Rect::new(side.x + 4.5, side.y + 32.5, 15.0, 2.2), 1.1, muted.alpha(0.6));
            p.rounded(
                Rect::new(side.x + 4.5, side.bottom() - 5.5, 2.5, 2.5),
                1.25,
                success,
            );

            let main = Rect::new(
                side.right() + 5.0,
                y + 11.0,
                x + w - 5.0 - (side.right() + 5.0),
                h - 16.0,
            );
            p.rounded(main, 3.5, card);
            p.rounded(Rect::new(main.x + 5.0, main.y + 4.5, 13.0, 2.4), 1.2, text.alpha(0.85));
            p.rounded(
                Rect::new(main.right() - 14.0, main.y + 3.5, 9.0, 4.5),
                1.5,
                accent,
            );

            let stat_w = (main.w - 17.5) / 4.0;
            for i in 0..4 {
                let sx = main.x + 5.0 + i as f32 * (stat_w + 2.5);
                let sy = main.y + 11.0;
                p.rounded(Rect::new(sx, sy, stat_w, 10.0), 1.8, tile_bg);
                p.rounded(Rect::new(sx + 2.5, sy + 2.0, stat_w - 5.0, 1.3), 0.65, muted.alpha(0.6));
                p.rounded(Rect::new(sx + 2.5, sy + 4.8, 6.5, 1.8), 0.9, text.alpha(0.8));
            }

            let tile_w = (main.w - 13.0) / 2.0;
            for row in 0..2 {
                for col in 0..2 {
                    let tx = main.x + 5.0 + col as f32 * (tile_w + 3.0);
                    let ty = main.y + 24.5 + row as f32 * 10.5;
                    let is_sel = row == 0 && col == 0;
                    let bg = if is_sel {
                        tile_bg.mix(accent, if s.dark { 0.42 } else { 0.24 })
                    } else {
                        tile_bg
                    };
                    p.rounded(Rect::new(tx, ty, tile_w, 7.5), 1.8, bg);
                    p.rounded(Rect::new(tx + 2.5, ty + 2.6, 12.0, 1.8), 0.9, text.alpha(0.75));
                    p.rounded(Rect::new(tx + tile_w - 6.5, ty + 2.8, 4.0, 1.5), 0.75, success);
                }
            }

            let label_size = 12.0 * p.theme().font_size / 14.0;
            let label_selected = selected_t > 0.5;
            let font = Font::ui(p.theme().text_size(label_size)).weight(if label_selected {
                FontWeight(560)
            } else {
                FontWeight(450)
            });
            let tw = p.measure(font, s.name);
            let color = if label_selected {
                t.foreground
            } else {
                t.muted_foreground
            };
            p.text(font, ((TILE_W - tw) / 2.0, thumb.y + thumb.h + 6.0), s.name, color);
        });
        let hovered = r.hovered();
        if hovered != hovered_last {
            ui.local_mut(("scheme-hovered", s.id), || false, |state| {
                *state = hovered;
            });
            ui.request_repaint();
        }
        if hovered {
            ui.set_cursor(CursorIcon::Pointer);
        }
        r
    }
}
