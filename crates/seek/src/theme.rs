//! Colours: light, dark and high-contrast palettes, the accent colour, and
//! the system's theme preferences.

use seek_core::art::brand;
use seek_core::settings::{Accent, Settings, Theme};
use windows_sys::Win32::Graphics::Dwm::DwmGetColorizationColor;
use windows_sys::Win32::Graphics::Gdi::{
    COLOR_BTNFACE, COLOR_BTNTEXT, COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_HOTLIGHT, COLOR_WINDOW, COLOR_WINDOWTEXT, GetSysColor,
};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW};
use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW};

use crate::util::w;

/// Colours as 0xRRGGBB. One palette drives every surface (launcher,
/// widget, settings, dialogs) so they always match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub dark: bool,
    pub high_contrast: bool,
    /// Main surface: launcher, widget, settings content.
    pub bg: u32,
    /// Recessed surface: settings sidebar and title bar, launcher footer.
    pub base: u32,
    /// Window outline.
    pub border: u32,
    pub divider: u32,
    pub text: u32,
    pub subtext: u32,
    /// Quiet text (key hints, placeholders); still 4.5:1 on `bg`.
    pub hint: u32,
    /// Accent for text and icons on `bg`.
    pub accent: u32,
    /// Filled accent (switches, primary buttons, selection markers).
    pub accent_fill: u32,
    /// Text and ink on `accent_fill`.
    pub on_accent: u32,
    pub sel_bg: u32,
    pub sel_text: u32,
    pub sel_subtext: u32,
    pub hover_bg: u32,
    pub press_bg: u32,
    /// Glyph tile background and ink.
    pub tile: u32,
    pub tile_ink: u32,
    /// Key caps.
    pub key_bg: u32,
    pub key_text: u32,
    /// Input fields and buttons.
    pub field: u32,
    pub field_border: u32,
    pub field_hover: u32,
    /// Off switch outline and knob.
    pub switch_off: u32,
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

/// The Windows build number (0 if unknown).
fn windows_build() -> u32 {
    let (key, name) = (w("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"), w("CurrentBuildNumber"));
    let mut buf = [0u16; 16];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: bounded string read into our buffer.
    let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len) };
    if r != 0 {
        return 0;
    }
    String::from_utf16_lossy(&buf[..(len as usize / 2).min(buf.len())]).trim_end_matches('\0').parse().unwrap_or(0)
}

/// Makes popup menus (tray and context menus) follow Seek's theme.
///
/// Windows has no public switch for dark menus in Win32 apps; this uses
/// uxtheme's app-mode export (ordinal 135, `SetPreferredAppMode`, and 136,
/// `FlushMenuThemes`), the mechanism Windows' own apps use, available
/// since Windows 10 1903 (build 18362). On older builds, or if the exports
/// are missing, menus simply stay in the system style. It changes nothing
/// outside this process.
pub fn set_menu_mode(dark: bool, high_contrast: bool) {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
    if windows_build() < 18362 {
        return;
    }
    let name = w("uxtheme.dll");
    // SAFETY: loads a system DLL from System32 only; the exports are
    // called with their documented-by-use signatures (int -> int, void).
    unsafe {
        let mut lib = GetModuleHandleW(name.as_ptr());
        if lib.is_null() {
            lib = LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        }
        if lib.is_null() {
            return;
        }
        // 0 = default, 2 = force dark, 3 = force light.
        let mode = if high_contrast {
            0
        } else if dark {
            2
        } else {
            3
        };
        if let Some(f) = GetProcAddress(lib, 135usize as *const u8) {
            let f: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(f);
            f(mode);
        }
        if let Some(f) = GetProcAddress(lib, 136usize as *const u8) {
            let f: unsafe extern "system" fn() = std::mem::transmute(f);
            f();
        }
    }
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

/// The accent colour chosen in settings (before contrast adjustment).
pub fn base_accent(s: &Settings, dark: bool) -> u32 {
    match s.accent {
        Accent::Custom(c) => c,
        Accent::System => system_accent().unwrap_or(if dark { brand::ACCENT_DARK } else { brand::ACCENT_LIGHT }),
        Accent::Seek => {
            if dark {
                brand::ACCENT_DARK
            } else {
                brand::ACCENT_LIGHT
            }
        }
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
        let (btn, btn_text) = (sys(COLOR_BTNFACE), sys(COLOR_BTNTEXT));
        return Palette {
            dark: luminance(bg) < 0.4,
            high_contrast: true,
            bg,
            base: bg,
            border: text,
            divider: text,
            text,
            subtext: text,
            hint: gray,
            accent: link,
            accent_fill: hl,
            on_accent: hlt,
            sel_bg: hl,
            sel_text: hlt,
            sel_subtext: hlt,
            hover_bg: bg,
            press_bg: bg,
            tile: bg,
            tile_ink: text,
            key_bg: bg,
            key_text: text,
            field: btn,
            field_border: btn_text,
            field_hover: hl,
            switch_off: text,
            error: text,
        };
    }
    let dark = is_dark(s);
    let (bg, base, text) = if dark { (0x202126, 0x18191D, 0xF1F2F4) } else { (0xFFFFFF, 0xF3F4F6, 0x16181D) };
    let accent = ensure_contrast(base_accent(s, dark), bg, 4.5);
    // The filled accent carries white text: it needs contrast against white.
    let accent_fill = if dark { ensure_contrast(mix(accent, 0x000000, 0.12), 0xFFFFFF, 4.5) } else { ensure_contrast(accent, 0xFFFFFF, 4.5) };
    let sel_bg = mix(bg, accent, if dark { 0.20 } else { 0.10 });
    let tile = mix(bg, accent, if dark { 0.22 } else { 0.11 });
    Palette {
        dark,
        high_contrast: false,
        bg,
        base,
        border: if dark { 0x3A3C43 } else { 0xD6D9DF },
        divider: if dark { 0x2E3036 } else { 0xEBECEF },
        text,
        subtext: if dark { 0xA9ADB6 } else { 0x5A5F69 },
        hint: if dark { 0x8E939D } else { 0x686D77 },
        accent,
        accent_fill,
        on_accent: 0xFFFFFF,
        sel_bg,
        sel_text: text,
        sel_subtext: if dark { 0xBFC3CB } else { 0x4A4F59 },
        hover_bg: if dark { 0x292A30 } else { 0xF4F5F7 },
        press_bg: if dark { 0x2F3037 } else { 0xECEEF1 },
        tile,
        tile_ink: ensure_contrast(accent, tile, 3.0),
        key_bg: if dark { 0x2E3036 } else { 0xF0F1F4 },
        key_text: if dark { 0xC5C8D0 } else { 0x4A4F59 },
        field: if dark { 0x2A2B31 } else { 0xFFFFFF },
        field_border: if dark { 0x41434B } else { 0xCDD1D8 },
        field_hover: if dark { 0x575A64 } else { 0xA9AEB8 },
        switch_off: if dark { 0x9DA1AB } else { 0x6E737D },
        error: if dark { 0xFF8F87 } else { 0xC42B1C },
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
            for accent in [Accent::Seek, Accent::Custom(0xFFD000), Accent::Custom(0x101010)] {
                let s = Settings { theme, accent, ..Settings::default() };
                let p = palette(&s);
                if p.high_contrast {
                    return; // machine-dependent
                }
                assert!(contrast(p.text, p.bg) >= 7.0);
                assert!(contrast(p.text, p.base) >= 7.0);
                assert!(contrast(p.subtext, p.bg) >= 4.5);
                assert!(contrast(p.subtext, p.base) >= 4.5);
                assert!(contrast(p.hint, p.bg) >= 4.5, "{theme:?} hint");
                assert!(contrast(p.hint, p.base) >= 4.5, "{theme:?} hint on base");
                assert!(contrast(p.key_text, p.key_bg) >= 4.5);
                assert!(contrast(p.sel_text, p.sel_bg) >= 4.5);
                assert!(contrast(p.sel_subtext, p.sel_bg) >= 4.5);
                assert!(contrast(p.accent, p.bg) >= 4.5, "{theme:?} {accent:?}");
                assert!(contrast(p.accent, p.sel_bg) >= 3.0);
                assert!(contrast(p.on_accent, p.accent_fill) >= 4.5, "{theme:?} {accent:?}");
                assert!(contrast(p.switch_off, p.bg) >= 3.0, "non-text contrast");
                assert!(contrast(p.field_border, p.bg) >= 1.4);
                assert!(contrast(p.tile_ink, p.tile) >= 3.0);
                assert!(contrast(p.error, p.bg) >= 4.5);
            }
        }
    }
}
