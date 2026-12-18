//! Colours: light, dark and high-contrast palettes, the accent colour, and
//! the system's theme preferences.

use seek_core::art::brand;
use seek_core::settings::{Settings, Theme};
use windows_sys::Win32::Graphics::Dwm::DwmGetColorizationColor;
use windows_sys::Win32::Graphics::Gdi::{COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_HOTLIGHT, COLOR_WINDOW, COLOR_WINDOWTEXT, GetSysColor};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW};

use crate::util::w;

/// Colours as 0xRRGGBB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub dark: bool,
    pub high_contrast: bool,
    pub bg: u32,
    pub border: u32,
    pub divider: u32,
    pub text: u32,
    pub subtext: u32,
    pub hint: u32,
    pub accent: u32,
    /// Matched characters in titles.
    pub mark: u32,
    pub sel_bg: u32,
    pub sel_text: u32,
    pub sel_subtext: u32,
    pub hover_bg: u32,
    pub tile: u32,
    pub tile_ink: u32,
    pub key_bg: u32,
    pub error: u32,
}

fn reg_dword(path: &str, name: &str) -> Option<u32> {
    let (p, n) = (w(path), w(name));
    let mut v = 0u32;
    let mut len = 4u32;
    // SAFETY: valid NUL-terminated strings and out buffers of the stated size.
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, p.as_ptr(), n.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&mut v as *mut u32).cast(), &mut len) };
    (r == 0).then_some(v)
}

const PERSONALIZE: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";

/// True when apps should use dark mode (Settings › Personalisation › Colours).
pub fn system_apps_dark() -> bool {
    reg_dword(PERSONALIZE, "AppsUseLightTheme") == Some(0)
}

/// True when the taskbar uses dark mode (for the tray icon).
pub fn taskbar_dark() -> bool {
    reg_dword(PERSONALIZE, "SystemUsesLightTheme") != Some(1)
}

/// True when a high-contrast theme is active.
pub fn high_contrast() -> bool {
    let mut hc = HIGHCONTRASTW { cbSize: size_of::<HIGHCONTRASTW>() as u32, dwFlags: 0, lpszDefaultScheme: std::ptr::null_mut() };
    // SAFETY: correctly sized struct.
    let ok = unsafe { SystemParametersInfoW(SPI_GETHIGHCONTRAST, hc.cbSize, (&mut hc as *mut HIGHCONTRASTW).cast(), 0) };
    ok != 0 && hc.dwFlags & HCF_HIGHCONTRASTON != 0
}

/// The system accent colour (0xRRGGBB), if available.
pub fn system_accent() -> Option<u32> {
    // AccentColor is stored as 0xAABBGGRR.
    if let Some(abgr) = reg_dword("Software\\Microsoft\\Windows\\DWM", "AccentColor") {
        return Some(((abgr & 0xFF) << 16) | (abgr & 0xFF00) | ((abgr >> 16) & 0xFF));
    }
    let (mut c, mut opaque) = (0u32, 0i32);
    // SAFETY: valid out pointers.
    let hr = unsafe { DwmGetColorizationColor(&mut c, &mut opaque) };
    (hr >= 0).then_some(c & 0xFF_FFFF)
}

fn chan(c: u32, s: u32) -> f32 {
    ((c >> s) & 255) as f32 / 255.0
}

fn lin(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

/// WCAG relative luminance.
pub fn luminance(c: u32) -> f32 {
    0.2126 * lin(chan(c, 16)) + 0.7152 * lin(chan(c, 8)) + 0.0722 * lin(chan(c, 0))
}

/// WCAG contrast ratio.
pub fn contrast(a: u32, b: u32) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// Mixes `a` towards `b` by `t` (0..=1).
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let m = |s: u32| -> u32 {
        let (x, y) = (chan(a, s), chan(b, s));
        (((x + (y - x) * t) * 255.0).round().clamp(0.0, 255.0) as u32) << s
    };
    m(16) | m(8) | m(0)
}

/// Adjusts `c` until it reaches `ratio` contrast against `bg`.
fn ensure_contrast(c: u32, bg: u32, ratio: f32) -> u32 {
    let target = if luminance(bg) > 0.4 { 0x000000 } else { 0xFFFFFF };
    let mut t = 0.0;
    let mut out = c;
    while contrast(out, bg) < ratio && t < 1.0 {
        t += 0.05;
        out = mix(c, target, t);
    }
    out
}

/// Whether the UI should be dark for these settings.
pub fn is_dark(s: &Settings) -> bool {
    match s.theme {
        Theme::Light => false,
        Theme::Dark => true,
        Theme::System => system_apps_dark(),
    }
}

/// Builds the palette for the current settings and system state.
pub fn palette(s: &Settings) -> Palette {
    if high_contrast() {
        let sys = |i| {
            // SAFETY: GetSysColor has no preconditions.
            let c = unsafe { GetSysColor(i) };
            ((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF)
        };
        let (bg, text, hl, hlt, gray, link) =
            (sys(COLOR_WINDOW), sys(COLOR_WINDOWTEXT), sys(COLOR_HIGHLIGHT), sys(COLOR_HIGHLIGHTTEXT), sys(COLOR_GRAYTEXT), sys(COLOR_HOTLIGHT));
        return Palette {
            dark: luminance(bg) < 0.4,
            high_contrast: true,
            bg,
            border: text,
            divider: text,
            text,
            subtext: text,
            hint: gray,
            accent: link,
            mark: link,
            sel_bg: hl,
            sel_text: hlt,
            sel_subtext: hlt,
            hover_bg: bg,
            tile: bg,
            tile_ink: text,
            key_bg: bg,
            error: text,
        };
    }
    let dark = is_dark(s);
    let bg = if dark { 0x1C1E24 } else { 0xFBFBFD };
    let base_accent = s.accent.or_else(system_accent).unwrap_or(if dark { brand::ACCENT_DARK } else { brand::ACCENT_LIGHT });
    let accent = ensure_contrast(base_accent, bg, 4.5);
    let text = if dark { 0xECEEF3 } else { 0x1B1F2A };
    let sel_bg = mix(bg, accent, if dark { 0.22 } else { 0.12 });
    Palette {
        dark,
        high_contrast: false,
        bg,
        border: if dark { 0x353A45 } else { 0xD5D9E1 },
        divider: if dark { 0x2A2E37 } else { 0xE9EBF0 },
        text,
        subtext: if dark { 0x9AA1AE } else { 0x5D6472 },
        hint: if dark { 0x7C8391 } else { 0x7A808C },
        accent,
        mark: ensure_contrast(accent, sel_bg, 4.5),
        sel_bg,
        sel_text: text,
        sel_subtext: if dark { 0xB7BDC8 } else { 0x4A5160 },
        hover_bg: mix(bg, text, if dark { 0.06 } else { 0.04 }),
        tile: mix(bg, accent, if dark { 0.28 } else { 0.14 }),
        tile_ink: ensure_contrast(accent, mix(bg, accent, if dark { 0.28 } else { 0.14 }), 3.0),
        key_bg: mix(bg, text, if dark { 0.10 } else { 0.07 }),
        error: if dark { 0xFF8A80 } else { 0xC42B1C },
    }
}

/// COLORREF (0x00BBGGRR) from 0xRRGGBB.
#[inline]
pub fn cref(c: u32) -> u32 {
    ((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_math() {
        assert!((contrast(0x000000, 0xFFFFFF) - 21.0).abs() < 0.01);
        assert!(ensure_contrast(0xFFFF00, 0xFFFFFF, 4.5) != 0xFFFF00);
        assert!(contrast(ensure_contrast(0xFFFF00, 0xFFFFFF, 4.5), 0xFFFFFF) >= 4.5);
        assert_eq!(mix(0x000000, 0xFFFFFF, 0.5), 0x808080);
        assert_eq!(cref(0x112233), 0x332211);
    }

    #[test]
    fn palettes_meet_contrast() {
        for theme in [Theme::Light, Theme::Dark] {
            let s = Settings { theme, accent: Some(0x2F5BEA), ..Settings::default() };
            let p = palette(&s);
            if p.high_contrast {
                return; // machine-dependent
            }
            assert!(contrast(p.text, p.bg) >= 7.0);
            assert!(contrast(p.subtext, p.bg) >= 4.5);
            assert!(contrast(p.sel_text, p.sel_bg) >= 4.5);
            assert!(contrast(p.mark, p.sel_bg) >= 4.5);
            assert!(contrast(p.accent, p.bg) >= 4.5);
        }
    }
}
