//! App icon: black rounded tile with a white italic R and a star at the top right.

use std::sync::OnceLock;

use cpui::Bitmap;

const SIZE: usize = 128;
const MASTER_SIZE: usize = 512;
const MASTER_PNG: &[u8] = include_bytes!("../assets/rstar_icon.png");

fn master_rgba() -> &'static [u8] {
    static MASTER: OnceLock<Vec<u8>> = OnceLock::new();
    MASTER.get_or_init(|| {
        let bitmap = Bitmap::from_png(MASTER_PNG).expect("embedded app icon is a valid PNG");
        assert_eq!(bitmap.size(), (MASTER_SIZE as u32, MASTER_SIZE as u32));
        bitmap.rgba().to_vec()
    })
}

fn render_rgba(size: usize) -> Vec<u8> {
    let src = master_rgba();
    if size == MASTER_SIZE {
        return src.to_vec();
    }
    let factor = MASTER_SIZE / size;
    let area = (factor * factor) as f32;
    let mut out = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let mut acc = [0.0f32; 4];
            for dy in 0..factor {
                for dx in 0..factor {
                    let i = ((y * factor + dy) * MASTER_SIZE + x * factor + dx) * 4;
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

pub fn app_icon() -> Bitmap {
    Bitmap::from_rgba(SIZE as u32, SIZE as u32, render_rgba(SIZE)).expect("icon is 128 x 128")
}

/// The icon as RGBA pixels at `size` (128 or an exact divisor of 128), for the tray icon.
pub fn app_icon_rgba(size: usize) -> Vec<u8> {
    if size != 0 && SIZE.is_multiple_of(size) {
        render_rgba(size)
    } else {
        render_rgba(SIZE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_monochrome_icon_and_fallback_size() {
        assert_eq!(app_icon().size(), (128, 128));
        assert_eq!(app_icon_rgba(32).len(), 32 * 32 * 4);
        assert_eq!(app_icon_rgba(16).len(), 16 * 16 * 4);
        assert_eq!(app_icon_rgba(24).len(), SIZE * SIZE * 4);
        assert_eq!(app_icon_rgba(0).len(), SIZE * SIZE * 4);

        let rgba = app_icon_rgba(32);
        assert_eq!(rgba[3], 0, "outer corner should be transparent");
        let mut has_white = false;
        let mut has_black = false;
        for px in rgba.as_chunks::<4>().0 {
            assert_eq!(px[0], px[1]);
            assert_eq!(px[1], px[2]);
            if px[3] == 255 && px[0] > 245 {
                has_white = true;
            }
            if px[3] == 255 && px[0] < 10 {
                has_black = true;
            }
        }
        assert!(has_white && has_black);
    }
}
