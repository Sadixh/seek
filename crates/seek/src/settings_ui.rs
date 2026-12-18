//! The settings window. Standard Win32 controls are used for every option
//! so keyboard navigation, screen readers and high-contrast themes work
//! as in any Windows dialog. Changes apply immediately and are saved
//! atomically (debounced) by `App::apply_settings`.

use std::cell::{Cell, RefCell};

use seek_core::hotkey::Hotkey;
use seek_core::i18n::{self, M, fmt, tr};
use seek_core::settings::*;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::SystemServices::{SS_LEFT, SS_NOPREFIX};
use windows_sys::Win32::UI::Controls::{DRAWITEMSTRUCT, EM_LIMITTEXT, MEASUREITEMSTRUCT, ODS_SELECTED, SetScrollInfo};
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, SystemParametersInfoForDpi};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::{
    BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, DefSubclassProc, SHBrowseForFolderW, SHGetPathFromIDListW, SetWindowSubclass,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::app::{app, hinstance, try_app};
use crate::gfx::{Canvas, Font, Text};
use crate::shell::Exec;
use crate::theme;
use crate::util::{self, hiword, loword, px, w};

const CLASS: &str = "SeekSettings";
const PAGE_CLASS: &str = "SeekSettingsPage";
const ID_NAV: i32 = 10;
const FIRST_ID: i32 = 1000;
const TIMER_STATUS: usize = 1;

/// Settings pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    General,
    Appearance,
    Launcher,
    Widget,
    Search,
    Indexing,
    Privacy,
    About,
}

const PAGES: [Page; 8] = [Page::General, Page::Appearance, Page::Launcher, Page::Widget, Page::Search, Page::Indexing, Page::Privacy, Page::About];

impl Page {
    fn title(self) -> &'static str {
        tr(match self {
            Page::General => M::SecGeneral,
            Page::Appearance => M::SecAppearance,
            Page::Launcher => M::SecLauncher,
            Page::Widget => M::SecWidget,
            Page::Search => M::SecSearch,
            Page::Indexing => M::SecIndexing,
            Page::Privacy => M::SecPrivacy,
            Page::About => M::SecAbout,
        })
    }
}

type GetB = fn(&Settings) -> bool;
type SetB = fn(&mut Settings, bool);
type GetI = fn(&Settings) -> usize;
type SetI = fn(&mut Settings, usize);
type GetS = fn(&Settings) -> String;
type SetS = fn(&mut Settings, &str) -> bool;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Btn {
    ResetWidget,
    PauseResume,
    Rebuild,
    ClearHistory,
    ClearCache,
    OpenData,
    ThirdParty,
    Restore,
    AddRoot,
    RemoveRoot,
    AddExclude,
    RemoveExclude,
    AddName,
    RemoveName,
    ShowWidget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ListKind {
    Roots,
    Excludes,
    Names,
}

#[derive(Clone)]
enum Kind {
    Static,
    Check(SetB),
    Choice(GetI, SetI),
    Text(SetS),
    Hotkey,
    Button(Btn),
    List(ListKind),
    NameEdit,
    Error,
    Status,
    HotkeyStatus,
}

struct Ctl {
    id: i32,
    hwnd: HWND,
    kind: Kind,
    /// Error label paired with a text field.
    error: HWND,
    enabled: Option<GetB>,
}

pub struct SettingsUi {
    hwnd: Cell<HWND>,
    nav: Cell<HWND>,
    page_wnd: Cell<HWND>,
    page: Cell<Page>,
    ctls: RefCell<Vec<Ctl>>,
    font: RefCell<Option<Font>>,
    bold: RefCell<Option<Font>>,
    title_font: RefCell<Option<Font>>,
    big_font: RefCell<Option<Font>>,
    dpi: Cell<u32>,
    scroll: Cell<i32>,
    content_h: Cell<i32>,
    nav_canvas: RefCell<Option<Canvas>>,
    logo: RefCell<Option<(i32, Vec<u8>)>>,
    registered: Cell<bool>,
    building: Cell<bool>,
    capturing: Cell<bool>,
}

/// System colours for the settings window (0xRRGGBB).
struct Colors {
    bg: u32,
    nav: u32,
    text: u32,
    sel: u32,
    accent: u32,
    error: u32,
}

fn sys(i: SYS_COLOR_INDEX) -> u32 {
    // SAFETY: plain query.
    let c = unsafe { GetSysColor(i) };
    ((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF)
}

fn colors() -> Colors {
    let hc = theme::high_contrast();
    let bg = sys(COLOR_WINDOW);
    let text = sys(COLOR_WINDOWTEXT);
    if hc {
        return Colors { bg, nav: bg, text, sel: sys(COLOR_HIGHLIGHT), accent: sys(COLOR_HIGHLIGHT), error: text };
    }
    let accent = app().palette().accent;
    let accent = if theme::contrast(accent, bg) < 3.0 { crate::theme::mix(accent, text, 0.4) } else { accent };
    Colors { bg, nav: theme::mix(bg, text, 0.035), text, sel: theme::mix(bg, accent, 0.14), accent, error: 0xC42B1C }
}

fn format_bytes(b: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < units.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{b} B") } else { format!("{v:.1} {}", units[i]) }
}

fn format_time(unix: i64) -> String {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::Globalization::{DATE_SHORTDATE, GetDateFormatEx, GetTimeFormatEx, TIME_NOSECONDS};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    if unix <= 0 {
        return "—".into();
    }
    let ft = (unix as u64 + 11_644_473_600) * 10_000_000;
    let f = FILETIME { dwLowDateTime: ft as u32, dwHighDateTime: (ft >> 32) as u32 };
    // SAFETY: conversions with valid out parameters and buffers.
    unsafe {
        let mut st: SYSTEMTIME = std::mem::zeroed();
        let mut local: SYSTEMTIME = std::mem::zeroed();
        if FileTimeToSystemTime(&f, &mut st) == 0 || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &st, &mut local) == 0 {
            return "—".into();
        }
        let mut d = [0u16; 64];
        let mut t = [0u16; 64];
        let nd = GetDateFormatEx(std::ptr::null(), DATE_SHORTDATE, &local, std::ptr::null(), d.as_mut_ptr(), 64, std::ptr::null());
        let nt = GetTimeFormatEx(std::ptr::null(), TIME_NOSECONDS, &local, std::ptr::null(), t.as_mut_ptr(), 64);
        format!("{} {}", util::from_wide(&d[..nd.max(0) as usize]), util::from_wide(&t[..nt.max(0) as usize]))
    }
}

fn browse_folder(owner: HWND, title: &str) -> Option<String> {
    let t = w(title);
    // SAFETY: COM is initialised on the UI thread (OleInitialize in main);
    // the returned ID list is freed with CoTaskMemFree.
    unsafe {
        let mut bi: BROWSEINFOW = std::mem::zeroed();
        bi.hwndOwner = owner;
        bi.lpszTitle = t.as_ptr();
        bi.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE;
        let pidl = SHBrowseForFolderW(&bi);
        if pidl.is_null() {
            return None;
        }
        let mut buf = vec![0u16; 1024];
        let ok = SHGetPathFromIDListW(pidl, buf.as_mut_ptr()) != 0;
        windows_sys::Win32::System::Com::CoTaskMemFree(pidl as *const _);
        ok.then(|| util::from_wide(&buf))
    }
}

/// Asks before an irreversible action. Cancel is the default button.
pub fn confirm(owner: HWND, text: &str) -> bool {
    let (t, c) = (w(text), w(tr(M::AppName)));
    // SAFETY: modal message box; `owner` is a window of ours or null.
    unsafe { MessageBoxW(owner, t.as_ptr(), c.as_ptr(), MB_OKCANCEL | MB_ICONQUESTION | MB_DEFBUTTON2 | MB_SETFOREGROUND) == IDOK }
}

/// Builds one page top to bottom.
struct Builder<'a> {
    ui: &'a SettingsUi,
    parent: HWND,
    x: i32,
    y: i32,
    w: i32,
    dpi: u32,
    next: i32,
    out: Vec<Ctl>,
}

impl Builder<'_> {
    fn d(&self, v: f32) -> i32 {
        px(v, self.dpi)
    }

    #[allow(clippy::too_many_arguments)]
    fn make(&mut self, class: &str, text: &str, style: u32, ex: u32, x: i32, y: i32, w: i32, h: i32, font: Option<HFONT>) -> (i32, HWND) {
        let id = self.next;
        self.next += 1;
        let (c, t) = (crate::util::w(class), crate::util::w(text));
        // SAFETY: child creation in our page window.
        let hwnd = unsafe {
            CreateWindowExW(
                ex,
                c.as_ptr(),
                t.as_ptr(),
                WS_CHILD | WS_VISIBLE | style,
                x,
                y - self.ui.scroll.get(),
                w,
                h,
                self.parent,
                id as usize as HMENU,
                hinstance(),
                std::ptr::null(),
            )
        };
        let f = font.unwrap_or_else(|| self.ui.font.borrow().as_ref().map_or(std::ptr::null_mut(), |f| f.h));
        // SAFETY: font outlives the control (recreated only with the page).
        unsafe { SendMessageW(hwnd, WM_SETFONT, f as WPARAM, 0) };
        (id, hwnd)
    }

    fn push(&mut self, id: i32, hwnd: HWND, kind: Kind) {
        self.out.push(Ctl { id, hwnd, kind, error: std::ptr::null_mut(), enabled: None });
    }

    fn title(&mut self, text: &str) {
        let f = self.ui.title_font.borrow().as_ref().map(|f| f.h);
        let h = self.d(36.0);
        let (id, hw) = self.make("STATIC", text, SS_NOPREFIX, 0, self.x, self.y, self.w, h, f);
        self.push(id, hw, Kind::Static);
        self.y += h + self.d(8.0);
    }

    fn header(&mut self, text: &str) {
        self.y += self.d(6.0);
        let f = self.ui.bold.borrow().as_ref().map(|f| f.h);
        let h = self.d(22.0);
        let (id, hw) = self.make("STATIC", text, SS_NOPREFIX, 0, self.x, self.y, self.w, h, f);
        self.push(id, hw, Kind::Static);
        self.y += h + self.d(2.0);
    }

    fn note(&mut self, text: &str, lines: i32) -> HWND {
        let h = self.d(19.0) * lines;
        let (id, hw) = self.make("STATIC", text, SS_NOPREFIX | SS_LEFT, 0, self.x, self.y, self.w, h, None);
        self.push(id, hw, Kind::Static);
        self.y += h + self.d(6.0);
        hw
    }

    fn check(&mut self, text: &str, get: GetB, set: SetB) {
        let h = self.d(26.0);
        let (id, hw) = self.make("BUTTON", text, WS_TABSTOP | BS_AUTOCHECKBOX as u32 | BS_MULTILINE as u32, 0, self.x, self.y, self.w, h, None);
        // SAFETY: valid control.
        unsafe { SendMessageW(hw, BM_SETCHECK, get(&app().settings()) as usize, 0) };
        self.push(id, hw, Kind::Check(set));
        self.y += h + self.d(2.0);
    }

    fn label_left(&mut self, text: &str, h: i32) -> i32 {
        let lw = self.w * 52 / 100;
        let lh = self.d(20.0);
        let (id, hw) = self.make("STATIC", text, SS_NOPREFIX | SS_LEFT, 0, self.x, self.y + (h - lh) / 2 + self.d(1.0), lw - self.d(8.0), lh, None);
        self.push(id, hw, Kind::Static);
        self.x + lw
    }

    fn choice(&mut self, label: &str, options: &[String], get: GetI, set: SetI) -> usize {
        let h = self.d(30.0);
        let cx = self.label_left(label, h);
        let cw = self.x + self.w - cx;
        let (id, hw) = self.make("COMBOBOX", "", WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32, 0, cx, self.y + self.d(2.0), cw, self.d(300.0), None);
        // SAFETY: valid combo box; strings outlive the calls.
        unsafe {
            for o in options {
                let b = w(o);
                SendMessageW(hw, CB_ADDSTRING, 0, b.as_ptr() as LPARAM);
            }
            SendMessageW(hw, CB_SETCURSEL, get(&app().settings()).min(options.len().saturating_sub(1)), 0);
            // Name the combo for screen readers (the label is a sibling).
        }
        self.push(id, hw, Kind::Choice(get, set));
        self.y += h + self.d(6.0);
        self.out.len() - 1
    }

    fn text(&mut self, label: &str, get: GetS, set: SetS, err: M) -> usize {
        let h = self.d(28.0);
        let cx = self.label_left(label, h);
        let cw = self.x + self.w - cx;
        let (id, hw) =
            self.make("EDIT", &get(&app().settings()), WS_TABSTOP | ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE, cx, self.y + self.d(2.0), cw, self.d(26.0), None);
        // SAFETY: valid edit.
        unsafe { SendMessageW(hw, EM_LIMITTEXT, 512, 0) };
        self.y += h + self.d(2.0);
        let eh = self.d(18.0);
        let (eid, ehw) = self.make("STATIC", tr(err), SS_NOPREFIX, 0, cx, self.y, cw, eh, None);
        // SAFETY: hidden until the value is invalid.
        unsafe { ShowWindow(ehw, SW_HIDE) };
        self.out.push(Ctl { id, hwnd: hw, kind: Kind::Text(set), error: ehw, enabled: None });
        let idx = self.out.len() - 1;
        self.push(eid, ehw, Kind::Error);
        self.y += eh;
        idx
    }

    fn buttons(&mut self, list: &[(&str, Btn)]) -> Vec<HWND> {
        let h = self.d(30.0);
        let mut x = self.x;
        let mut v = Vec::new();
        for (label, b) in list {
            let tw = {
                // Measure the label with the UI font.
                let f = self.ui.font.borrow();
                // SAFETY: a screen DC only for measuring.
                let dc = unsafe { GetDC(std::ptr::null_mut()) };
                let wv: Vec<u16> = label.encode_utf16().collect();
                let tw = f.as_ref().map_or(80, |f| Text { dc, font: f }.width(&wv));
                // SAFETY: releases the DC.
                unsafe { ReleaseDC(std::ptr::null_mut(), dc) };
                tw
            };
            let bw = (tw + self.d(32.0)).max(self.d(96.0));
            let (id, hw) = self.make("BUTTON", label, WS_TABSTOP | BS_PUSHBUTTON as u32, 0, x, self.y, bw, h, None);
            self.push(id, hw, Kind::Button(*b));
            v.push(hw);
            x += bw + self.d(8.0);
        }
        self.y += h + self.d(8.0);
        v
    }

    fn list(&mut self, kind: ListKind, items: &[String], rows: i32, add: (&str, Btn), remove: Btn) {
        let bw = self.d(110.0);
        let lw = self.w - bw - self.d(10.0);
        let h = self.d(20.0) * rows + self.d(4.0);
        let (id, hw) =
            self.make("LISTBOX", "", WS_TABSTOP | WS_VSCROLL | (LBS_NOTIFY | LBS_NOINTEGRALHEIGHT) as u32, WS_EX_CLIENTEDGE, self.x, self.y, lw, h, None);
        // SAFETY: valid list; strings outlive the calls.
        unsafe {
            for it in items {
                let b = w(it);
                SendMessageW(hw, LB_ADDSTRING, 0, b.as_ptr() as LPARAM);
            }
        }
        self.push(id, hw, Kind::List(kind));
        let bx = self.x + lw + self.d(10.0);
        let bh = self.d(30.0);
        if kind == ListKind::Names {
            let (eid, ehw) = self.make("EDIT", "", WS_TABSTOP | ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE, bx, self.y, bw, self.d(26.0), None);
            // SAFETY: valid edit.
            unsafe { SendMessageW(ehw, EM_LIMITTEXT, 128, 0) };
            self.push(eid, ehw, Kind::NameEdit);
        }
        let ay = if kind == ListKind::Names { self.y + self.d(32.0) } else { self.y };
        let (aid, ahw) = self.make("BUTTON", add.0, WS_TABSTOP | BS_PUSHBUTTON as u32, 0, bx, ay, bw, bh, None);
        self.push(aid, ahw, Kind::Button(add.1));
        let (rid, rhw) = self.make("BUTTON", tr(M::Remove), WS_TABSTOP | BS_PUSHBUTTON as u32, 0, bx, ay + bh + self.d(6.0), bw, bh, None);
        // SAFETY: disabled until an item is selected.
        unsafe { EnableWindow(rhw, 0) };
        self.push(rid, rhw, Kind::Button(remove));
        let used = h.max(ay - self.y + 2 * bh + self.d(6.0));
        self.y += used + self.d(8.0);
    }
}

fn idx_of<T: PartialEq + Copy>(list: &[T], v: T) -> usize {
    list.iter().position(|x| *x == v).unwrap_or(0)
}

fn nearest(list: &[u32], v: u32) -> usize {
    list.iter().enumerate().min_by_key(|(_, x)| (**x as i64 - v as i64).abs()).map_or(0, |(i, _)| i)
}

const MODES: [Mode; 3] = [Mode::Launcher, Mode::Widget, Mode::Both];
const THEMES: [Theme; 3] = [Theme::System, Theme::Light, Theme::Dark];
const SCALES: [u32; 6] = [90, 100, 110, 125, 140, 150];
const DENSITIES: [Density; 2] = [Density::Comfortable, Density::Compact];
const WIDTHS: [u32; 9] = [560, 600, 640, 680, 720, 800, 880, 960, 1040];
const ROWS: [u32; 8] = [5, 6, 7, 8, 9, 10, 11, 12];
const TOPS: [u32; 7] = [10, 14, 18, 22, 26, 30, 35];
const MONITORS: [MonitorChoice; 3] = [MonitorChoice::Cursor, MonitorChoice::Focused, MonitorChoice::Primary];
const MEMORY: [QueryMemory; 2] = [QueryMemory::Clear, QueryMemory::KeepSelected];
const WWIDTHS: [u32; 10] = [280, 320, 360, 400, 440, 480, 520, 600, 680, 760];
const WSIZES: [WidgetSize; 3] = [WidgetSize::Small, WidgetSize::Medium, WidgetSize::Large];
const OPACITY: [u32; 7] = [100, 90, 80, 70, 60, 50, 40];
const CONTENT_KB: [u32; 5] = [256, 512, 1024, 4096, 16384];

fn engines() -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = seek_core::websearch::BUILTIN.iter().map(|(i, n, _)| (i.to_string(), n.to_string())).collect();
    v.push(("custom".into(), tr(M::AccentCustom).replace(" (#RRGGBB)", "")));
    v
}

fn languages() -> Vec<(String, String)> {
    i18n::available(Some(&util::exe_dir().join("locales")))
}

impl SettingsUi {
    pub fn new() -> SettingsUi {
        SettingsUi {
            hwnd: Cell::new(std::ptr::null_mut()),
            nav: Cell::new(std::ptr::null_mut()),
            page_wnd: Cell::new(std::ptr::null_mut()),
            page: Cell::new(Page::General),
            ctls: RefCell::new(Vec::new()),
            font: RefCell::new(None),
            bold: RefCell::new(None),
            title_font: RefCell::new(None),
            big_font: RefCell::new(None),
            dpi: Cell::new(96),
            scroll: Cell::new(0),
            content_h: Cell::new(0),
            nav_canvas: RefCell::new(None),
            logo: RefCell::new(None),
            registered: Cell::new(false),
            building: Cell::new(false),
            capturing: Cell::new(false),
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd.get()
    }

    fn register(&self) {
        if self.registered.replace(true) {
            return;
        }
        // SAFETY: class registration.
        unsafe {
            let icon = LoadIconW(hinstance(), std::ptr::dangling::<u16>());
            for (name, p) in [(CLASS, main_proc as WndProc), (PAGE_CLASS, page_proc as WndProc)] {
                let cls = w(name);
                let wc = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    style: CS_HREDRAW | CS_VREDRAW,
                    lpfnWndProc: Some(p),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinstance(),
                    hIcon: icon,
                    hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                    hbrBackground: std::ptr::null_mut(),
                    lpszMenuName: std::ptr::null(),
                    lpszClassName: cls.as_ptr(),
                    hIconSm: icon,
                };
                RegisterClassExW(&wc);
            }
        }
    }

    /// Opens (or focuses) the settings window, optionally on a page.
    pub fn open(&self, page: Option<Page>) {
        if let Some(p) = page {
            self.page.set(p);
        }
        let existing = self.hwnd.get();
        if !existing.is_null() {
            if page.is_some() {
                self.select_page(self.page.get());
            }
            // SAFETY: valid window.
            unsafe {
                if IsIconic(existing) != 0 {
                    ShowWindow(existing, SW_RESTORE);
                }
                SetForegroundWindow(existing);
            }
            return;
        }
        self.register();
        let (cls, title) = (w(CLASS), w(tr(M::SettingsTitle)));
        // SAFETY: top-level window creation; sized after the DPI is known.
        unsafe {
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY);
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = size_of::<MONITORINFO>() as u32;
            GetMonitorInfoW(mon, &mut mi);
            let hwnd = CreateWindowExW(
                WS_EX_CONTROLPARENT,
                cls.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPEDWINDOW & !WS_MAXIMIZEBOX | WS_CLIPCHILDREN,
                mi.rcWork.left + 40,
                mi.rcWork.top + 40,
                800,
                600,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinstance(),
                std::ptr::null(),
            );
            if hwnd.is_null() {
                return;
            }
            self.hwnd.set(hwnd);
            let dpi = GetDpiForWindow(hwnd).max(96);
            self.make_fonts(dpi);
            // Size: 860×660 DIP client area, kept inside the work area.
            let mut rc = RECT { left: 0, top: 0, right: px(860.0, dpi), bottom: px(660.0, dpi) };
            windows_sys::Win32::UI::HiDpi::AdjustWindowRectExForDpi(&mut rc, WS_OVERLAPPEDWINDOW, 0, WS_EX_CONTROLPARENT, dpi);
            let ww = (rc.right - rc.left).min(mi.rcWork.right - mi.rcWork.left);
            let wh = (rc.bottom - rc.top).min(mi.rcWork.bottom - mi.rcWork.top);
            let x = mi.rcWork.left + (mi.rcWork.right - mi.rcWork.left - ww) / 2;
            let y = mi.rcWork.top + (mi.rcWork.bottom - mi.rcWork.top - wh) / 2;
            SetWindowPos(hwnd, std::ptr::null_mut(), x, y, ww, wh, SWP_NOZORDER | SWP_NOACTIVATE);
            let lc = w("LISTBOX");
            let nav = CreateWindowExW(
                0,
                lc.as_ptr(),
                std::ptr::null(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | (LBS_OWNERDRAWFIXED | LBS_HASSTRINGS | LBS_NOTIFY | LBS_NOINTEGRALHEIGHT) as u32,
                0,
                0,
                10,
                10,
                hwnd,
                ID_NAV as usize as HMENU,
                hinstance(),
                std::ptr::null(),
            );
            self.nav.set(nav);
            SetWindowSubclass(nav, Some(nav_proc), 3, 0);
            crate::com::set_accessible_name(nav, tr(M::A11ySections));
            for p in PAGES {
                let b = w(p.title());
                SendMessageW(nav, LB_ADDSTRING, 0, b.as_ptr() as LPARAM);
            }
            SendMessageW(nav, LB_SETITEMHEIGHT, 0, px(38.0, dpi) as LPARAM);
            let pc = w(PAGE_CLASS);
            let page = CreateWindowExW(
                WS_EX_CONTROLPARENT,
                pc.as_ptr(),
                std::ptr::null(),
                WS_CHILD | WS_VISIBLE | WS_VSCROLL | WS_CLIPCHILDREN,
                0,
                0,
                10,
                10,
                hwnd,
                std::ptr::null_mut(),
                hinstance(),
                std::ptr::null(),
            );
            self.page_wnd.set(page);
            self.layout();
            self.select_page(self.page.get());
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
            SetFocus(nav);
        }
    }

    pub fn close(&self) {
        let h = self.hwnd.get();
        if !h.is_null() {
            // SAFETY: valid window.
            unsafe { DestroyWindow(h) };
        }
    }

    fn make_fonts(&self, dpi: u32) {
        self.dpi.set(dpi);
        // SAFETY: NONCLIENTMETRICSW with size set.
        let (face, size) = unsafe {
            let mut ncm: NONCLIENTMETRICSW = std::mem::zeroed();
            ncm.cbSize = size_of::<NONCLIENTMETRICSW>() as u32;
            if SystemParametersInfoForDpi(SPI_GETNONCLIENTMETRICS, ncm.cbSize, (&mut ncm as *mut NONCLIENTMETRICSW).cast(), 0, dpi) != 0 {
                (util::from_wide(&ncm.lfMessageFont.lfFaceName), ncm.lfMessageFont.lfHeight.abs())
            } else {
                ("Segoe UI".to_string(), px(12.0, dpi))
            }
        };
        let face: &'static str = Box::leak(face.into_boxed_str());
        let size = size.max(px(12.0, dpi));
        *self.font.borrow_mut() = Some(Font::new(face, size, 400));
        *self.bold.borrow_mut() = Some(Font::new(face, size, 600));
        *self.title_font.borrow_mut() = Some(Font::new(face, (size as f32 * 1.75) as i32, 600));
        *self.big_font.borrow_mut() = Some(Font::new(face, (size as f32 * 2.2) as i32, 600));
        *self.logo.borrow_mut() = None;
        *self.nav_canvas.borrow_mut() = None;
    }

    fn layout(&self) {
        let hwnd = self.hwnd.get();
        let dpi = self.dpi.get();
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: valid windows.
        unsafe {
            GetClientRect(hwnd, &mut rc);
            let nav_w = px(210.0, dpi);
            SetWindowPos(
                self.nav.get(),
                std::ptr::null_mut(),
                px(10.0, dpi),
                px(16.0, dpi),
                nav_w - px(20.0, dpi),
                rc.bottom - px(32.0, dpi),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            SetWindowPos(self.page_wnd.get(), std::ptr::null_mut(), nav_w, 0, rc.right - nav_w, rc.bottom, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        self.update_scrollbar();
    }

    fn select_page(&self, p: Page) {
        self.page.set(p);
        // SAFETY: valid list.
        unsafe { SendMessageW(self.nav.get(), LB_SETCURSEL, idx_of(&PAGES, p), 0) };
        self.build();
    }

    fn destroy_controls(&self) {
        let list = std::mem::take(&mut *self.ctls.borrow_mut());
        for c in list {
            // SAFETY: controls we created.
            unsafe { DestroyWindow(c.hwnd) };
        }
    }

    /// (Re)creates the controls of the current page.
    fn build(&self) {
        let page_wnd = self.page_wnd.get();
        if page_wnd.is_null() {
            return;
        }
        self.building.set(true);
        // SAFETY: freeze painting while rebuilding.
        unsafe { SendMessageW(page_wnd, WM_SETREDRAW, 0, 0) };
        self.destroy_controls();
        self.scroll.set(0);
        let dpi = self.dpi.get();
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: valid window.
        unsafe { GetClientRect(page_wnd, &mut rc) };
        let width = (rc.right - px(56.0, dpi)).clamp(px(320.0, dpi), px(640.0, dpi));
        let mut b = Builder { ui: self, parent: page_wnd, x: px(28.0, dpi), y: px(20.0, dpi), w: width, dpi, next: FIRST_ID, out: Vec::new() };
        let s = app().settings();
        let p = self.page.get();
        b.title(p.title());
        match p {
            Page::General => {
                let opts = vec![tr(M::ModeLauncher).to_string(), tr(M::ModeWidget).to_string(), tr(M::ModeBoth).to_string()];
                b.choice(tr(M::SetMode), &opts, |s| idx_of(&MODES, s.mode), |s, i| s.mode = MODES[i]);
                b.check(tr(M::SetStartWithWindows), |s| s.start_with_windows, |s, v| s.start_with_windows = v);
                b.check(tr(M::SetTray), |s| s.tray_icon, |s, v| s.tray_icon = v);
                b.check(tr(M::SetShowOnStartup), |s| s.show_on_startup, |s, v| s.show_on_startup = v);
                let langs: Vec<String> = languages().into_iter().map(|(_, n)| n).collect();
                b.choice(
                    tr(M::SetLanguage),
                    &langs,
                    |s| languages().iter().position(|(c, _)| *c == s.language).unwrap_or(0),
                    |s, i| {
                        if let Some((c, _)) = languages().get(i) {
                            s.language = c.clone();
                        }
                    },
                );
                b.y += px(12.0, dpi);
                b.buttons(&[(tr(M::Restore), Btn::Restore)]);
            }
            Page::Appearance => {
                let opts = vec![tr(M::ThemeSystem).to_string(), tr(M::ThemeLight).to_string(), tr(M::ThemeDark).to_string()];
                b.choice(tr(M::SetTheme), &opts, |s| idx_of(&THEMES, s.theme), |s, i| s.theme = THEMES[i]);
                let opts = vec![tr(M::AccentSystem).to_string(), tr(M::AccentCustom).to_string()];
                b.choice(
                    tr(M::SetAccent),
                    &opts,
                    |s| s.accent.is_some() as usize,
                    |s, i| s.accent = if i == 0 { None } else { Some(s.accent.unwrap_or(seek_core::art::brand::ACCENT_LIGHT)) },
                );
                let i = b.text(
                    "#RRGGBB",
                    |s| s.accent.map_or_else(String::new, |c| format!("#{c:06X}")),
                    |s, t| {
                        let t = t.trim().trim_start_matches('#');
                        match u32::from_str_radix(t, 16) {
                            Ok(v) if t.len() == 6 => {
                                s.accent = Some(v);
                                true
                            }
                            _ => false,
                        }
                    },
                    M::InvalidColor,
                );
                b.out[i].enabled = Some(|s| s.accent.is_some());
                let opts: Vec<String> = SCALES.iter().map(|v| format!("{v}%")).collect();
                b.choice(tr(M::SetFontScale), &opts, |s| nearest(&SCALES, s.font_scale), |s, i| s.font_scale = SCALES[i]);
                let opts = vec![tr(M::DensityComfortable).to_string(), tr(M::DensityCompact).to_string()];
                b.choice(tr(M::SetDensity), &opts, |s| idx_of(&DENSITIES, s.density), |s, i| s.density = DENSITIES[i]);
            }
            Page::Launcher => {
                let h = px(28.0, dpi);
                let cx = b.label_left(tr(M::SetHotkey), h);
                let cw = b.x + b.w - cx;
                let (id, hw) = b.make(
                    "EDIT",
                    &s.hotkey,
                    WS_TABSTOP | ES_READONLY as u32 | ES_CENTER as u32,
                    WS_EX_CLIENTEDGE,
                    cx,
                    b.y + px(2.0, dpi),
                    cw,
                    px(26.0, dpi),
                    None,
                );
                // SAFETY: subclass for key capture.
                unsafe { SetWindowSubclass(hw, Some(hotkey_proc), 4, 0) };
                b.push(id, hw, Kind::Hotkey);
                b.y += h + px(4.0, dpi);
                let (sid, shw) = b.make("STATIC", "", SS_NOPREFIX, 0, cx, b.y, cw, px(36.0, dpi), None);
                b.push(sid, shw, Kind::HotkeyStatus);
                b.y += px(40.0, dpi);
                let opts = vec![tr(M::MonCursor).to_string(), tr(M::MonFocused).to_string(), tr(M::MonPrimary).to_string()];
                b.choice(tr(M::SetMonitor), &opts, |s| idx_of(&MONITORS, s.launcher_monitor), |s, i| s.launcher_monitor = MONITORS[i]);
                let opts: Vec<String> = TOPS.iter().map(|v| format!("{v}%")).collect();
                b.choice(tr(M::SetTop), &opts, |s| nearest(&TOPS, s.launcher_top), |s, i| s.launcher_top = TOPS[i]);
                let opts: Vec<String> = WIDTHS.iter().map(|v| v.to_string()).collect();
                b.choice(tr(M::SetWidth), &opts, |s| nearest(&WIDTHS, s.launcher_width), |s, i| s.launcher_width = WIDTHS[i]);
                let opts: Vec<String> = ROWS.iter().map(|v| v.to_string()).collect();
                b.choice(tr(M::SetMaxResults), &opts, |s| nearest(&ROWS, s.max_results), |s, i| s.max_results = ROWS[i]);
                let opts = vec![tr(M::QueryClear).to_string(), tr(M::QueryKeep).to_string()];
                b.choice(tr(M::SetQueryOnOpen), &opts, |s| idx_of(&MEMORY, s.query_memory), |s, i| s.query_memory = MEMORY[i]);
                b.check(tr(M::SetHideOnFocusLoss), |s| s.hide_on_focus_loss, |s, v| s.hide_on_focus_loss = v);
                b.check(tr(M::SetIgnoreFullscreen), |s| s.ignore_hotkey_fullscreen, |s, v| s.ignore_hotkey_fullscreen = v);
            }
            Page::Widget => {
                if !s.widget_enabled() {
                    b.note(tr(M::WidgetOffNote), 1);
                    b.buttons(&[(tr(M::CmdToggleWidget), Btn::ShowWidget)]);
                }
                let opts: Vec<String> = WWIDTHS.iter().map(|v| v.to_string()).collect();
                b.choice(tr(M::SetWidgetWidth), &opts, |s| nearest(&WWIDTHS, s.widget_width), |s, i| s.widget_width = WWIDTHS[i]);
                let opts = vec![tr(M::SizeSmall).to_string(), tr(M::SizeMedium).to_string(), tr(M::SizeLarge).to_string()];
                b.choice(tr(M::SetWidgetSize), &opts, |s| idx_of(&WSIZES, s.widget_size), |s, i| s.widget_size = WSIZES[i]);
                let opts: Vec<String> = OPACITY.iter().map(|v| format!("{v}%")).collect();
                b.choice(tr(M::SetOpacity), &opts, |s| nearest(&OPACITY, s.widget_opacity), |s, i| s.widget_opacity = OPACITY[i]);
                b.check(tr(M::SetTopmost), |s| s.widget_topmost, |s, v| s.widget_topmost = v);
                b.check(tr(M::SetAutoHide), |s| s.widget_autohide, |s, v| s.widget_autohide = v);
                b.check(tr(M::SetLocked), |s| s.widget_locked, |s, v| s.widget_locked = v);
                b.check(tr(M::SetHideFullscreen), |s| s.widget_hide_fullscreen, |s, v| s.widget_hide_fullscreen = v);
                b.y += px(8.0, dpi);
                b.buttons(&[(tr(M::ResetPosition), Btn::ResetWidget)]);
            }
            Page::Search => {
                b.header(tr(M::SetProviders));
                b.check(tr(M::ProvApps), |s| s.provider_apps, |s, v| s.provider_apps = v);
                b.check(tr(M::ProvFiles), |s| s.provider_files, |s, v| s.provider_files = v);
                b.check(tr(M::ProvSettings), |s| s.provider_settings, |s, v| s.provider_settings = v);
                b.check(tr(M::ProvCalc), |s| s.provider_calc, |s, v| s.provider_calc = v);
                b.check(tr(M::ProvWeb), |s| s.provider_web, |s, v| s.provider_web = v);
                b.check(tr(M::ProvCommands), |s| s.provider_commands, |s, v| s.provider_commands = v);
                b.header(tr(M::SecSearch));
                b.check(tr(M::SetFuzzy), |s| s.fuzzy, |s, v| s.fuzzy = v);
                b.check(tr(M::SetShowHidden), |s| s.show_hidden_results, |s, v| s.show_hidden_results = v);
                b.check(tr(M::SetWebFallback), |s| s.web_fallback, |s, v| s.web_fallback = v);
                let names: Vec<String> = engines().into_iter().map(|(_, n)| n).collect();
                b.choice(
                    tr(M::SetEngine),
                    &names,
                    |s| engines().iter().position(|(i, _)| *i == s.web_engine).unwrap_or(0),
                    |s, i| {
                        if let Some((id, _)) = engines().get(i) {
                            s.web_engine = id.clone();
                        }
                    },
                );
                let i = b.text(
                    tr(M::SetCustomName),
                    |s| s.custom_engine_name.clone(),
                    |s, t| {
                        s.custom_engine_name = t.trim().chars().take(40).collect();
                        true
                    },
                    M::InvalidName,
                );
                b.out[i].enabled = Some(|s| s.web_engine == "custom");
                let i = b.text(
                    tr(M::SetCustomUrl),
                    |s| s.custom_engine_url.clone(),
                    |s, t| {
                        let t = t.trim();
                        if seek_core::websearch::validate_template(t) {
                            s.custom_engine_url = t.to_string();
                            true
                        } else {
                            false
                        }
                    },
                    M::InvalidUrl,
                );
                b.out[i].enabled = Some(|s| s.web_engine == "custom");
            }
            Page::Indexing => {
                let (sid, shw) = b.make("STATIC", "", SS_NOPREFIX, 0, b.x, b.y, b.w, px(40.0, dpi), None);
                b.push(sid, shw, Kind::Status);
                b.y += px(44.0, dpi);
                let pause = if s.index_paused { tr(M::Resume) } else { tr(M::Pause) };
                b.buttons(&[(pause, Btn::PauseResume), (tr(M::Rebuild), Btn::Rebuild)]);
                b.header(tr(M::SetIncluded));
                b.list(ListKind::Roots, &s.index_roots, 3, (tr(M::Add), Btn::AddRoot), Btn::RemoveRoot);
                b.header(tr(M::SetExcluded));
                b.list(ListKind::Excludes, &s.exclude_paths, 3, (tr(M::Add), Btn::AddExclude), Btn::RemoveExclude);
                b.header(tr(M::SetExcludedNames));
                b.list(ListKind::Names, &s.exclude_names, 3, (tr(M::AddName), Btn::AddName), Btn::RemoveName);
                b.check(tr(M::SetIndexHidden), |s| s.index_hidden, |s, v| s.index_hidden = v);
                b.check(tr(M::SetIndexSystem), |s| s.index_system, |s, v| s.index_system = v);
                b.check(tr(M::SetFollowLinks), |s| s.follow_links, |s, v| s.follow_links = v);
                b.check(tr(M::SetRescan), |s| s.rescan_on_startup, |s, v| s.rescan_on_startup = v);
                b.header(tr(M::SetContentHeader));
                b.check(tr(M::SetContent), |s| s.content_search, |s, v| s.content_search = v);
                let opts: Vec<String> = CONTENT_KB.iter().map(|v| if *v >= 1024 { format!("{} MB", v / 1024) } else { format!("{v} KB") }).collect();
                let i = b.choice(tr(M::SetContentMax), &opts, |s| nearest(&CONTENT_KB, s.content_max_kb), |s, i| s.content_max_kb = CONTENT_KB[i]);
                b.out[i].enabled = Some(|s| s.content_search);
                b.note(tr(M::SetContentNote), 2);
            }
            Page::Privacy => {
                b.note(tr(M::PrivacyNote), 3);
                b.check(tr(M::SetHistory), |s| s.history, |s, v| s.history = v);
                b.y += px(6.0, dpi);
                b.buttons(&[(tr(M::ClearHistory), Btn::ClearHistory), (tr(M::ClearCache), Btn::ClearCache)]);
                let (sid, shw) = b.make("STATIC", "", SS_NOPREFIX, 0, b.x, b.y, b.w, px(20.0, dpi), None);
                b.push(sid, shw, Kind::Error);
                b.y += px(28.0, dpi);
                b.header(tr(M::AboutDataFolder));
                b.note(&app().engine().data_dir().display().to_string(), 1);
                b.buttons(&[(tr(M::OpenDataFolder), Btn::OpenData)]);
            }
            Page::About => {
                // Logo is painted by the page window at (x, y).
                b.y += px(76.0, dpi);
                let f = self.big_font.borrow().as_ref().map(|f| f.h);
                let (id, hw) = b.make("STATIC", tr(M::AppName), SS_NOPREFIX, 0, b.x, b.y, b.w, px(44.0, dpi), f);
                b.push(id, hw, Kind::Static);
                b.y += px(46.0, dpi);
                b.note(tr(M::Tagline), 1);
                b.note(&fmt(M::AboutVersion, &[env!("CARGO_PKG_VERSION")]), 1);
                b.note(&fmt(M::AboutBuild, &[env!("SEEK_BUILD")]), 1);
                b.note(tr(M::AboutLicense), 1);
                b.y += px(8.0, dpi);
                b.buttons(&[(tr(M::AboutThirdParty), Btn::ThirdParty), (tr(M::OpenDataFolder), Btn::OpenData)]);
            }
        }
        let content = b.y + px(24.0, dpi);
        let out = b.out;
        *self.ctls.borrow_mut() = out;
        self.content_h.set(content);
        self.building.set(false);
        self.sync_enabled();
        self.refresh_status();
        self.refresh_hotkey_status();
        self.update_scrollbar();
        // SAFETY: resume painting.
        unsafe {
            SendMessageW(page_wnd, WM_SETREDRAW, 1, 0);
            RedrawWindow(page_wnd, std::ptr::null(), std::ptr::null_mut(), RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_FRAME);
        }
        if p == Page::Indexing {
            // SAFETY: timer on our window while the page is open.
            unsafe { SetTimer(self.hwnd.get(), TIMER_STATUS, 1000, None) };
        }
    }

    fn update_scrollbar(&self) {
        let pw = self.page_wnd.get();
        if pw.is_null() {
            return;
        }
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: valid window; SCROLLINFO with size set.
        unsafe {
            GetClientRect(pw, &mut rc);
            let si = SCROLLINFO {
                cbSize: size_of::<SCROLLINFO>() as u32,
                fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
                nMin: 0,
                nMax: self.content_h.get(),
                nPage: rc.bottom.max(0) as u32,
                nPos: self.scroll.get(),
                nTrackPos: 0,
            };
            SetScrollInfo(pw, SB_VERT, &si, 1);
        }
    }

    fn scroll_to(&self, pos: i32) {
        let pw = self.page_wnd.get();
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: valid window.
        unsafe { GetClientRect(pw, &mut rc) };
        let max = (self.content_h.get() - rc.bottom).max(0);
        let pos = pos.clamp(0, max);
        let old = self.scroll.replace(pos);
        if old != pos {
            // SAFETY: scrolls child controls along with the content.
            unsafe {
                ScrollWindowEx(
                    pw,
                    0,
                    old - pos,
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    SW_SCROLLCHILDREN | SW_INVALIDATE | SW_ERASE,
                );
            }
            self.update_scrollbar();
        }
    }

    fn find(&self, id: i32) -> Option<(HWND, Kind, HWND)> {
        self.ctls.borrow().iter().find(|c| c.id == id).map(|c| (c.hwnd, c.kind.clone(), c.error))
    }

    fn find_kind(&self, f: impl Fn(&Kind) -> bool) -> Option<HWND> {
        self.ctls.borrow().iter().find(|c| f(&c.kind)).map(|c| c.hwnd)
    }

    fn sync_enabled(&self) {
        let s = app().settings();
        let list: Vec<(HWND, bool, HWND)> = self.ctls.borrow().iter().filter_map(|c| c.enabled.map(|f| (c.hwnd, f(&s), c.error))).collect();
        for (h, on, err) in list {
            // SAFETY: valid controls.
            unsafe {
                EnableWindow(h, on as i32);
                if !on && !err.is_null() {
                    ShowWindow(err, SW_HIDE);
                }
            }
        }
    }

    /// Refreshes the index status line (Indexing page).
    pub fn refresh_status(&self) {
        let Some(h) = self.find_kind(|k| matches!(k, Kind::Status)) else { return };
        let st = app().engine().status();
        let s = app().settings();
        use seek_core::engine::Phase;
        let mut text = match st.phase {
            Phase::Ready => fmt(M::StatusReady, &[&util::group(st.entries), &format_bytes(st.file_bytes), &format_time(st.updated)]),
            Phase::Building => fmt(M::StatusBuilding, &[&util::group(st.scanned.max(st.entries))]),
            Phase::Paused => fmt(M::StatusPaused, &[&util::group(st.entries)]),
            Phase::NoRoots => tr(M::IndexEmptyHint).to_string(),
            Phase::Starting => tr(M::StatusEmpty).to_string(),
        };
        if st.scanning && st.phase == Phase::Ready {
            text.push_str(" · ");
            text.push_str(tr(M::StatusScanning));
        }
        let mut extra = Vec::new();
        if st.denied > 0 {
            extra.push(fmt(M::StatusDenied, &[&util::group(st.denied)]));
        }
        if !st.missing_roots.is_empty() {
            extra.push(fmt(M::StatusMissing, &[&st.missing_roots.join(", ")]));
        }
        if let Some(e) = &st.error {
            extra.push(e.clone());
        }
        if !extra.is_empty() {
            text.push('\n');
            text.push_str(&extra.join(" · "));
        }
        let b = w(&text);
        // SAFETY: valid control.
        unsafe { SetWindowTextW(h, b.as_ptr()) };
        // Keep the pause button label in sync.
        if let Some(bh) = self.ctls.borrow().iter().find(|c| matches!(c.kind, Kind::Button(Btn::PauseResume))).map(|c| c.hwnd) {
            let l = w(if s.index_paused { tr(M::Resume) } else { tr(M::Pause) });
            // SAFETY: valid control.
            unsafe { SetWindowTextW(bh, l.as_ptr()) };
        }
    }

    fn refresh_hotkey_status(&self) {
        let Some(h) = self.find_kind(|k| matches!(k, Kind::HotkeyStatus)) else { return };
        let st = app().hotkey.borrow().clone();
        let mut text = match &st.active {
            Some(k) => fmt(M::HotkeyActive, &[k]),
            None => tr(M::HotkeyNone).to_string(),
        };
        if let Some(p) = &st.problem {
            text = p.clone();
        } else {
            text.push_str(" — ");
            text.push_str(tr(M::SetHotkeyHint));
        }
        let b = w(&text);
        // SAFETY: valid control.
        unsafe { SetWindowTextW(h, b.as_ptr()) };
    }

    fn apply(&self, f: impl FnOnce(&mut Settings)) {
        let a = app();
        let mut s = (*a.settings()).clone();
        f(&mut s);
        a.apply_settings(s);
        self.sync_enabled();
    }

    fn list_items(kind: ListKind, s: &Settings) -> Vec<String> {
        match kind {
            ListKind::Roots => s.index_roots.clone(),
            ListKind::Excludes => s.exclude_paths.clone(),
            ListKind::Names => s.exclude_names.clone(),
        }
    }

    fn reload_list(&self, kind: ListKind) {
        let Some(h) = self.find_kind(|k| matches!(k, Kind::List(x) if *x == kind)) else { return };
        let items = Self::list_items(kind, &app().settings());
        // SAFETY: valid list; strings outlive the calls.
        unsafe {
            SendMessageW(h, LB_RESETCONTENT, 0, 0);
            for it in &items {
                let b = w(it);
                SendMessageW(h, LB_ADDSTRING, 0, b.as_ptr() as LPARAM);
            }
        }
        self.update_remove(kind);
    }

    fn selected_in(&self, kind: ListKind) -> Option<usize> {
        let h = self.find_kind(|k| matches!(k, Kind::List(x) if *x == kind))?;
        // SAFETY: valid list.
        let i = unsafe { SendMessageW(h, LB_GETCURSEL, 0, 0) };
        (i >= 0).then_some(i as usize)
    }

    fn update_remove(&self, kind: ListKind) {
        let btn = match kind {
            ListKind::Roots => Btn::RemoveRoot,
            ListKind::Excludes => Btn::RemoveExclude,
            ListKind::Names => Btn::RemoveName,
        };
        let on = self.selected_in(kind).is_some();
        if let Some(h) = self.find_kind(|k| matches!(k, Kind::Button(b) if *b == btn)) {
            // SAFETY: valid control.
            unsafe { EnableWindow(h, on as i32) };
        }
    }

    fn set_note(&self, text: &str) {
        if let Some(h) = self.find_kind(|k| matches!(k, Kind::Error)) {
            let b = w(text);
            // SAFETY: valid control.
            unsafe {
                SetWindowTextW(h, b.as_ptr());
                ShowWindow(h, SW_SHOW);
            }
        }
    }

    fn button(&self, b: Btn) {
        let a = app();
        let owner = self.hwnd.get();
        match b {
            Btn::ResetWidget => self.apply(|s| {
                s.widget_placed = false;
                s.widget_x = 0;
                s.widget_y = 0;
            }),
            Btn::ShowWidget => {
                self.apply(|s| {
                    if s.mode == Mode::Launcher {
                        s.mode = Mode::Both;
                    }
                });
                self.build();
            }
            Btn::PauseResume => {
                self.apply(|s| s.index_paused = !s.index_paused);
                self.refresh_status();
            }
            Btn::Rebuild => a.engine().rebuild(),
            Btn::ClearHistory => {
                if confirm(owner, tr(M::ClearHistoryConfirm)) {
                    a.engine().clear_history();
                    self.set_note(tr(M::HistoryCleared));
                }
            }
            Btn::ClearCache => {
                if confirm(owner, tr(M::ClearCacheConfirm)) {
                    a.engine().clear_cache();
                    a.icons.clear();
                    self.set_note(tr(M::CacheCleared));
                }
            }
            Btn::OpenData => a.exec(Exec::Open(a.engine().data_dir().display().to_string())),
            Btn::ThirdParty => {
                let p = util::exe_dir().join("THIRD-PARTY-NOTICES.txt");
                if p.exists() {
                    a.exec(Exec::Open(p.display().to_string()));
                } else {
                    let (t, c) = (w(tr(M::NoThirdParty)), w(tr(M::SettingsTitle)));
                    // SAFETY: modal message box.
                    unsafe { MessageBoxW(owner, t.as_ptr(), c.as_ptr(), MB_OK | MB_ICONINFORMATION) };
                }
            }
            Btn::Restore => {
                if confirm(owner, tr(M::RestoreConfirm)) {
                    let cur = a.settings();
                    // Keep what was explicitly chosen about indexing and
                    // sign-in so restoring never triggers a surprise re-index
                    // or registry change.
                    let s = Settings {
                        index_roots: cur.index_roots.clone(),
                        exclude_paths: cur.exclude_paths.clone(),
                        exclude_names: cur.exclude_names.clone(),
                        start_with_windows: cur.start_with_windows,
                        ..Settings::default()
                    };
                    a.apply_settings(s);
                    self.build();
                }
            }
            Btn::AddRoot | Btn::AddExclude => {
                let title = if b == Btn::AddRoot { tr(M::ChooseFolder) } else { tr(M::ChooseExcluded) };
                if let Some(p) = browse_folder(owner, title).and_then(|p| normalize_folder(&p)) {
                    self.apply(|s| {
                        let v = if b == Btn::AddRoot { &mut s.index_roots } else { &mut s.exclude_paths };
                        if !v.iter().any(|x| x.eq_ignore_ascii_case(&p)) {
                            v.push(p.clone());
                        }
                    });
                    self.reload_list(if b == Btn::AddRoot { ListKind::Roots } else { ListKind::Excludes });
                }
            }
            Btn::RemoveRoot | Btn::RemoveExclude | Btn::RemoveName => {
                let kind = match b {
                    Btn::RemoveRoot => ListKind::Roots,
                    Btn::RemoveExclude => ListKind::Excludes,
                    _ => ListKind::Names,
                };
                if let Some(i) = self.selected_in(kind) {
                    self.apply(|s| {
                        let v = match kind {
                            ListKind::Roots => &mut s.index_roots,
                            ListKind::Excludes => &mut s.exclude_paths,
                            ListKind::Names => &mut s.exclude_names,
                        };
                        if i < v.len() {
                            v.remove(i);
                        }
                    });
                    self.reload_list(kind);
                }
            }
            Btn::AddName => {
                let Some(e) = self.find_kind(|k| matches!(k, Kind::NameEdit)) else { return };
                let text = window_text(e);
                let t = text.trim().to_string();
                if t.is_empty() || t.contains('\\') || t.contains('/') || t.len() > 128 {
                    let (m, c) = (w(tr(M::InvalidName)), w(tr(M::SettingsTitle)));
                    // SAFETY: modal message box.
                    unsafe { MessageBoxW(owner, m.as_ptr(), c.as_ptr(), MB_OK | MB_ICONWARNING) };
                    return;
                }
                self.apply(|s| {
                    if !s.exclude_names.iter().any(|x| x.eq_ignore_ascii_case(&t)) {
                        s.exclude_names.push(t.clone());
                    }
                });
                let empty = [0u16];
                // SAFETY: clears the edit.
                unsafe { SetWindowTextW(e, empty.as_ptr()) };
                self.reload_list(ListKind::Names);
            }
        }
    }

    fn command(&self, id: i32, code: u32, ctl: HWND) {
        if self.building.get() {
            return;
        }
        let Some((hwnd, kind, err)) = self.find(id) else { return };
        if hwnd != ctl {
            return;
        }
        match kind {
            Kind::Check(set) if code == BN_CLICKED => {
                // SAFETY: valid control.
                let on = unsafe { SendMessageW(hwnd, BM_GETCHECK, 0, 0) } == 1;
                self.apply(|s| set(s, on));
                if self.page.get() == Page::General {
                    self.refresh_hotkey_status();
                }
            }
            Kind::Choice(get, set) if code == CBN_SELCHANGE => {
                // SAFETY: valid control.
                let i = unsafe { SendMessageW(hwnd, CB_GETCURSEL, 0, 0) };
                if i >= 0 && get(&app().settings()) != i as usize {
                    let lang_before = app().settings().language.clone();
                    let mode_before = app().settings().mode;
                    self.apply(|s| set(s, i as usize));
                    let s = app().settings();
                    if s.language != lang_before {
                        // Rebuild texts in the new language.
                        let t = w(tr(M::SettingsTitle));
                        // SAFETY: valid window.
                        unsafe { SetWindowTextW(self.hwnd.get(), t.as_ptr()) };
                        self.rebuild_nav();
                        self.build();
                    } else if s.mode != mode_before && self.page.get() == Page::Widget {
                        self.build();
                    } else if s.accent.is_some() && self.page.get() == Page::Appearance {
                        // Show the colour now in use.
                        if let Some(t) = self.find_kind(|k| matches!(k, Kind::Text(..))) {
                            let b = w(&s.accent.map_or_else(String::new, |c| format!("#{c:06X}")));
                            self.building.set(true);
                            // SAFETY: valid edit.
                            unsafe { SetWindowTextW(t, b.as_ptr()) };
                            self.building.set(false);
                        }
                    }
                    self.repaint_nav();
                }
            }
            Kind::Text(set) if code == EN_CHANGE => {
                let text = window_text(hwnd);
                let mut probe = (*app().settings()).clone();
                let ok = set(&mut probe, &text);
                // SAFETY: valid control.
                unsafe { ShowWindow(err, if ok || text.trim().is_empty() { SW_HIDE } else { SW_SHOW }) };
                if ok {
                    app().apply_settings(probe);
                    self.sync_enabled();
                    self.repaint_nav();
                }
            }
            Kind::Button(b) if code == BN_CLICKED => self.button(b),
            Kind::List(k) if code == LBN_SELCHANGE => self.update_remove(k),
            _ => {}
        }
    }

    fn rebuild_nav(&self) {
        let nav = self.nav.get();
        // SAFETY: valid list; strings outlive the calls.
        unsafe {
            SendMessageW(nav, LB_RESETCONTENT, 0, 0);
            for p in PAGES {
                let b = w(p.title());
                SendMessageW(nav, LB_ADDSTRING, 0, b.as_ptr() as LPARAM);
            }
            SendMessageW(nav, LB_SETCURSEL, idx_of(&PAGES, self.page.get()), 0);
        }
    }

    fn repaint_nav(&self) {
        // SAFETY: repaint request.
        unsafe { InvalidateRect(self.nav.get(), std::ptr::null(), 0) };
    }

    fn draw_nav(&self, dis: &DRAWITEMSTRUCT) {
        if dis.itemID == u32::MAX {
            return;
        }
        let rc = dis.rcItem;
        let (wd, ht) = (rc.right - rc.left, rc.bottom - rc.top);
        let mut slot = self.nav_canvas.borrow_mut();
        if slot.as_ref().is_none_or(|c| c.w != wd || c.h != ht) {
            *slot = Canvas::new(wd, ht);
        }
        let Some(cv) = slot.as_mut() else { return };
        let c = colors();
        let dpi = self.dpi.get();
        let sel = dis.itemState & ODS_SELECTED != 0;
        let hc = theme::high_contrast();
        cv.fill(0, 0, wd, ht, c.nav);
        if sel {
            if hc {
                cv.fill(0, 0, wd, ht, c.sel);
            } else {
                cv.round_rect(0.0, px(2.0, dpi) as f32, wd as f32, (ht - px(4.0, dpi)) as f32, px(6.0, dpi) as f32, c.sel, 1.0);
                let bh = (ht as f32 * 0.42).round();
                cv.round_rect(px(1.0, dpi) as f32, (ht as f32 - bh) / 2.0, px(3.0, dpi) as f32, bh, px(1.5, dpi) as f32, c.accent, 1.0);
            }
        }
        let fonts = if sel { self.bold.borrow() } else { self.font.borrow() };
        if let (Some(f), Some(p)) = (fonts.as_ref(), PAGES.get(dis.itemID as usize)) {
            let t = Text { dc: cv.dc, font: f };
            let s: Vec<u16> = p.title().encode_utf16().collect();
            let fg = if sel && hc { sys(COLOR_HIGHLIGHTTEXT) } else { c.text };
            t.draw(&s, px(16.0, dpi), (ht - t.line_height()) / 2, fg);
        }
        cv.present(dis.hDC, rc.left, rc.top);
    }

    fn paint_page(&self, hwnd: HWND, dc: HDC) {
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: valid window and DC.
        unsafe {
            GetClientRect(hwnd, &mut rc);
            let br = GetSysColorBrush(COLOR_WINDOW);
            FillRect(dc, &rc, br);
        }
        if self.page.get() == Page::About {
            let dpi = self.dpi.get();
            let size = px(64.0, dpi);
            let mut logo = self.logo.borrow_mut();
            if logo.as_ref().is_none_or(|(s, _)| *s != size) {
                *logo = Some((size, seek_core::art::logo(size as usize).to_bgra_premul()));
            }
            if let (Some((_, img)), Some(mut cv)) = (logo.as_ref(), Canvas::new(size, size)) {
                cv.fill(0, 0, size, size, colors().bg);
                cv.blit(0, 0, size, size, img);
                cv.present(dc, px(28.0, dpi), px(20.0, dpi) + px(44.0, dpi) - self.scroll.get());
            }
        }
    }
}

fn window_text(h: HWND) -> String {
    // SAFETY: buffer sized from the length.
    unsafe {
        let n = GetWindowTextLengthW(h).max(0) as usize;
        let mut b = vec![0u16; n + 1];
        let got = GetWindowTextW(h, b.as_mut_ptr(), b.len() as i32).max(0) as usize;
        String::from_utf16_lossy(&b[..got])
    }
}

type WndProc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(a) = try_app() else {
        // SAFETY: default processing.
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    };
    let ui = &a.settings_ui;
    match msg {
        WM_SIZE => {
            if !ui.nav.get().is_null() {
                ui.layout();
                ui.build();
            }
            return 0;
        }
        WM_ERASEBKGND => {
            let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            // SAFETY: valid DC from the message.
            unsafe {
                GetClientRect(hwnd, &mut rc);
                let br = CreateSolidBrush(theme::cref(colors().nav));
                FillRect(wp as HDC, &rc, br);
                DeleteObject(br);
            }
            return 1;
        }
        WM_COMMAND => {
            if loword(wp) as i32 == ID_NAV && hiword(wp) as u32 == LBN_SELCHANGE {
                // SAFETY: valid list.
                let i = unsafe { SendMessageW(ui.nav.get(), LB_GETCURSEL, 0, 0) };
                if let Some(p) = PAGES.get(i.max(0) as usize)
                    && *p != ui.page.get()
                {
                    ui.select_page(*p);
                }
                return 0;
            }
        }
        WM_DRAWITEM => {
            // SAFETY: lParam is a DRAWITEMSTRUCT.
            let dis = unsafe { &*(lp as *const DRAWITEMSTRUCT) };
            ui.draw_nav(dis);
            return 1;
        }
        WM_MEASUREITEM => {
            // SAFETY: lParam is a MEASUREITEMSTRUCT.
            let mis = unsafe { &mut *(lp as *mut MEASUREITEMSTRUCT) };
            mis.itemHeight = px(38.0, ui.dpi.get()) as u32;
            return 1;
        }
        WM_CTLCOLORLISTBOX => {
            // SAFETY: valid DC.
            unsafe { SetBkColor(wp as HDC, theme::cref(colors().nav)) };
        }
        WM_TIMER if wp == TIMER_STATUS => {
            if ui.page.get() == Page::Indexing {
                ui.refresh_status();
            } else {
                // SAFETY: stop our timer.
                unsafe { KillTimer(hwnd, TIMER_STATUS) };
            }
            return 0;
        }
        WM_DPICHANGED => {
            ui.make_fonts(loword(wp) as u32);
            // SAFETY: lParam is the suggested RECT.
            let r = unsafe { &*(lp as *const RECT) };
            // SAFETY: valid window.
            unsafe {
                SendMessageW(ui.nav.get(), LB_SETITEMHEIGHT, 0, px(38.0, ui.dpi.get()) as LPARAM);
                SetWindowPos(hwnd, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            ui.layout();
            ui.build();
            return 0;
        }
        WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_THEMECHANGED => {
            // SAFETY: repaint everything with the new colours.
            unsafe { RedrawWindow(hwnd, std::ptr::null(), std::ptr::null_mut(), RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN) };
        }
        WM_GETMINMAXINFO => {
            // SAFETY: lParam is a MINMAXINFO.
            let mm = unsafe { &mut *(lp as *mut MINMAXINFO) };
            let d = ui.dpi.get().max(96);
            mm.ptMinTrackSize = POINT { x: px(640.0, d), y: px(420.0, d) };
            return 0;
        }
        WM_CLOSE => {
            // SAFETY: valid window.
            unsafe { DestroyWindow(hwnd) };
            return 0;
        }
        WM_DESTROY => {
            ui.ctls.borrow_mut().clear();
            ui.hwnd.set(std::ptr::null_mut());
            ui.nav.set(std::ptr::null_mut());
            ui.page_wnd.set(std::ptr::null_mut());
            a.save_now();
            if ui.capturing.replace(false) {
                let s = a.settings();
                a.register_hotkey(&s);
            }
            return 0;
        }
        _ => {}
    }
    // SAFETY: default processing.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

unsafe extern "system" fn page_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(a) = try_app() else {
        // SAFETY: default processing.
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    };
    let ui = &a.settings_ui;
    match msg {
        WM_COMMAND => {
            ui.command(loword(wp) as i32, hiword(wp) as u32, lp as HWND);
            return 0;
        }
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            // SAFETY: paired BeginPaint/EndPaint.
            unsafe {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let dc = BeginPaint(hwnd, &mut ps);
                ui.paint_page(hwnd, dc);
                EndPaint(hwnd, &ps);
            }
            return 0;
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
            let dc = wp as HDC;
            let ctl = lp as HWND;
            let c = colors();
            let is_error = ui.ctls.borrow().iter().any(|x| x.hwnd == ctl && matches!(x.kind, Kind::Error));
            // SAFETY: valid DC.
            unsafe {
                SetTextColor(dc, theme::cref(if is_error { c.error } else { c.text }));
                SetBkColor(dc, theme::cref(c.bg));
                SetBkMode(dc, TRANSPARENT as i32);
                return GetSysColorBrush(COLOR_WINDOW) as LRESULT;
            }
        }
        WM_SIZE => {
            ui.update_scrollbar();
            return 0;
        }
        WM_VSCROLL => {
            let code = loword(wp) as i32;
            let line = px(40.0, ui.dpi.get());
            let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            // SAFETY: valid window.
            unsafe { GetClientRect(hwnd, &mut rc) };
            let cur = ui.scroll.get();
            let pos = match code {
                0 => cur - line,            // SB_LINEUP
                1 => cur + line,            // SB_LINEDOWN
                2 => cur - rc.bottom,       // SB_PAGEUP
                3 => cur + rc.bottom,       // SB_PAGEDOWN
                4 | 5 => hiword(wp) as i32, // SB_THUMBPOSITION / SB_THUMBTRACK
                6 => 0,                     // SB_TOP
                7 => i32::MAX / 2,          // SB_BOTTOM
                _ => cur,
            };
            ui.scroll_to(pos);
            return 0;
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as i16 as i32;
            ui.scroll_to(ui.scroll.get() - delta * px(48.0, ui.dpi.get()) / 120);
            return 0;
        }
        _ => {}
    }
    // SAFETY: default processing.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

unsafe extern "system" fn nav_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    if msg == WM_ERASEBKGND {
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: valid DC from the message.
        unsafe {
            GetClientRect(hwnd, &mut rc);
            let br = CreateSolidBrush(theme::cref(colors().nav));
            FillRect(wp as HDC, &rc, br);
            DeleteObject(br);
        }
        return 1;
    }
    // SAFETY: default processing.
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}

/// Shortcut capture box: shows the combination being pressed and applies
/// it when a non-modifier key completes it. Tab still moves focus.
unsafe extern "system" fn hotkey_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    let Some(a) = try_app() else {
        // SAFETY: default processing.
        return unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
    };
    let ui = &a.settings_ui;
    // SAFETY: GetKeyState has no preconditions.
    let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k as i32) } < 0;
    match msg {
        WM_GETDLGCODE => {
            // Let Tab (without modifiers) move focus; capture everything else.
            if lp != 0 {
                // SAFETY: lParam points to the MSG being processed.
                let m = unsafe { &*(lp as *const MSG) };
                if m.wParam == VK_TAB as usize && !down(VK_CONTROL) && !down(VK_MENU) {
                    // SAFETY: default processing.
                    return unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
                }
            }
            return (DLGC_WANTALLKEYS | DLGC_WANTCHARS) as LRESULT;
        }
        WM_SETFOCUS => {
            // Free the current shortcut so it can be pressed here.
            ui.capturing.set(true);
            crate::system::unregister_hotkey(a.main, 1);
            let t = w(tr(M::SetHotkeyKeys));
            // SAFETY: valid control.
            unsafe { SetWindowTextW(hwnd, t.as_ptr()) };
        }
        WM_KILLFOCUS => {
            if ui.capturing.replace(false) {
                let s = a.settings();
                a.register_hotkey(&s);
                let t = w(&s.hotkey);
                // SAFETY: valid control.
                unsafe { SetWindowTextW(hwnd, t.as_ptr()) };
                ui.refresh_hotkey_status();
            }
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let vk = wp as u16;
            let is_mod =
                matches!(vk, VK_SHIFT | VK_CONTROL | VK_MENU | VK_LWIN | VK_RWIN | VK_LSHIFT | VK_RSHIFT | VK_LCONTROL | VK_RCONTROL | VK_LMENU | VK_RMENU);
            let hk = Hotkey {
                ctrl: down(VK_CONTROL),
                alt: down(VK_MENU),
                shift: down(VK_SHIFT),
                win: down(VK_LWIN) || down(VK_RWIN),
                vk: if is_mod { 0 } else { vk },
            };
            let any_mod = hk.ctrl || hk.alt || hk.win;
            let fkey = (VK_F1..=VK_F24).contains(&vk);
            if !is_mod && (any_mod || fkey) {
                let text = hk.to_string();
                if Hotkey::parse(&text).is_some() {
                    let b = w(&text);
                    // SAFETY: valid control.
                    unsafe { SetWindowTextW(hwnd, b.as_ptr()) };
                    ui.capturing.set(false);
                    ui.apply(|s| s.hotkey = text.clone());
                    // apply_settings re-registers only on change; make sure.
                    let s = a.settings();
                    a.register_hotkey(&s);
                    ui.refresh_hotkey_status();
                }
            } else if !is_mod && vk == VK_ESCAPE {
                // SAFETY: move focus away, which restores the shortcut.
                unsafe { SetFocus(ui.nav.get()) };
            }
            return 0;
        }
        WM_CHAR | WM_SYSCHAR | WM_KEYUP | WM_SYSKEYUP => return 0,
        _ => {}
    }
    // SAFETY: default processing.
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}
