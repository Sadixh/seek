//! Turns the supplied logo (an opaque image on a white background) into a
//! transparent master and renders it at icon sizes.
//!
//! * An image with transparency keeps it; areas the logo encloses (the "S")
//!   become white, as on the background the logo was designed on.
//! * Otherwise the background is the white connected to the image border
//!   (flood fill); white enclosed by the logo is part of the logo.
//! * Edges: anti-aliased pixels between the logo and the background are
//!   un-mixed from white: with logo colour `c` (estimated from nearby solid
//!   pixels), a pixel `p = a·c + (1 − a)·white`, so `a` is the projection
//!   of `1 − p` onto `1 − c`.
//! * Resampling: exact box filter (area average) in linear light on
//!   premultiplied colour, which keeps edges clean at every size.

use seek_core::art::{Canvas, Rgba};

/// Straight-alpha sRGB image (0..=1).
pub struct Master {
    pub w: usize,
    pub h: usize,
    /// r, g, b, a (straight).
    px: Vec<[f32; 4]>,
    /// Bounding box of visible pixels: x0, y0, x1, y1 (exclusive).
    pub bbox: (usize, usize, usize, usize),
}

const WHITE_MIN: f32 = 0.90;

fn whiteness(p: [f32; 3]) -> f32 {
    p[0].min(p[1]).min(p[2])
}

/// Builds the master from top-down, straight-alpha BGRA bytes. An image
/// that already has transparency keeps it (lossy-compression noise is
/// cleaned: near-opaque becomes opaque, faint specks become clear); an
/// opaque one is separated from its white background.
pub fn matte(bgra: &[u8], w: usize, h: usize) -> Master {
    assert_eq!(bgra.len(), w * h * 4, "raw size does not match {w}x{h}");
    let clear = bgra.chunks(4).filter(|p| p[3] < 128).count();
    if clear * 100 > w * h {
        let (lo, hi) = (8.0f32, 248.0f32);
        let px: Vec<[f32; 4]> = bgra
            .chunks(4)
            .map(|p| {
                let a = ((p[3] as f32 - lo) / (hi - lo)).clamp(0.0, 1.0);
                [p[2] as f32 / 255.0, p[1] as f32 / 255.0, p[0] as f32 / 255.0, a]
            })
            .collect();
        return with_bbox(w, h, fill_holes(w, h, px));
    }
    let rgb: Vec<[f32; 3]> = bgra.chunks(4).map(|p| [p[2] as f32 / 255.0, p[1] as f32 / 255.0, p[0] as f32 / 255.0]).collect();
    // 1. Background flood fill from the border.
    let mut bg = vec![false; w * h];
    let mut stack: Vec<usize> = Vec::new();
    for x in 0..w {
        stack.push(x);
        stack.push((h - 1) * w + x);
    }
    for y in 0..h {
        stack.push(y * w);
        stack.push(y * w + w - 1);
    }
    while let Some(i) = stack.pop() {
        if bg[i] || whiteness(rgb[i]) < WHITE_MIN {
            continue;
        }
        bg[i] = true;
        let (x, y) = (i % w, i / w);
        if x > 0 {
            stack.push(i - 1);
        }
        if x + 1 < w {
            stack.push(i + 1);
        }
        if y > 0 {
            stack.push(i - w);
        }
        if y + 1 < h {
            stack.push(i + w);
        }
    }
    // 2. Edge band: pixels within `band` of the background boundary.
    let band = 3isize;
    let near = |x: usize, y: usize, want_bg: bool| -> bool {
        for dy in -band..=band {
            for dx in -band..=band {
                let (nx, ny) = (x as isize + dx, y as isize + dy);
                if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h && bg[ny as usize * w + nx as usize] == want_bg {
                    return true;
                }
            }
        }
        false
    };
    let mut px = vec![[0.0f32; 4]; w * h];
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let p = rgb[i];
            let in_band = if bg[i] { near(x, y, false) } else { near(x, y, true) };
            if !in_band {
                px[i] = if bg[i] { [0.0; 4] } else { [p[0], p[1], p[2], 1.0] };
                continue;
            }
            // Reference colour: mean of solid logo pixels just outside the band.
            let r = band + 4;
            let (mut sum, mut n) = ([0.0f32; 3], 0.0f32);
            for dy in -r..=r {
                for dx in -r..=r {
                    let (nx, ny) = (x as isize + dx, y as isize + dy);
                    if nx < 0 || ny < 0 || nx as usize >= w || ny as usize >= h {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    if !bg[j] && whiteness(rgb[j]) < 0.6 && !near(nx as usize, ny as usize, true) {
                        for k in 0..3 {
                            sum[k] += rgb[j][k];
                        }
                        n += 1.0;
                    }
                }
            }
            if n == 0.0 {
                px[i] = if bg[i] { [0.0; 4] } else { [p[0], p[1], p[2], 1.0] };
                continue;
            }
            let c = [sum[0] / n, sum[1] / n, sum[2] / n];
            let (mut num, mut den) = (0.0f32, 0.0f32);
            for k in 0..3 {
                num += (1.0 - p[k]) * (1.0 - c[k]);
                den += (1.0 - c[k]) * (1.0 - c[k]);
            }
            let a = (num / den.max(1e-6)).clamp(0.0, 1.0);
            let a = if a < 0.03 { 0.0 } else { a };
            // Colour: un-mixed where the pixel is mostly logo, else the reference.
            let col = if a > 0.6 { [0, 1, 2].map(|k| (1.0 - (1.0 - p[k]) / a).clamp(0.0, 1.0)) } else { c };
            px[i] = [col[0], col[1], col[2], a];
        }
    }
    with_bbox(w, h, px)
}

/// Paints transparent areas enclosed by the logo (the "S" cut-out) white,
/// so the mark looks the same on light and dark backgrounds, as it does on
/// the white background it was designed on. The outside stays transparent.
fn fill_holes(w: usize, h: usize, mut px: Vec<[f32; 4]>) -> Vec<[f32; 4]> {
    let open = |p: &[f32; 4]| p[3] < 0.5;
    let mut outside = vec![false; w * h];
    let mut stack: Vec<usize> = (0..w).flat_map(|x| [x, (h - 1) * w + x]).chain((0..h).flat_map(|y| [y * w, y * w + w - 1])).collect();
    while let Some(i) = stack.pop() {
        if outside[i] || !open(&px[i]) {
            continue;
        }
        outside[i] = true;
        let (x, y) = (i % w, i / w);
        if x > 0 {
            stack.push(i - 1);
        }
        if x + 1 < w {
            stack.push(i + 1);
        }
        if y > 0 {
            stack.push(i - w);
        }
        if y + 1 < h {
            stack.push(i + w);
        }
    }
    let hole: Vec<bool> = (0..w * h).map(|i| open(&px[i]) && !outside[i]).collect();
    let within = |mask: &[bool], x: usize, y: usize, r: isize| -> bool {
        (-r..=r).any(|dy| {
            (-r..=r).any(|dx| {
                let (nx, ny) = (x as isize + dx, y as isize + dy);
                nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h && mask[ny as usize * w + nx as usize]
            })
        })
    };
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let p = px[i];
            if p[3] >= 1.0 || outside[i] || !within(&hole, x, y, 3) || within(&outside, x, y, 3) {
                continue;
            }
            // Composite over white.
            let a = p[3];
            px[i] = [p[0] * a + (1.0 - a), p[1] * a + (1.0 - a), p[2] * a + (1.0 - a), 1.0];
        }
    }
    px
}

fn with_bbox(w: usize, h: usize, px: Vec<[f32; 4]>) -> Master {
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for y in 0..h {
        for x in 0..w {
            if px[y * w + x][3] > 0.0 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    assert!(x1 > x0 && y1 > y0, "no logo found in the image");
    Master { w, h, px, bbox: (x0, y0, x1, y1) }
}

fn to_lin(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn to_srgb(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// Box-filter weights mapping `n` output cells over the source span
/// `[start, start + span)`: for each output cell, (first source index,
/// weights).
fn weights(n: usize, start: f32, span: f32, limit: usize) -> Vec<(isize, Vec<f32>)> {
    let step = span / n as f32;
    (0..n)
        .map(|o| {
            let a = start + o as f32 * step;
            let b = a + step;
            let first = a.floor() as isize;
            let last = b.ceil() as isize;
            let mut wv = Vec::new();
            for s in first..last {
                let lo = (s as f32).max(a);
                let hi = ((s + 1) as f32).min(b);
                let inside = s >= 0 && (s as usize) < limit;
                wv.push(if inside { (hi - lo).max(0.0) / step } else { 0.0 });
            }
            (first, wv)
        })
        .collect()
}

impl Master {
    /// Renders the logo into a `size`×`size` canvas with `margin` (fraction
    /// of the side) of transparent space around the logo's bounding box.
    pub fn render(&self, size: usize, margin: f32) -> Canvas {
        let (x0, y0, x1, y1) = self.bbox;
        let (bw, bh) = ((x1 - x0) as f32, (y1 - y0) as f32);
        let side = bw.max(bh) / (1.0 - 2.0 * margin);
        let (cx, cy) = (x0 as f32 + bw / 2.0, y0 as f32 + bh / 2.0);
        self.render_box(size, size, cx - side / 2.0, cy - side / 2.0, side, side)
    }

    /// Renders the source rectangle (sx, sy, sw, sh) into ow×oh pixels.
    fn render_box(&self, ow: usize, oh: usize, sx: f32, sy: f32, sw: f32, sh: f32) -> Canvas {
        // Premultiplied linear source.
        let lin: Vec<[f32; 4]> = self.px.iter().map(|p| [to_lin(p[0]) * p[3], to_lin(p[1]) * p[3], to_lin(p[2]) * p[3], p[3]]).collect();
        let wx = weights(ow, sx, sw, self.w);
        let wy = weights(oh, sy, sh, self.h);
        // Horizontal pass: rows of the source that any output row touches.
        let mut tmp = vec![[0.0f32; 4]; ow * self.h];
        for y in 0..self.h {
            for (o, (first, wv)) in wx.iter().enumerate() {
                let mut acc = [0.0f32; 4];
                for (k, &wt) in wv.iter().enumerate() {
                    if wt == 0.0 {
                        continue;
                    }
                    let p = lin[y * self.w + (*first + k as isize) as usize];
                    for c in 0..4 {
                        acc[c] += p[c] * wt;
                    }
                }
                tmp[y * ow + o] = acc;
            }
        }
        let mut out = Vec::with_capacity(ow * oh);
        for (first, wv) in &wy {
            for x in 0..ow {
                let mut acc = [0.0f32; 4];
                for (k, &wt) in wv.iter().enumerate() {
                    if wt == 0.0 {
                        continue;
                    }
                    let p = tmp[(*first + k as isize) as usize * ow + x];
                    for c in 0..4 {
                        acc[c] += p[c] * wt;
                    }
                }
                let a = acc[3].clamp(0.0, 1.0);
                let rgb = if a > 1e-5 { [0, 1, 2].map(|c| to_srgb(acc[c] / acc[3])) } else { [0.0; 3] };
                out.push(Rgba(rgb[0] * a, rgb[1] * a, rgb[2] * a, a));
            }
        }
        Canvas::from_pixels(ow, oh, out)
    }

    /// Mean straight colour of opaque pixels in a horizontal band of the
    /// logo (fractions of the bounding box), for picking brand colours.
    pub fn sample(&self, fx0: f32, fy0: f32, fx1: f32, fy1: f32) -> u32 {
        let (x0, y0, x1, y1) = self.bbox;
        let (bw, bh) = ((x1 - x0) as f32, (y1 - y0) as f32);
        let (mut s, mut n) = ([0.0f32; 3], 0.0f32);
        for y in (y0 as f32 + fy0 * bh) as usize..(y0 as f32 + fy1 * bh) as usize {
            for x in (x0 as f32 + fx0 * bw) as usize..(x0 as f32 + fx1 * bw) as usize {
                let p = self.px[y * self.w + x];
                if p[3] >= 1.0 && whiteness([p[0], p[1], p[2]]) < 0.6 {
                    for k in 0..3 {
                        s[k] += p[k];
                    }
                    n += 1.0;
                }
            }
        }
        let c = |v: f32| ((v / n.max(1.0)).clamp(0.0, 1.0) * 255.0).round() as u32;
        (c(s[0]) << 16) | (c(s[1]) << 8) | c(s[2])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A blue disc on white with a white dot inside it.
    fn synthetic(n: usize) -> Vec<u8> {
        let mut v = Vec::with_capacity(n * n * 4);
        let c = n as f32 / 2.0;
        for y in 0..n {
            for x in 0..n {
                let d = ((x as f32 + 0.5 - c).powi(2) + (y as f32 + 0.5 - c).powi(2)).sqrt();
                let blue = d < n as f32 * 0.35 && d > n as f32 * 0.08;
                v.extend_from_slice(if blue { &[0xE8, 0x4F, 0x0D, 255] } else { &[255, 255, 255, 255] });
            }
        }
        v
    }

    #[test]
    fn background_is_removed_and_enclosed_white_kept() {
        let n = 64;
        let m = matte(&synthetic(n), n, n);
        assert_eq!(m.px[0][3], 0.0, "corner is background");
        let centre = m.px[(n / 2) * n + n / 2];
        assert_eq!(centre[3], 1.0, "enclosed white stays opaque");
        assert!(centre[0] > 0.95, "and white");
        let (x0, _, x1, _) = m.bbox;
        assert!(x0 > 5 && x1 < n - 5);
    }

    #[test]
    fn existing_transparency_is_kept() {
        let n = 32;
        let mut v = synthetic(n);
        for p in v.chunks_mut(4) {
            if p[0] == 255 {
                p[3] = 2; // noisy "transparent" pixels
            } else {
                p[3] = 253; // lossy "opaque" pixels
            }
        }
        let m = matte(&v, n, n);
        assert_eq!(m.px[0][3], 0.0, "outside stays transparent");
        let centre = m.px[(n / 2) * n + n / 2];
        assert_eq!(centre[3], 1.0, "enclosed cut-out becomes opaque");
        assert!(centre[0] > 0.99 && centre[2] > 0.99, "and white");
        let ring = m.px[(n / 2) * n + n / 2 + 6];
        assert_eq!(ring[3], 1.0);
    }

    #[test]
    fn rendering_preserves_coverage() {
        let n = 64;
        let m = matte(&synthetic(n), n, n);
        let c = m.render(16, 0.0);
        let bytes = c.to_rgba_straight();
        // Corners transparent, ring opaque-ish.
        assert_eq!(bytes[3], 0);
        let ring = bytes[(8 * 16 + 1) * 4 + 3];
        assert!(ring > 100, "ring alpha {ring}");
    }
}
