//! Generates Seek's icon assets from the official logo.
//!
//! ```text
//! cargo run -p icongen -- <output-dir> <logo.bgra> <width> <height>
//! ```
//!
//! The logo arrives as raw top-down BGRA pixels (`scripts/brand.ps1`
//! decodes `assets/brand/seek-logo-source.webp` with Windows' codecs).
//! Writes `seek.ico` (app, tray, Start menu and installer icon),
//! `seek-256.png`, `seek-64.png`, `brand/seek-logo.png` (transparent
//! master) and the installer wizard images. The output is deterministic.

mod logo;

use logo::Master;
use seek_core::art::{Canvas, Paint, Rgba, Shape};
use std::io::Write;
use std::path::PathBuf;

/// CRC-32 (IEEE) as used by PNG.
fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, t) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
        *t = c;
    }
    let mut c = !0u32;
    for &b in data {
        c = table[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    !c
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &x in data {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

struct BitWriter {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl BitWriter {
    /// Writes `len` bits of `v`, least significant first.
    fn bits(&mut self, v: u32, len: u32) {
        self.acc |= (v as u64) << self.n;
        self.n += len;
        while self.n >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }

    /// Writes a Huffman code (most significant bit first).
    fn code(&mut self, code: u32, len: u32) {
        let mut r = 0;
        for i in 0..len {
            r |= ((code >> i) & 1) << (len - 1 - i);
        }
        self.bits(r, len);
    }

    fn finish(mut self) -> Vec<u8> {
        if self.n > 0 {
            self.out.push(self.acc as u8);
        }
        self.out
    }
}

const LEN_BASE: [u32; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEN_EXTRA: [u32; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE: [u32; 30] =
    [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
const DIST_EXTRA: [u32; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

/// Fixed-Huffman literal/length symbol.
fn lit(w: &mut BitWriter, sym: u32) {
    match sym {
        0..=143 => w.code(0x30 + sym, 8),
        144..=255 => w.code(0x190 + sym - 144, 9),
        256..=279 => w.code(sym - 256, 7),
        _ => w.code(0xC0 + sym - 280, 8),
    }
}

/// Raw deflate: greedy LZ77 (hash chains, 32 KiB window) with the fixed
/// Huffman code (RFC 1951). Simple, deterministic, and compresses the flat
/// artwork to a few percent of its size.
fn deflate(data: &[u8]) -> Vec<u8> {
    const WINDOW: usize = 32_768;
    let mut w = BitWriter { out: Vec::new(), acc: 0, n: 0 };
    w.bits(1, 1); // final block
    w.bits(1, 2); // fixed Huffman
    let mut head = vec![usize::MAX; 1 << 15];
    let mut prev = vec![usize::MAX; data.len()];
    let hash = |i: usize| -> usize { ((data[i] as usize) << 10 ^ (data[i + 1] as usize) << 5 ^ data[i + 2] as usize) & 0x7FFF };
    let mut i = 0;
    while i < data.len() {
        let mut best_len = 0;
        let mut best_dist = 0;
        if i + 3 <= data.len() {
            let h = hash(i);
            let mut cand = head[h];
            let mut chain = 0;
            while cand != usize::MAX && i - cand <= WINDOW && chain < 96 {
                let max = (data.len() - i).min(258);
                let mut l = 0;
                while l < max && data[cand + l] == data[i + l] {
                    l += 1;
                }
                if l > best_len {
                    best_len = l;
                    best_dist = i - cand;
                    if l == max {
                        break;
                    }
                }
                cand = prev[cand];
                chain += 1;
            }
        }
        let step = if best_len >= 3 {
            let li = LEN_BASE.iter().rposition(|&b| b as usize <= best_len).unwrap_or(0);
            lit(&mut w, 257 + li as u32);
            w.bits(best_len as u32 - LEN_BASE[li], LEN_EXTRA[li]);
            let di = DIST_BASE.iter().rposition(|&b| b as usize <= best_dist).unwrap_or(0);
            w.code(di as u32, 5);
            w.bits(best_dist as u32 - DIST_BASE[di], DIST_EXTRA[di]);
            best_len
        } else {
            lit(&mut w, data[i] as u32);
            1
        };
        #[allow(clippy::needless_range_loop)] // `j` indexes data, prev and the hash
        for j in i..i + step {
            if j + 3 <= data.len() {
                let h = hash(j);
                prev[j] = head[h];
                head[h] = j;
            }
        }
        i += step;
    }
    lit(&mut w, 256);
    w.finish()
}

fn zlib(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    out.extend_from_slice(&deflate(data));
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

/// PNG row filtering: per row, the filter (None, Sub, Up, Paeth) with the
/// smallest sum of absolute residuals.
fn filter_rows(rgba: &[u8], w: usize) -> Vec<u8> {
    let stride = w * 4;
    let mut out = Vec::with_capacity(rgba.len() + rgba.len() / stride);
    let zero = vec![0u8; stride];
    for (y, row) in rgba.chunks(stride).enumerate() {
        let up = if y == 0 { &zero[..] } else { &rgba[(y - 1) * stride..y * stride] };
        let paeth = |a: u8, b: u8, c: u8| -> u8 {
            let p = a as i16 + b as i16 - c as i16;
            let (pa, pb, pc) = ((p - a as i16).abs(), (p - b as i16).abs(), (p - c as i16).abs());
            if pa <= pb && pa <= pc {
                a
            } else if pb <= pc {
                b
            } else {
                c
            }
        };
        let mut best: Option<(u64, u8, Vec<u8>)> = None;
        for f in 0..5u8 {
            if f == 3 {
                continue; // Average: rarely better here.
            }
            let mut r = Vec::with_capacity(stride);
            for x in 0..stride {
                let a = if x >= 4 { row[x - 4] } else { 0 };
                let b = up[x];
                let c = if x >= 4 { up[x - 4] } else { 0 };
                let pred = match f {
                    0 => 0,
                    1 => a,
                    2 => b,
                    _ => paeth(a, b, c),
                };
                r.push(row[x].wrapping_sub(pred));
            }
            let cost: u64 = r.iter().map(|&v| (v as i8).unsigned_abs() as u64).sum();
            if best.as_ref().is_none_or(|b| cost < b.0) {
                best = Some((cost, f, r));
            }
        }
        let (_, f, r) = best.expect("filters");
        out.push(f);
        out.extend_from_slice(&r);
    }
    out
}

fn png(c: &Canvas) -> Vec<u8> {
    let rgba = c.to_rgba_straight();
    let raw = filter_rows(&rgba, c.w);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8], body: &[u8]| {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        let mut crc_in = kind.to_vec();
        crc_in.extend_from_slice(body);
        out.extend_from_slice(&crc_in);
        out.extend_from_slice(&crc32(&crc_in).to_be_bytes());
    };
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(c.w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(c.h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &zlib(&raw));
    chunk(b"IEND", &[]);
    out
}

/// 32-bit BMP icon image (BITMAPINFOHEADER + bottom-up BGRA + AND mask).
fn dib(c: &Canvas) -> Vec<u8> {
    let (w, h) = (c.w, c.h);
    let straight = c.to_rgba_straight();
    let mut out = Vec::new();
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&((h * 2) as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0u8; 24]); // compression .. clr_important
    for y in (0..h).rev() {
        for x in 0..w {
            let p = &straight[(y * w + x) * 4..(y * w + x) * 4 + 4];
            out.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    }
    // AND mask: 1 bit per pixel, rows padded to 32 bits; set where fully
    // transparent (ignored by Windows for 32-bit images but kept correct).
    let stride = w.div_ceil(32) * 4;
    for y in (0..h).rev() {
        let mut row = vec![0u8; stride];
        for x in 0..w {
            if straight[(y * w + x) * 4 + 3] == 0 {
                row[x / 8] |= 0x80 >> (x % 8);
            }
        }
        out.extend_from_slice(&row);
    }
    out
}

fn ico(images: &[Canvas]) -> Vec<u8> {
    let blobs: Vec<Vec<u8>> = images.iter().map(|c| if c.w >= 256 { png(c) } else { dib(c) }).collect();
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len();
    for (c, b) in images.iter().zip(&blobs) {
        let dim = |v: usize| if v >= 256 { 0u8 } else { v as u8 };
        out.extend_from_slice(&[dim(c.w), dim(c.h), 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(b.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += b.len();
    }
    for b in blobs {
        out.extend_from_slice(&b);
    }
    out
}

/// 24-bit bottom-up BMP (installer wizard images); `c` must be opaque.
fn bmp(c: &Canvas) -> Vec<u8> {
    let rgba = c.to_rgba_straight();
    let row = (c.w * 3).div_ceil(4) * 4;
    let size = 54 + row * c.h;
    let mut v = Vec::with_capacity(size);
    v.extend_from_slice(b"BM");
    v.extend_from_slice(&(size as u32).to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes());
    v.extend_from_slice(&54u32.to_le_bytes());
    v.extend_from_slice(&40u32.to_le_bytes());
    v.extend_from_slice(&(c.w as i32).to_le_bytes());
    v.extend_from_slice(&(c.h as i32).to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&24u16.to_le_bytes());
    v.extend_from_slice(&[0u8; 24]);
    for y in (0..c.h).rev() {
        let start = v.len();
        for x in 0..c.w {
            let p = &rgba[(y * c.w + x) * 4..][..4];
            v.extend_from_slice(&[p[2], p[1], p[0]]);
        }
        v.resize(start + row, 0);
    }
    v
}

/// Installer side image: the logo on a quiet light panel.
fn wizard_large(m: &Master, w: usize, h: usize) -> Canvas {
    let mut c = Canvas::new(w, h);
    let (fw, fh) = (w as f32, h as f32);
    c.fill(
        &Shape::RoundRect { x0: -1.0, y0: -1.0, x1: fw + 1.0, y1: fh + 1.0, r: 0.0 },
        Paint::Linear { p0: (0.0, 0.0), p1: (0.0, fh), c0: Rgba::hex(0xFFFFFF), c1: Rgba::hex(0xEEF3FF) },
    );
    let s = (fw * 0.56) as usize;
    c.draw(&m.render(s, 0.0), (w - s) / 2, (h as f32 * 0.30) as usize);
    c
}

/// Installer header image: the logo on white.
fn wizard_small(m: &Master, s: usize) -> Canvas {
    let mut c = Canvas::new(s, s);
    let f = s as f32;
    c.fill(&Shape::RoundRect { x0: -1.0, y0: -1.0, x1: f + 1.0, y1: f + 1.0, r: 0.0 }, Paint::Solid(Rgba::hex(0xFFFFFF)));
    c.draw(&m.render(s, 0.08), 0, 0);
    c
}

/// Icon margin: small sizes use (almost) the full square so the mark stays
/// legible in the tray; larger ones breathe like other Windows app icons.
fn margin(size: usize) -> f32 {
    match size {
        0..=24 => 0.0,
        25..=48 => 0.03,
        _ => 0.05,
    }
}

fn write(path: PathBuf, bytes: &[u8]) {
    let mut f = std::fs::File::create(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    f.write_all(bytes).expect("write");
    println!("wrote {} ({} bytes)", path.display(), bytes.len());
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dir, raw, w, h] = <[String; 4]>::try_from(args).unwrap_or_else(|_| {
        eprintln!("usage: icongen <output-dir> <logo.bgra> <width> <height>  (see scripts/brand.ps1)");
        std::process::exit(2);
    });
    let dir = PathBuf::from(dir);
    let (w, h): (usize, usize) = (w.parse().expect("width"), h.parse().expect("height"));
    let bytes = std::fs::read(&raw).unwrap_or_else(|e| panic!("{raw}: {e}"));
    let m = logo::matte(&bytes, w, h);
    println!("logo bbox {:?}; lens colours: top-right #{:06X}, bottom-left #{:06X}", m.bbox, m.sample(0.6, 0.05, 0.9, 0.25), m.sample(0.05, 0.55, 0.3, 0.8));
    std::fs::create_dir_all(dir.join("brand")).expect("create output directory");
    let app: Vec<Canvas> = [16, 20, 24, 32, 40, 48, 64, 96, 256].iter().map(|&s| m.render(s, margin(s))).collect();
    write(dir.join("seek.ico"), &ico(&app));
    write(dir.join("seek-256.png"), &png(&m.render(256, margin(256))));
    write(dir.join("seek-64.png"), &png(&m.render(64, margin(64))));
    write(dir.join("brand").join("seek-logo.png"), &png(&m.render(1024, 0.04)));
    // Inno Setup wizard images at 100 %, 150 % and 200 % scale.
    for (k, (w, h, s)) in [(164, 314, 55), (246, 471, 83), (328, 628, 110)].into_iter().enumerate() {
        let scale = [100, 150, 200][k];
        write(dir.join(format!("wizard-large-{scale}.bmp")), &bmp(&wizard_large(&m, w, h)));
        write(dir.join(format!("wizard-small-{scale}.bmp")), &bmp(&wizard_small(&m, s)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_and_adler_known_values() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }

    #[test]
    fn ico_header_is_consistent() {
        let images = vec![seek_core::art::mark(16, 0x0F52E8), seek_core::art::mark(256, 0x0F52E8)];
        let b = ico(&images);
        assert_eq!(&b[..6], &[0, 0, 1, 0, 2, 0]);
        let size0 = u32::from_le_bytes(b[14..18].try_into().unwrap()) as usize;
        let off0 = u32::from_le_bytes(b[18..22].try_into().unwrap()) as usize;
        assert_eq!(off0, 6 + 32);
        let off1 = u32::from_le_bytes(b[34..38].try_into().unwrap()) as usize;
        assert_eq!(off1, off0 + size0);
        assert_eq!(&b[off1..off1 + 8], b"\x89PNG\r\n\x1a\n");
    }
}
