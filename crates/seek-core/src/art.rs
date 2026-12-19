//! A tiny anti-aliased vector painter for Seek's own artwork: result-kind
//! glyphs, section icons and the high-contrast magnifier. Shapes are signed distance
//! functions; coverage is the analytic 1-pixel ramp of the distance, which
//! gives clean edges at every size without supersampling.
//!
//! Output is premultiplied RGBA (f32 while painting, 8-bit on export).

/// Premultiplied RGBA colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba(pub f32, pub f32, pub f32, pub f32);

impl Rgba {
    /// Opaque colour from 0xRRGGBB.
    pub fn hex(rgb: u32) -> Rgba {
        Rgba::hexa(rgb, 1.0)
    }

    /// Colour from 0xRRGGBB with alpha (stored premultiplied).
    pub fn hexa(rgb: u32, a: f32) -> Rgba {
        let r = ((rgb >> 16) & 255) as f32 / 255.0;
        let g = ((rgb >> 8) & 255) as f32 / 255.0;
        let b = (rgb & 255) as f32 / 255.0;
        Rgba(r * a, g * a, b * a, a)
    }

    fn scale(self, k: f32) -> Rgba {
        Rgba(self.0 * k, self.1 * k, self.2 * k, self.3 * k)
    }

    fn lerp(a: Rgba, b: Rgba, t: f32) -> Rgba {
        Rgba(a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, a.2 + (b.2 - a.2) * t, a.3 + (b.3 - a.3) * t)
    }
}

/// What a shape is filled with.
#[derive(Clone, Copy, Debug)]
pub enum Paint {
    Solid(Rgba),
    /// Linear gradient from `p0` (colour `c0`) to `p1` (colour `c1`).
    Linear {
        p0: (f32, f32),
        p1: (f32, f32),
        c0: Rgba,
        c1: Rgba,
    },
}

impl Paint {
    fn at(&self, x: f32, y: f32) -> Rgba {
        match *self {
            Paint::Solid(c) => c,
            Paint::Linear { p0, p1, c0, c1 } => {
                let (dx, dy) = (p1.0 - p0.0, p1.1 - p0.1);
                let len2 = (dx * dx + dy * dy).max(1e-6);
                let t = (((x - p0.0) * dx + (y - p0.1) * dy) / len2).clamp(0.0, 1.0);
                Rgba::lerp(c0, c1, t)
            }
        }
    }
}

/// A shape, in pixel coordinates.
#[derive(Clone, Debug)]
pub enum Shape {
    /// Rounded rectangle.
    RoundRect {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        r: f32,
    },
    Circle {
        cx: f32,
        cy: f32,
        r: f32,
    },
    /// Circle outline of radius `r` (centre of the stroke) and width `w`.
    Ring {
        cx: f32,
        cy: f32,
        r: f32,
        w: f32,
    },
    /// Segment with round caps.
    Capsule {
        ax: f32,
        ay: f32,
        bx: f32,
        by: f32,
        w: f32,
    },
    /// Axis-aligned ellipse outline (approximate distance).
    EllipseRing {
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        w: f32,
    },
    /// Rounded-rectangle outline.
    RoundRectRing {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        r: f32,
        w: f32,
    },
    /// Rotated rounded box centred at (cx, cy).
    Box {
        cx: f32,
        cy: f32,
        hw: f32,
        hh: f32,
        angle: f32,
        r: f32,
    },
    /// Pixels inside `a` but not inside `b`.
    Minus(std::boxed::Box<Shape>, std::boxed::Box<Shape>),
    /// Outline of width `w` centred on another shape's edge.
    Stroke(std::boxed::Box<Shape>, f32),
    Union(Vec<Shape>),
}

fn len(x: f32, y: f32) -> f32 {
    (x * x + y * y).sqrt()
}

fn sd_round_rect(px: f32, py: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> f32 {
    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;
    let hx = (x1 - x0) * 0.5;
    let hy = (y1 - y0) * 0.5;
    let r = r.min(hx).min(hy).max(0.0);
    let qx = (px - cx).abs() - (hx - r);
    let qy = (py - cy).abs() - (hy - r);
    len(qx.max(0.0), qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

impl Shape {
    /// Signed distance in pixels (negative inside).
    pub fn dist(&self, x: f32, y: f32) -> f32 {
        match self {
            Shape::RoundRect { x0, y0, x1, y1, r } => sd_round_rect(x, y, *x0, *y0, *x1, *y1, *r),
            Shape::Circle { cx, cy, r } => len(x - cx, y - cy) - r,
            Shape::Ring { cx, cy, r, w } => (len(x - cx, y - cy) - r).abs() - w * 0.5,
            Shape::Capsule { ax, ay, bx, by, w } => {
                let (pax, pay) = (x - ax, y - ay);
                let (bax, bay) = (bx - ax, by - ay);
                let h = ((pax * bax + pay * bay) / (bax * bax + bay * bay).max(1e-6)).clamp(0.0, 1.0);
                len(pax - bax * h, pay - bay * h) - w * 0.5
            }
            Shape::EllipseRing { cx, cy, rx, ry, w } => {
                let (dx, dy) = ((x - cx) / rx, (y - cy) / ry);
                let k = len(dx, dy);
                // First-order distance estimate: (k - 1) / |grad k|.
                let gx = dx / (rx * k.max(1e-6));
                let gy = dy / (ry * k.max(1e-6));
                ((k - 1.0) / len(gx, gy).max(1e-6)).abs() - w * 0.5
            }
            Shape::RoundRectRing { x0, y0, x1, y1, r, w } => sd_round_rect(x, y, *x0, *y0, *x1, *y1, *r).abs() - w * 0.5,
            Shape::Box { cx, cy, hw, hh, angle, r } => {
                let (s, c) = angle.sin_cos();
                let (dx, dy) = (x - cx, y - cy);
                let (lx, ly) = (dx * c + dy * s, -dx * s + dy * c);
                sd_round_rect(lx, ly, -hw, -hh, *hw, *hh, *r)
            }
            Shape::Minus(a, b) => a.dist(x, y).max(-b.dist(x, y)),
            Shape::Stroke(a, w) => a.dist(x, y).abs() - w * 0.5,
            Shape::Union(v) => v.iter().map(|s| s.dist(x, y)).fold(f32::INFINITY, f32::min),
        }
    }
}

/// A premultiplied RGBA float canvas.
#[derive(Clone, Debug)]
pub struct Canvas {
    pub w: usize,
    pub h: usize,
    px: Vec<Rgba>,
}

impl Canvas {
    /// A transparent canvas.
    pub fn new(w: usize, h: usize) -> Canvas {
        Canvas { w, h, px: vec![Rgba(0.0, 0.0, 0.0, 0.0); w * h] }
    }

    /// A canvas from premultiplied pixels (row-major, `w * h` of them).
    pub fn from_pixels(w: usize, h: usize, px: Vec<Rgba>) -> Canvas {
        assert_eq!(px.len(), w * h);
        Canvas { w, h, px }
    }

    /// Composites another canvas at (`x`, `y`) (source-over, clipped).
    pub fn draw(&mut self, src: &Canvas, x: usize, y: usize) {
        for sy in 0..src.h {
            for sx in 0..src.w {
                let (dx, dy) = (x + sx, y + sy);
                if dx >= self.w || dy >= self.h {
                    continue;
                }
                let s = src.px[sy * src.w + sx];
                let d = &mut self.px[dy * self.w + dx];
                let k = 1.0 - s.3;
                *d = Rgba(s.0 + d.0 * k, s.1 + d.1 * k, s.2 + d.2 * k, s.3 + d.3 * k);
            }
        }
    }

    /// Composites `shape` filled with `paint` (source-over).
    pub fn fill(&mut self, shape: &Shape, paint: Paint) {
        for y in 0..self.h {
            for x in 0..self.w {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let cov = (0.5 - shape.dist(fx, fy)).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let src = paint.at(fx, fy).scale(cov);
                let d = &mut self.px[y * self.w + x];
                let k = 1.0 - src.3;
                *d = Rgba(src.0 + d.0 * k, src.1 + d.1 * k, src.2 + d.2 * k, src.3 + d.3 * k);
            }
        }
    }

    /// Clears pixels covered by `shape` (destination-out).
    pub fn cut(&mut self, shape: &Shape) {
        for y in 0..self.h {
            for x in 0..self.w {
                let cov = (0.5 - shape.dist(x as f32 + 0.5, y as f32 + 0.5)).clamp(0.0, 1.0);
                if cov > 0.0 {
                    let d = &mut self.px[y * self.w + x];
                    *d = d.scale(1.0 - cov);
                }
            }
        }
    }

    /// Premultiplied BGRA bytes, top-down (Windows DIB order).
    pub fn to_bgra_premul(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.px.len() * 4);
        for p in &self.px {
            let a = p.3.clamp(0.0, 1.0);
            let q = |c: f32| (c.clamp(0.0, a) * 255.0 + 0.5) as u8;
            out.extend_from_slice(&[q(p.2), q(p.1), q(p.0), (a * 255.0 + 0.5) as u8]);
        }
        out
    }

    /// Straight (non-premultiplied) RGBA bytes, top-down (PNG order).
    pub fn to_rgba_straight(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.px.len() * 4);
        for p in &self.px {
            let a = p.3.clamp(0.0, 1.0);
            let un = |c: f32| if a > 0.0 { ((c / a).clamp(0.0, 1.0) * 255.0 + 0.5) as u8 } else { 0 };
            out.extend_from_slice(&[un(p.0), un(p.1), un(p.2), (a * 255.0 + 0.5) as u8]);
        }
        out
    }
}

/// Brand colours, sampled from the official logo (see `tools/icongen`).
pub mod brand {
    /// Deep blue of the logo's lens (top right).
    pub const DEEP: u32 = 0x0C55EB;
    /// Light blue of the logo's lens (bottom left).
    pub const LIGHT: u32 = 0x4090FB;
    /// Accent for light surfaces (4.5:1 or better on white).
    pub const ACCENT_LIGHT: u32 = 0x1456E6;
    /// Accent for dark surfaces.
    pub const ACCENT_DARK: u32 = 0x6FA4FF;
}

/// A monochrome magnifier in `color` at `size` pixels, for high-contrast
/// themes where the full-colour logo is not appropriate.
pub fn mark(size: usize, color: u32) -> Canvas {
    let s = size as f32;
    let mut c = Canvas::new(size, size);
    let weight = if size <= 16 {
        1.45
    } else if size <= 24 {
        1.25
    } else {
        1.05
    };
    let cx = s * 0.44;
    let r = s * 0.24;
    let ring_w = (s * 0.09 * weight).max(1.3);
    let handle_w = (s * 0.11 * weight).max(1.5);
    let a = std::f32::consts::FRAC_1_SQRT_2;
    let ring = Shape::Ring { cx, cy: cx, r, w: ring_w };
    let handle = Shape::Capsule { ax: cx + (r + ring_w * 0.35) * a, ay: cx + (r + ring_w * 0.35) * a, bx: s * 0.86, by: s * 0.86, w: handle_w };
    c.fill(&Shape::Union(vec![ring, handle]), Paint::Solid(Rgba::hex(color)));
    c
}

/// Built-in glyphs for results that have no shell icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GlyphKind {
    Calculator,
    Web,
    Settings,
    Seek,
    Info,
    Warning,
    Folder,
    File,
    App,
}

/// Renders a glyph: a rounded tile in `tile` colour with the symbol in
/// `ink`, at `size` pixels.
pub fn glyph(kind: GlyphKind, size: usize, tile: u32, ink: u32) -> Canvas {
    let s = size as f32;
    let mut c = Canvas::new(size, size);
    if kind == GlyphKind::Seek {
        // The UI draws the logo itself (from the icon resource).
        return mark(size, ink);
    }
    c.fill(&Shape::RoundRect { x0: 0.0, y0: 0.0, x1: s, y1: s, r: s * 0.26 }, Paint::Solid(Rgba::hex(tile)));
    let ink = Paint::Solid(Rgba::hex(ink));
    let w = (s * 0.075).max(1.2);
    let mid = s * 0.5;
    match kind {
        GlyphKind::Calculator => {
            c.fill(&Shape::RoundRectRing { x0: s * 0.27, y0: s * 0.2, x1: s * 0.73, y1: s * 0.8, r: s * 0.07, w }, ink);
            c.fill(&Shape::RoundRect { x0: s * 0.35, y0: s * 0.28, x1: s * 0.65, y1: s * 0.40, r: s * 0.02 }, ink);
            let k = s * 0.045;
            let mut dots = Vec::new();
            for (i, j) in [(0, 0), (1, 0), (2, 0), (0, 1), (1, 1), (2, 1)] {
                dots.push(Shape::Circle { cx: s * (0.37 + 0.13 * i as f32), cy: s * (0.54 + 0.14 * j as f32), r: k });
            }
            c.fill(&Shape::Union(dots), ink);
        }
        GlyphKind::Web => {
            let r = s * 0.29;
            c.fill(&Shape::Ring { cx: mid, cy: mid, r, w }, ink);
            c.fill(&Shape::EllipseRing { cx: mid, cy: mid, rx: r * 0.45, ry: r, w }, ink);
            c.fill(&Shape::Capsule { ax: mid - r, ay: mid, bx: mid + r, by: mid, w }, ink);
        }
        GlyphKind::Settings => {
            let mut teeth = Vec::new();
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::PI / 4.0;
                teeth.push(Shape::Box { cx: mid + a.cos() * s * 0.25, cy: mid + a.sin() * s * 0.25, hw: s * 0.07, hh: s * 0.06, angle: a, r: s * 0.02 });
            }
            teeth.push(Shape::Circle { cx: mid, cy: mid, r: s * 0.22 });
            let gear = Shape::Minus(std::boxed::Box::new(Shape::Union(teeth)), std::boxed::Box::new(Shape::Circle { cx: mid, cy: mid, r: s * 0.09 }));
            c.fill(&gear, ink);
        }
        GlyphKind::Info | GlyphKind::Warning => {
            c.fill(&Shape::Ring { cx: mid, cy: mid, r: s * 0.29, w }, ink);
            if kind == GlyphKind::Info {
                c.fill(&Shape::Capsule { ax: mid, ay: s * 0.46, bx: mid, by: s * 0.66, w: w * 1.15 }, ink);
                c.fill(&Shape::Circle { cx: mid, cy: s * 0.35, r: w * 0.75 }, ink);
            } else {
                c.fill(&Shape::Capsule { ax: mid, ay: s * 0.34, bx: mid, by: s * 0.54, w: w * 1.15 }, ink);
                c.fill(&Shape::Circle { cx: mid, cy: s * 0.65, r: w * 0.75 }, ink);
            }
        }
        GlyphKind::Folder => {
            c.fill(&Shape::RoundRect { x0: s * 0.2, y0: s * 0.3, x1: s * 0.5, y1: s * 0.45, r: s * 0.04 }, ink);
            c.fill(&Shape::RoundRect { x0: s * 0.2, y0: s * 0.36, x1: s * 0.8, y1: s * 0.72, r: s * 0.06 }, ink);
        }
        GlyphKind::File => {
            c.fill(&Shape::RoundRectRing { x0: s * 0.3, y0: s * 0.22, x1: s * 0.7, y1: s * 0.78, r: s * 0.06, w }, ink);
            c.fill(&Shape::Capsule { ax: s * 0.39, ay: s * 0.42, bx: s * 0.61, by: s * 0.42, w }, ink);
            c.fill(&Shape::Capsule { ax: s * 0.39, ay: s * 0.56, bx: s * 0.56, by: s * 0.56, w }, ink);
        }
        GlyphKind::App => {
            let g = s * 0.05;
            let q = s * 0.15;
            let mut v = Vec::new();
            for (i, j) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let (cx, cy) = (mid + i * (q * 0.5 + g * 0.5), mid + j * (q * 0.5 + g * 0.5));
                v.push(Shape::RoundRect { x0: cx - q * 0.5, y0: cy - q * 0.5, x1: cx + q * 0.5, y1: cy + q * 0.5, r: s * 0.03 });
            }
            c.fill(&Shape::Union(v), ink);
        }
        GlyphKind::Seek => {}
    }
    c
}

/// Monochrome UI symbols (line icons).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Symbol {
    /// The Enter key (return arrow).
    Enter,
    ChevronDown,
    ChevronRight,
    Pin,
    Check,
    Search,
    Gear,
    /// Half-filled circle (appearance / theme).
    Contrast,
    /// A small search bar (the desktop widget).
    Widget,
    Sliders,
    Folder,
    Shield,
    Info,
    Plus,
    Close,
}

/// Renders `sym` in `color` at `size` pixels with strokes about 1/12 of
/// the size (never thinner than 1.25 px).
pub fn symbol(sym: Symbol, size: usize, color: u32) -> Canvas {
    let s = size as f32;
    let mut c = Canvas::new(size, size);
    let w = (s * 0.085).max(1.25);
    let p = |x: f32, y: f32| (x * s, y * s);
    let line = |a: (f32, f32), b: (f32, f32)| Shape::Capsule { ax: a.0, ay: a.1, bx: b.0, by: b.1, w };
    let poly = |pts: &[(f32, f32)]| Shape::Union(pts.windows(2).map(|q| line(p(q[0].0, q[0].1), p(q[1].0, q[1].1))).collect());
    let ring = |cx: f32, cy: f32, r: f32| Shape::Ring { cx: cx * s, cy: cy * s, r: r * s, w };
    let disc = |cx: f32, cy: f32, r: f32| Shape::Circle { cx: cx * s, cy: cy * s, r: r * s };
    let bx = std::boxed::Box::new;
    let shape = match sym {
        Symbol::Enter => Shape::Union(vec![poly(&[(0.78, 0.2), (0.78, 0.6), (0.22, 0.6)]), poly(&[(0.4, 0.42), (0.22, 0.6), (0.4, 0.78)])]),
        Symbol::ChevronDown => poly(&[(0.26, 0.38), (0.5, 0.62), (0.74, 0.38)]),
        Symbol::ChevronRight => poly(&[(0.38, 0.26), (0.62, 0.5), (0.38, 0.74)]),
        Symbol::Check => poly(&[(0.2, 0.52), (0.41, 0.73), (0.8, 0.3)]),
        Symbol::Plus => Shape::Union(vec![poly(&[(0.5, 0.2), (0.5, 0.8)]), poly(&[(0.2, 0.5), (0.8, 0.5)])]),
        Symbol::Close => Shape::Union(vec![poly(&[(0.27, 0.27), (0.73, 0.73)]), poly(&[(0.73, 0.27), (0.27, 0.73)])]),
        Symbol::Pin => {
            let a = std::f32::consts::FRAC_PI_4;
            Shape::Union(vec![
                Shape::Stroke(bx(Shape::Box { cx: 0.6 * s, cy: 0.4 * s, hw: 0.13 * s, hh: 0.2 * s, angle: a, r: 0.05 * s }), w),
                poly(&[(0.28, 0.48), (0.52, 0.72)]),
                poly(&[(0.4, 0.6), (0.18, 0.82)]),
            ])
        }
        Symbol::Search => Shape::Union(vec![ring(0.43, 0.43, 0.24), poly(&[(0.61, 0.61), (0.82, 0.82)])]),
        Symbol::Gear => {
            let mid = s * 0.5;
            let mut teeth = Vec::new();
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::PI / 4.0;
                teeth.push(Shape::Box { cx: mid + a.cos() * s * 0.31, cy: mid + a.sin() * s * 0.31, hw: s * 0.075, hh: s * 0.065, angle: a, r: s * 0.02 });
            }
            teeth.push(Shape::Circle { cx: mid, cy: mid, r: s * 0.29 });
            Shape::Minus(bx(Shape::Union(teeth)), bx(Shape::Circle { cx: mid, cy: mid, r: s * 0.12 }))
        }
        Symbol::Contrast => {
            let r = 0.32;
            let half = Shape::Minus(bx(disc(0.5, 0.5, r)), bx(Shape::RoundRect { x0: 0.5 * s, y0: 0.0, x1: s, y1: s, r: 0.0 }));
            Shape::Union(vec![ring(0.5, 0.5, r), half])
        }
        Symbol::Widget => Shape::Union(vec![
            Shape::RoundRectRing { x0: 0.1 * s, y0: 0.3 * s, x1: 0.9 * s, y1: 0.7 * s, r: 0.2 * s, w },
            ring(0.3, 0.49, 0.07),
            poly(&[(0.45, 0.5), (0.72, 0.5)]),
        ]),
        Symbol::Sliders => Shape::Union(vec![poly(&[(0.16, 0.3), (0.84, 0.3)]), poly(&[(0.16, 0.7), (0.84, 0.7)]), disc(0.36, 0.3, 0.1), disc(0.64, 0.7, 0.1)]),
        Symbol::Folder => Shape::Stroke(
            bx(Shape::Union(vec![
                Shape::RoundRect { x0: 0.14 * s, y0: 0.24 * s, x1: 0.46 * s, y1: 0.4 * s, r: 0.05 * s },
                Shape::RoundRect { x0: 0.14 * s, y0: 0.32 * s, x1: 0.86 * s, y1: 0.78 * s, r: 0.07 * s },
            ])),
            w,
        ),
        Symbol::Shield => Shape::Stroke(
            bx(Shape::Union(vec![
                Shape::RoundRect { x0: 0.22 * s, y0: 0.16 * s, x1: 0.78 * s, y1: 0.5 * s, r: 0.04 * s },
                Shape::Box { cx: 0.5 * s, cy: 0.5 * s, hw: 0.198 * s, hh: 0.198 * s, angle: std::f32::consts::FRAC_PI_4, r: 0.02 * s },
            ])),
            w,
        ),
        Symbol::Info => Shape::Union(vec![ring(0.5, 0.5, 0.34), poly(&[(0.5, 0.46), (0.5, 0.66)]), disc(0.5, 0.33, 0.055)]),
    };
    c.fill(&shape, Paint::Solid(Rgba::hex(color)));
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha_at(c: &Canvas, x: usize, y: usize) -> u8 {
        c.to_bgra_premul()[(y * c.w + x) * 4 + 3]
    }

    #[test]
    fn mark_has_a_ring_and_clear_corners() {
        for size in [16, 24, 32, 48] {
            let c = mark(size, 0x000000);
            assert_eq!(alpha_at(&c, 0, size - 1), 0, "{size}");
            assert!(alpha_at(&c, (size as f32 * 0.44) as usize, (size as f32 * 0.2) as usize) > 128, "{size}");
        }
    }

    #[test]
    fn premultiplied_channels_never_exceed_alpha() {
        let c = glyph(GlyphKind::Web, 24, 0x2F5BEA, 0xFFFFFF);
        for p in c.to_bgra_premul().chunks(4) {
            assert!(p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]);
        }
    }

    #[test]
    fn symbols_render_inside_their_box() {
        for sym in [Symbol::Enter, Symbol::Pin, Symbol::Gear, Symbol::Shield, Symbol::Folder, Symbol::Contrast, Symbol::Widget, Symbol::Sliders] {
            let c = symbol(sym, 16, 0x000000);
            let b = c.to_bgra_premul();
            let ink: u32 = b.chunks(4).map(|p| p[3] as u32).sum();
            assert!(ink > 255 * 6, "{sym:?} draws something");
            assert_eq!(b[3], 0, "{sym:?} top-left corner is clear");
        }
    }

    #[test]
    fn distances() {
        let s = Shape::Circle { cx: 0.0, cy: 0.0, r: 2.0 };
        assert!((s.dist(3.0, 0.0) - 1.0).abs() < 1e-5);
        let r = Shape::RoundRect { x0: 0.0, y0: 0.0, x1: 10.0, y1: 10.0, r: 0.0 };
        assert!((r.dist(5.0, 5.0) + 5.0).abs() < 1e-5);
        assert!((r.dist(12.0, 5.0) - 2.0).abs() < 1e-5);
        let m = Shape::Minus(std::boxed::Box::new(r), std::boxed::Box::new(s));
        assert!(m.dist(0.5, 0.5) > 0.0);
    }
}
