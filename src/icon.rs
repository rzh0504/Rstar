//! Procedurally rendered app icon: an indigo tile with a white sparkle.

use cpui::Bitmap;

const SIZE: usize = 128;
const SUPERSAMPLE: usize = 3;

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn in_rounded_rect(x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> bool {
    if x < x0 || x > x1 || y < y0 || y > y1 {
        return false;
    }
    let cx = x.clamp(x0 + r, x1 - r);
    let cy = y.clamp(y0 + r, y1 - r);
    (x - cx).powi(2) + (y - cy).powi(2) <= r * r
}

/// Samples the outline of a four-point sparkle with concave sides into a polygon.
fn sparkle_polygon(cx: f32, cy: f32, r: f32) -> Vec<(f32, f32)> {
    let k = r * 0.17;
    let tips = [(0.0, -r), (r, 0.0), (0.0, r), (-r, 0.0)];
    let ctrls = [(k, -k), (k, k), (-k, k), (-k, -k)];
    let mut pts = Vec::with_capacity(65);
    for i in 0..4 {
        let (tx, ty) = tips[i];
        let (nx, ny) = tips[(i + 1) % 4];
        let (qx, qy) = ctrls[i];
        for s in 0..16 {
            let t = s as f32 / 16.0;
            let a = (1.0 - t) * (1.0 - t);
            let b = 2.0 * (1.0 - t) * t;
            let c = t * t;
            pts.push((
                cx + a * tx + b * qx + c * nx,
                cy + a * ty + b * qy + c * ny,
            ));
        }
    }
    pts
}

fn in_polygon(x: f32, y: f32, pts: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let mut j = pts.len() - 1;
    for i in 0..pts.len() {
        let (xi, yi) = pts[i];
        let (xj, yj) = pts[j];
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn render_rgba() -> Vec<u8> {
    let big = sparkle_polygon(64.0, 62.0, 37.0);
    let small = sparkle_polygon(95.0, 93.0, 14.0);

    let top = [0.42, 0.44, 0.97];
    let bottom = [0.24, 0.21, 0.78];
    let white = [1.0, 1.0, 1.0];

    let inv = SUPERSAMPLE as f32;
    let mut rgba = vec![0u8; SIZE * SIZE * 4];

    for py in 0..SIZE {
        for px in 0..SIZE {
            let mut acc = [0.0f32; 4];
            for sy in 0..SUPERSAMPLE {
                for sx in 0..SUPERSAMPLE {
                    let x = px as f32 + (sx as f32 + 0.5) / inv;
                    let y = py as f32 + (sy as f32 + 0.5) / inv;
                    let tile = in_rounded_rect(x, y, 7.0, 7.0, 121.0, 121.0, 30.0);
                    if !tile {
                        continue;
                    }
                    let u = ((x / SIZE as f32) * 0.35 + (y / SIZE as f32) * 0.65).clamp(0.0, 1.0);
                    let mut rgb = mix(top, bottom, u);
                    if in_polygon(x, y, &big) || in_polygon(x, y, &small) {
                        rgb = mix(rgb, white, 0.96);
                    }
                    acc[0] += rgb[0];
                    acc[1] += rgb[1];
                    acc[2] += rgb[2];
                    acc[3] += 1.0;
                }
            }
            let samples = (SUPERSAMPLE * SUPERSAMPLE) as f32;
            let a = acc[3] / samples;
            let i = (py * SIZE + px) * 4;
            if a > 0.0 {
                rgba[i] = ((acc[0] / acc[3]).clamp(0.0, 1.0) * 255.0) as u8;
                rgba[i + 1] = ((acc[1] / acc[3]).clamp(0.0, 1.0) * 255.0) as u8;
                rgba[i + 2] = ((acc[2] / acc[3]).clamp(0.0, 1.0) * 255.0) as u8;
                rgba[i + 3] = (a * 255.0) as u8;
            }
        }
    }
    rgba
}

pub fn app_icon() -> Bitmap {
    Bitmap::from_rgba(SIZE as u32, SIZE as u32, render_rgba()).expect("icon is 128 x 128")
}

/// The icon as RGBA pixels at `size` (128 or an exact divisor of 128), for the tray icon.
pub fn app_icon_rgba(size: usize) -> Vec<u8> {
    let src = render_rgba();
    if size == SIZE || size == 0 || !SIZE.is_multiple_of(size) {
        return src;
    }
    let factor = SIZE / size;
    let area = (factor * factor) as f32;
    let mut out = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let mut acc = [0.0f32; 4];
            for dy in 0..factor {
                for dx in 0..factor {
                    let i = ((y * factor + dy) * SIZE + x * factor + dx) * 4;
                    let alpha = src[i + 3] as f32 / 255.0;
                    acc[0] += src[i] as f32 * alpha;
                    acc[1] += src[i + 1] as f32 * alpha;
                    acc[2] += src[i + 2] as f32 * alpha;
                    acc[3] += alpha;
                }
            }
            let i = (y * size + x) * 4;
            if acc[3] > 0.0 {
                out[i] = (acc[0] / acc[3]).clamp(0.0, 255.0) as u8;
                out[i + 1] = (acc[1] / acc[3]).clamp(0.0, 255.0) as u8;
                out[i + 2] = (acc[2] / acc[3]).clamp(0.0, 255.0) as u8;
                out[i + 3] = ((acc[3] / area) * 255.0).clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}
