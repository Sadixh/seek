//! Off-screen drawing: a 32-bit DIB back buffer with anti-aliased shapes,
//! premultiplied image compositing, and GDI (ClearType) text.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::{RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::*;

use crate::theme::cref;
use crate::util::w;

/// A DIB section selected into a memory DC.
pub struct Canvas {
    pub dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    pub w: i32,
    pub h: i32,
}

impl Canvas {
    /// Creates a canvas (at least 1×1).
    pub fn new(w: i32, h: i32) -> Option<Canvas> {
        let (w, h) = (w.max(1), h.max(1));
        // SAFETY: standard DIB-section creation; all handles are checked and
        // released in Drop.
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w;
            bi.bmiHeader.biHeight = -h; // top-down
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if bmp.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bmp);
            SetBkMode(dc, TRANSPARENT as i32);
            Some(Canvas { dc, bmp, old, bits: bits.cast(), w, h })
        }
    }

    /// Pixel buffer (0x00RRGGBB / premultiplied BGRA), after flushing GDI.
    fn pixels(&mut self) -> &mut [u32] {
        // SAFETY: GDI must finish pending drawing before direct access; the
        // DIB has w*h 32-bit pixels and lives as long as `self`.
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize)
        }
    }

    /// Fills a rectangle with an opaque colour.
    pub fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32) {
        let (cw, ch) = (self.w, self.h);
        let (x0, y0, x1, y1) = (x.max(0), y.max(0), (x + w).min(cw), (y + h).min(ch));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let px = self.pixels();
        let v = 0xFF00_0000 | rgb;
        for yy in y0..y1 {
            px[(yy * cw + x0) as usize..(yy * cw + x1) as usize].fill(v);
        }
    }

    /// Anti-aliased rounded rectangle (`alpha` 0..=1) blended over the
    /// canvas. Coordinates are in pixels and may be fractional.
    #[allow(clippy::too_many_arguments)]
    pub fn round_rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, rgb: u32, alpha: f32) {
        self.shape(x, y, w, h, rgb, alpha, |px, py| sd_round_rect(px, py, x, y, x + w, y + h, r));
    }

    /// Anti-aliased rounded-rectangle outline of width `t`.
    #[allow(clippy::too_many_arguments)]
    pub fn round_rect_outline(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, t: f32, rgb: u32, alpha: f32) {
        let (ix, iy) = (x + t * 0.5, y + t * 0.5);
        let (iw, ih) = (w - t, h - t);
        self.shape(x - 1.0, y - 1.0, w + 2.0, h + 2.0, rgb, alpha, |px, py| {
            sd_round_rect(px, py, ix, iy, ix + iw, iy + ih, (r - t * 0.5).max(0.0)).abs() - t * 0.5
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn shape(&mut self, x: f32, y: f32, w: f32, h: f32, rgb: u32, alpha: f32, dist: impl Fn(f32, f32) -> f32) {
        let (cw, ch) = (self.w, self.h);
        let x0 = (x.floor() as i32 - 1).max(0);
        let y0 = (y.floor() as i32 - 1).max(0);
        let x1 = ((x + w).ceil() as i32 + 1).min(cw);
        let y1 = ((y + h).ceil() as i32 + 1).min(ch);
        let px = self.pixels();
        let (sr, sg, sb) = (((rgb >> 16) & 255) as f32, ((rgb >> 8) & 255) as f32, (rgb & 255) as f32);
        for yy in y0..y1 {
            for xx in x0..x1 {
                let cov = (0.5 - dist(xx as f32 + 0.5, yy as f32 + 0.5)).clamp(0.0, 1.0) * alpha;
                if cov <= 0.0 {
                    continue;
                }
                let d = &mut px[(yy * cw + xx) as usize];
                let (dr, dg, db) = (((*d >> 16) & 255) as f32, ((*d >> 8) & 255) as f32, (*d & 255) as f32);
                let r = (dr + (sr - dr) * cov).round() as u32;
                let g = (dg + (sg - dg) * cov).round() as u32;
                let b = (db + (sb - db) * cov).round() as u32;
                *d = 0xFF00_0000 | (r << 16) | (g << 8) | b;
            }
        }
    }

    /// Composites a premultiplied BGRA image (top-down) at (x, y).
    pub fn blit(&mut self, x: i32, y: i32, iw: i32, ih: i32, bgra: &[u8]) {
        if bgra.len() < (iw * ih * 4) as usize {
            return;
        }
        let (cw, ch) = (self.w, self.h);
        let px = self.pixels();
        for j in 0..ih {
            let yy = y + j;
            if yy < 0 || yy >= ch {
                continue;
            }
            for i in 0..iw {
                let xx = x + i;
                if xx < 0 || xx >= cw {
                    continue;
                }
                let s = &bgra[((j * iw + i) * 4) as usize..((j * iw + i) * 4 + 4) as usize];
                let a = s[3] as u32;
                if a == 0 {
                    continue;
                }
                let d = &mut px[(yy * cw + xx) as usize];
                let inv = 255 - a;
                let blend = |sc: u8, dc: u32| -> u32 { (sc as u32 + (dc * inv + 127) / 255).min(255) };
                let b = blend(s[0], *d & 255);
                let g = blend(s[1], (*d >> 8) & 255);
                let r = blend(s[2], (*d >> 16) & 255);
                *d = 0xFF00_0000 | (r << 16) | (g << 8) | b;
            }
        }
    }

    /// Copies the canvas to `dc` at (x, y).
    pub fn present(&self, dc: HDC, x: i32, y: i32) {
        // SAFETY: both DCs are valid for the call.
        unsafe {
            BitBlt(dc, x, y, self.w, self.h, self.dc, 0, 0, SRCCOPY);
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: handles were created in `new` and are released once.
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}

fn sd_round_rect(px: f32, py: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> f32 {
    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;
    let hx = (x1 - x0) * 0.5;
    let hy = (y1 - y0) * 0.5;
    let r = r.min(hx).min(hy).max(0.0);
    let qx = (px - cx).abs() - (hx - r);
    let qy = (py - cy).abs() - (hy - r);
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r
}

/// A GDI font.
pub struct Font {
    pub h: HFONT,
    pub px: i32,
}

impl Font {
    /// Creates a font `size` pixels high (cell height) with `weight`
    /// (400 normal, 600 semibold).
    pub fn new(face: &str, size: i32, weight: i32) -> Font {
        let f = w(face);
        // SAFETY: valid face string; the handle is deleted in Drop.
        let h = unsafe {
            CreateFontW(
                -size.max(6),
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                CLEARTYPE_QUALITY as u32,
                (DEFAULT_PITCH | FF_DONTCARE) as u32,
                f.as_ptr(),
            )
        };
        Font { h, px: size }
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        // SAFETY: handle owned by this value.
        unsafe {
            DeleteObject(self.h);
        }
    }
}

/// Picks the best available UI font face.
pub fn ui_face() -> &'static str {
    static FACE: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    FACE.get_or_init(|| if font_exists("Segoe UI Variable Text") { "Segoe UI Variable Text" } else { "Segoe UI" })
}

/// Display face for large text (the query, page titles).
pub fn display_face() -> &'static str {
    static FACE: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    FACE.get_or_init(|| if font_exists("Segoe UI Variable Display") { "Segoe UI Variable Display" } else { ui_face() })
}

fn font_exists(face: &str) -> bool {
    let f = Font::new(face, 12, 400);
    let mut buf = [0u16; 64];
    // SAFETY: memory DC used only to query the realised face name.
    unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        let old = SelectObject(dc, f.h);
        let n = GetTextFaceW(dc, buf.len() as i32, buf.as_mut_ptr());
        SelectObject(dc, old);
        DeleteDC(dc);
        n > 0 && crate::util::from_wide(&buf).eq_ignore_ascii_case(face)
    }
}

/// Text measurement and drawing on a DC.
pub struct Text<'a> {
    pub dc: HDC,
    pub font: &'a Font,
}

impl Text<'_> {
    fn select(&self) -> HGDIOBJ {
        // SAFETY: valid DC and font.
        unsafe { SelectObject(self.dc, self.font.h) }
    }

    /// Width of `s` in pixels.
    pub fn width(&self, s: &[u16]) -> i32 {
        let old = self.select();
        let mut sz = SIZE { cx: 0, cy: 0 };
        // SAFETY: valid buffer and length.
        unsafe {
            GetTextExtentPoint32W(self.dc, s.as_ptr(), s.len() as i32, &mut sz);
            SelectObject(self.dc, old);
        }
        sz.cx
    }

    /// Line height in pixels.
    pub fn line_height(&self) -> i32 {
        let old = self.select();
        // SAFETY: valid DC; TEXTMETRICW is plain data.
        unsafe {
            let mut tm: TEXTMETRICW = std::mem::zeroed();
            GetTextMetricsW(self.dc, &mut tm);
            SelectObject(self.dc, old);
            tm.tmHeight
        }
    }

    /// Number of UTF-16 units of `s` that fit in `max` pixels.
    pub fn fit(&self, s: &[u16], max: i32) -> usize {
        let old = self.select();
        let mut n = 0i32;
        let mut sz = SIZE { cx: 0, cy: 0 };
        // SAFETY: valid buffer; `n` receives the fitting count.
        unsafe {
            GetTextExtentExPointW(self.dc, s.as_ptr(), s.len() as i32, max.max(0), &mut n, std::ptr::null_mut(), &mut sz);
            SelectObject(self.dc, old);
        }
        let mut n = (n.max(0) as usize).min(s.len());
        // Do not split a surrogate pair.
        if n > 0 && n < s.len() && (0xD800..0xDC00).contains(&s[n - 1]) {
            n -= 1;
        }
        n
    }

    /// Draws `s` at (x, y) (top of the line) in `rgb`.
    pub fn draw(&self, s: &[u16], x: i32, y: i32, rgb: u32) {
        let old = self.select();
        // SAFETY: valid buffer and DC.
        unsafe {
            SetTextColor(self.dc, cref(rgb));
            ExtTextOutW(self.dc, x, y, 0, std::ptr::null(), s.as_ptr(), s.len() as u32, std::ptr::null());
            SelectObject(self.dc, old);
        }
    }

    /// Draws text into a rectangle with DrawTextW flags (e.g. path
    /// ellipsis), vertically centred on one line.
    pub fn draw_in(&self, s: &str, rc: RECT, rgb: u32, flags: u32) {
        let mut b: Vec<u16> = s.encode_utf16().collect();
        let mut rc = rc;
        let old = self.select();
        // SAFETY: valid buffer, rectangle and DC.
        unsafe {
            SetTextColor(self.dc, cref(rgb));
            DrawTextW(self.dc, b.as_mut_ptr(), b.len() as i32, &mut rc, flags | DT_SINGLELINE | DT_NOPREFIX | DT_VCENTER);
            SelectObject(self.dc, old);
        }
    }
}

/// UTF-16 index for a UTF-8 byte offset in `s`.
pub fn utf16_index(s: &str, byte: usize) -> usize {
    s[..byte.min(s.len())].encode_utf16().count()
}

/// Draws `title` at (x, y) within `max` pixels: ranges in `marks` (UTF-8
/// byte offsets) use `mark_font` and `mark_rgb`; overflowing text ends in
/// an ellipsis. Returns the drawn width.
#[allow(clippy::too_many_arguments)]
pub fn draw_marked(dc: HDC, title: &str, marks: &[(u32, u32)], x: i32, y: i32, max: i32, font: &Font, mark_font: &Font, rgb: u32, mark_rgb: u32) -> i32 {
    let text: Vec<u16> = title.encode_utf16().collect();
    // Segments: (start, end, marked) in UTF-16 units.
    let mut segs: Vec<(usize, usize, bool)> = Vec::new();
    let mut pos = 0;
    for &(a, b) in marks {
        let (a, b) = (utf16_index(title, a as usize), utf16_index(title, b as usize));
        if a < pos || a >= b || b > text.len() {
            continue;
        }
        if a > pos {
            segs.push((pos, a, false));
        }
        segs.push((a, b, true));
        pos = b;
    }
    if pos < text.len() {
        segs.push((pos, text.len(), false));
    }
    let t_norm = Text { dc, font };
    let t_mark = Text { dc, font: mark_font };
    let total: i32 = segs.iter().map(|&(a, b, m)| if m { t_mark.width(&text[a..b]) } else { t_norm.width(&text[a..b]) }).sum();
    let ell: Vec<u16> = "…".encode_utf16().collect();
    let limit = if total > max { max - t_norm.width(&ell) } else { max };
    let mut cx = x;
    for (a, b, m) in segs {
        let t = if m { &t_mark } else { &t_norm };
        let part = &text[a..b];
        let room = x + limit - cx;
        if room <= 0 {
            break;
        }
        let wdt = t.width(part);
        if wdt <= room {
            t.draw(part, cx, y, if m { mark_rgb } else { rgb });
            cx += wdt;
        } else {
            let n = t.fit(part, room);
            t.draw(&part[..n], cx, y, if m { mark_rgb } else { rgb });
            cx += t.width(&part[..n]);
            break;
        }
    }
    if total > max {
        t_norm.draw(&ell, cx, y, rgb);
        cx += t_norm.width(&ell);
    }
    cx - x
}
