//! The settings window. Every option is a standard Win32 control, so
//! keyboard navigation, screen readers and high-contrast themes work as in
//! any Windows dialog; Seek only paints them: switches and buttons through
//! the common controls' custom-draw notification, drop-downs, fields and
//! lists through owner drawing, all from the shared palette so the window
//! matches the launcher in light, dark and high-contrast themes. Changes
//! apply immediately and are saved atomically (debounced) by
//! `App::apply_settings`.

use std::cell::{Cell, RefCell};

use seek_core::art::Symbol;
use seek_core::hotkey::Hotkey;
use seek_core::i18n::{self, M, fmt, tr};
use seek_core::settings::*;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::SystemServices::{SS_LEFT, SS_NOPREFIX};
use windows_sys::Win32::UI::Controls::{
    CDDS_PREPAINT, CDIS_DISABLED, CDIS_FOCUS, CDIS_HOT, CDIS_SELECTED, CDIS_SHOWKEYBOARDCUES, CDRF_DODEFAULT, CDRF_SKIPDEFAULT, COMBOBOXINFO, DRAWITEMSTRUCT,
    EM_LIMITTEXT, GetComboBoxInfo, MEASUREITEMSTRUCT, NM_CUSTOMDRAW, NMCUSTOMDRAW, NMHDR, ODS_DISABLED, ODS_SELECTED, ODT_COMBOBOX, ODT_LISTBOX, WM_MOUSELEAVE,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::{
    BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, DefSubclassProc, SHBrowseForFolderW, SHGetPathFromIDListW, SetWindowSubclass,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::app::{app, hinstance, try_app};
use crate::gfx::{Canvas, Font, Text, display_face, ui_face};
use crate::shell::Exec;
use crate::theme::{Palette, mix};
use crate::util::{self, hiword, loword, px, w};

const CLASS: &str = "SeekSettings";
const PAGE_CLASS: &str = "SeekSettingsPage";
const ID_NAV: i32 = 10;
const FIRST_ID: i32 = 1000;
const TIMER_STATUS: usize = 1;

// Geometry in DIPs.
const NAV_W: f32 = 248.0;
const NAV_ITEM_H: f32 = 38.0;
const NAV_TOP: f32 = 66.0;
const PAGE_PAD_X: f32 = 40.0;
const PAGE_MAX_W: f32 = 700.0;
const ROW_H: f32 = 54.0;
const FIELD_H: f32 = 34.0;
const CHOICE_W: f32 = 280.0;
const LIST_ITEM_H: f32 = 34.0;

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

    fn symbol(self) -> Symbol {
        match self {
            Page::General => Symbol::Gear,
            Page::Appearance => Symbol::Contrast,
            Page::Launcher => Symbol::Search,
            Page::Widget => Symbol::Widget,
            Page::Search => Symbol::Sliders,
            Page::Indexing => Symbol::Folder,
            Page::Privacy => Symbol::Shield,
            Page::About => Symbol::Info,
        }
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ListKind {
    Roots,
    Excludes,
    Names,
}

#[derive(Clone)]
enum Kind {
    /// Labels and headings.
    Static,
    /// Secondary text.
    Note,
    Title,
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
    /// Field frame painted by the page (content coordinates).
    frame: Option<RECT>,
    /// Filled accent button.
    primary: bool,
}

struct Fonts {
    body: Font,
    body_b: Font,
    small: Font,
    title: Font,
    brand: Font,
}

/// Brushes for WM_CTLCOLOR*, rebuilt when the palette changes.
struct Brushes {
    bg: HBRUSH,
    field: HBRUSH,
}

impl Drop for Brushes {
    fn drop(&mut self) {
        // SAFETY: brushes created by us.
        unsafe {
            DeleteObject(self.bg);
            DeleteObject(self.field);
        }
    }
}

pub struct SettingsUi {
    hwnd: Cell<HWND>,
    nav: Cell<HWND>,
    page_wnd: Cell<HWND>,
    page: Cell<Page>,
    ctls: RefCell<Vec<Ctl>>,
    fonts: RefCell<Option<Fonts>>,
    brushes: RefCell<Option<Brushes>>,
    dpi: Cell<u32>,
    scroll: Cell<i32>,
    content_h: Cell<i32>,
    /// Row dividers (content y, x0, x1).
    dividers: RefCell<Vec<(i32, i32, i32)>>,
    nav_hover: Cell<i32>,
    nav_tracking: Cell<bool>,
    /// Control under the mouse (drop-downs track their own hover).
    hover: Cell<HWND>,
    /// Scroll-thumb drag: (mouse y at start, scroll at start).
    drag: Cell<Option<(i32, i32)>>,
    canvas: RefCell<Option<Canvas>>,
    registered: Cell<bool>,
    building: Cell<bool>,
    capturing: Cell<bool>,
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

fn alert(owner: HWND, text: &str) {
    let (t, c) = (w(text), w(tr(M::SettingsTitle)));
    // SAFETY: modal message box; `owner` is our window.
    unsafe { MessageBoxW(owner, t.as_ptr(), c.as_ptr(), MB_OK | MB_ICONINFORMATION) };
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
    dividers: Vec<(i32, i32, i32)>,
}

impl Builder<'_> {
    fn d(&self, v: f32) -> i32 {
        px(v, self.dpi)
    }

    fn font(&self, f: impl Fn(&Fonts) -> &Font) -> HFONT {
        self.ui.fonts.borrow().as_ref().map_or(std::ptr::null_mut(), |x| f(x).h)
    }

    #[allow(clippy::too_many_arguments)]
    fn make(&mut self, class: &str, text: &str, style: u32, ex: u32, x: i32, y: i32, w: i32, h: i32, font: HFONT) -> (i32, HWND) {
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
                y,
                w,
                h,
                self.parent,
                id as usize as HMENU,
                hinstance(),
                std::ptr::null(),
            )
        };
        // SAFETY: the font outlives the control (recreated only with the page).
        unsafe { SendMessageW(hwnd, WM_SETFONT, font as WPARAM, 0) };
        (id, hwnd)
    }

    fn push(&mut self, id: i32, hwnd: HWND, kind: Kind) -> usize {
        self.out.push(Ctl { id, hwnd, kind, error: std::ptr::null_mut(), enabled: None, frame: None, primary: false });
        self.out.len() - 1
    }

    fn text_h(&self, font: HFONT) -> i32 {
        // SAFETY: a screen DC only for measuring.
        unsafe {
            let dc = GetDC(std::ptr::null_mut());
            let old = SelectObject(dc, font);
            let mut tm: TEXTMETRICW = std::mem::zeroed();
            GetTextMetricsW(dc, &mut tm);
            SelectObject(dc, old);
            ReleaseDC(std::ptr::null_mut(), dc);
            tm.tmHeight
        }
    }

    /// Height of `text` wrapped to the page width.
    fn wrapped_h(&self, text: &str, font: HFONT, width: i32) -> i32 {
        let mut b: Vec<u16> = text.encode_utf16().collect();
        let mut rc = RECT { left: 0, top: 0, right: width, bottom: 0 };
        // SAFETY: a screen DC only for measuring.
        unsafe {
            let dc = GetDC(std::ptr::null_mut());
            let old = SelectObject(dc, font);
            DrawTextW(dc, b.as_mut_ptr(), b.len() as i32, &mut rc, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
            SelectObject(dc, old);
            ReleaseDC(std::ptr::null_mut(), dc);
        }
        rc.bottom
    }

    fn title(&mut self, text: &str) {
        let f = self.font(|f| &f.title);
        let h = self.text_h(f);
        let (id, hw) = self.make("STATIC", text, SS_NOPREFIX, 0, self.x, self.y, self.w, h, f);
        self.push(id, hw, Kind::Title);
        self.y += h + self.d(18.0);
    }

    /// A section heading.
    fn header(&mut self, text: &str) {
        self.y += self.d(22.0);
        let f = self.font(|f| &f.body_b);
        let h = self.text_h(f);
        let (id, hw) = self.make("STATIC", text, SS_NOPREFIX, 0, self.x, self.y, self.w, h, f);
        self.push(id, hw, Kind::Static);
        self.y += h + self.d(6.0);
    }

    /// A paragraph of secondary text.
    fn note(&mut self, text: &str) -> HWND {
        let f = self.font(|f| &f.small);
        let h = self.wrapped_h(text, f, self.w);
        let (id, hw) = self.make("STATIC", text, SS_NOPREFIX | SS_LEFT, 0, self.x, self.y, self.w, h, f);
        self.push(id, hw, Kind::Note);
        self.y += h + self.d(10.0);
        hw
    }

    /// A hairline below the row just added; the next row starts under it.
    fn divider(&mut self) {
        self.dividers.push((self.y, self.x, self.x + self.w));
        self.y += 1;
    }

    /// A switch row: the whole row is one check box (click anywhere).
    fn check(&mut self, text: &str, get: GetB, set: SetB) -> usize {
        let h = self.d(ROW_H);
        let f = self.font(|f| &f.body);
        let (id, hw) = self.make("BUTTON", text, WS_TABSTOP | BS_AUTOCHECKBOX as u32, 0, self.x, self.y, self.w, h, f);
        // SAFETY: valid control.
        unsafe { SendMessageW(hw, BM_SETCHECK, get(&app().settings()) as usize, 0) };
        let i = self.push(id, hw, Kind::Check(set));
        self.y += h;
        self.divider();
        i
    }

    /// Label on the left of a row of height `h`; returns its STATIC.
    fn label(&mut self, text: &str, h: i32, width: i32) -> HWND {
        let f = self.font(|f| &f.body);
        let lh = self.text_h(f);
        let (id, hw) = self.make("STATIC", text, SS_NOPREFIX | SS_LEFT, 0, self.x, self.y + (h - lh) / 2, width, lh, f);
        self.push(id, hw, Kind::Static);
        hw
    }

    fn choice(&mut self, label: &str, options: &[String], get: GetI, set: SetI) -> usize {
        let h = self.d(ROW_H);
        let cw = self.d(CHOICE_W).min(self.w / 2);
        self.label(label, h, self.w - cw - self.d(16.0));
        let cx = self.x + self.w - cw;
        let f = self.font(|f| &f.body);
        let style = WS_TABSTOP | WS_VSCROLL | (CBS_DROPDOWNLIST | CBS_OWNERDRAWFIXED | CBS_HASSTRINGS) as u32;
        let (id, hw) = self.make("COMBOBOX", "", style, 0, cx, self.y, cw, self.d(400.0), f);
        // SAFETY: valid combo box; strings outlive the calls.
        unsafe {
            for o in options {
                let b = w(o);
                SendMessageW(hw, CB_ADDSTRING, 0, b.as_ptr() as LPARAM);
            }
            SendMessageW(hw, CB_SETCURSEL, get(&app().settings()).min(options.len().saturating_sub(1)), 0);
            SendMessageW(hw, windows_sys::Win32::UI::Controls::CB_SETMINVISIBLE, options.len().max(1), 0);
            SetWindowSubclass(hw, Some(combo_proc), 5, 0);
            let mut cbi: COMBOBOXINFO = std::mem::zeroed();
            cbi.cbSize = size_of::<COMBOBOXINFO>() as u32;
            if GetComboBoxInfo(hw, &mut cbi) != 0 && !cbi.hwndList.is_null() {
                SetWindowSubclass(cbi.hwndList, Some(droplist_proc), 6, 0);
            }
            // Centre the closed box in the row.
            let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            GetWindowRect(hw, &mut rc);
            let ch = rc.bottom - rc.top;
            SetWindowPos(hw, std::ptr::null_mut(), cx, self.y + (h - ch) / 2, cw, ch, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        crate::com::set_accessible_name(hw, label);
        let i = self.push(id, hw, Kind::Choice(get, set));
        self.y += h;
        self.divider();
        i
    }

    /// A text field framed by the page at (x, y, w); returns its index.
    #[allow(clippy::too_many_arguments)]
    fn field(&mut self, text: &str, style: u32, x: i32, y: i32, fw: i32, kind: Kind, limit: usize) -> usize {
        let f = self.font(|f| &f.body);
        let lh = self.text_h(f);
        let fh = self.d(FIELD_H);
        let inset = self.d(11.0);
        let (id, hw) = self.make("EDIT", text, WS_TABSTOP | ES_AUTOHSCROLL as u32 | style, 0, x + inset, y + (fh - lh) / 2, fw - 2 * inset, lh, f);
        // SAFETY: valid edit.
        unsafe { SendMessageW(hw, EM_LIMITTEXT, limit, 0) };
        let i = self.push(id, hw, kind);
        self.out[i].frame = Some(RECT { left: x, top: y, right: x + fw, bottom: y + fh });
        i
    }

    fn text(&mut self, label: &str, get: GetS, set: SetS, err: M) -> usize {
        let h = self.d(ROW_H);
        let cw = self.d(CHOICE_W).min(self.w / 2);
        self.label(label, h, self.w - cw - self.d(16.0));
        let cx = self.x + self.w - cw;
        let i = self.field(&get(&app().settings()), 0, cx, self.y + (h - self.d(FIELD_H)) / 2, cw, Kind::Text(set), 512);
        crate::com::set_accessible_name(self.out[i].hwnd, label);
        self.y += h;
        let f = self.font(|f| &f.small);
        let eh = self.text_h(f) * 2;
        let (eid, ehw) = self.make("STATIC", tr(err), SS_NOPREFIX | SS_LEFT, 0, cx, self.y - self.d(6.0), cw, eh, f);
        // SAFETY: hidden until the value is invalid.
        unsafe { ShowWindow(ehw, SW_HIDE) };
        self.out[i].error = ehw;
        self.push(eid, ehw, Kind::Error);
        self.divider();
        i
    }

    fn buttons(&mut self, list: &[(&str, Btn)]) -> Vec<HWND> {
        let h = self.d(FIELD_H);
        // Buttons keep a few pixels around them for the focus ring; shift
        // left so the visible edge lines up with the labels above.
        let mut x = self.x - self.d(3.0);
        let mut v = Vec::new();
        let f = self.font(|f| &f.body);
        for (label, b) in list {
            let tw = {
                let fonts = self.ui.fonts.borrow();
                // SAFETY: a screen DC only for measuring.
                let dc = unsafe { GetDC(std::ptr::null_mut()) };
                let wv: Vec<u16> = label.encode_utf16().collect();
                let tw = fonts.as_ref().map_or(80, |f| Text { dc, font: &f.body }.width(&wv));
                // SAFETY: releases the DC.
                unsafe { ReleaseDC(std::ptr::null_mut(), dc) };
                tw
            };
            let bw = (tw + self.d(36.0)).max(self.d(110.0));
            let (id, hw) = self.make("BUTTON", label, WS_TABSTOP | BS_PUSHBUTTON as u32, 0, x, self.y, bw, h, f);
            self.push(id, hw, Kind::Button(*b));
            v.push(hw);
            x += bw + self.d(8.0);
        }
        self.y += h + self.d(12.0);
        v
    }

    fn list(&mut self, kind: ListKind, items: &[String], label: &str, add: (&str, Btn), remove: Btn) {
        let bw = self.d(120.0);
        let lw = self.w - bw - self.d(12.0);
        let ih = self.d(LIST_ITEM_H);
        let rows = items.len().max(1) as i32;
        let h = ih * rows + self.d(8.0);
        let f = self.font(|f| &f.body);
        let pad = self.d(4.0);
        let (id, hw) = self.make(
            "LISTBOX",
            "",
            WS_TABSTOP | (LBS_NOTIFY | LBS_NOINTEGRALHEIGHT | LBS_OWNERDRAWFIXED | LBS_HASSTRINGS) as u32,
            0,
            self.x + pad,
            self.y + pad,
            lw - 2 * pad,
            h - 2 * pad,
            f,
        );
        // SAFETY: valid list; strings outlive the calls.
        unsafe {
            SetWindowSubclass(hw, Some(list_proc), 7, 0);
            SendMessageW(hw, LB_SETITEMHEIGHT, 0, ih as LPARAM);
            for it in items {
                let b = w(it);
                SendMessageW(hw, LB_ADDSTRING, 0, b.as_ptr() as LPARAM);
            }
        }
        crate::com::set_accessible_name(hw, label);
        let i = self.push(id, hw, Kind::List(kind));
        self.out[i].frame = Some(RECT { left: self.x, top: self.y, right: self.x + lw, bottom: self.y + h });
        let bx = self.x + lw + self.d(12.0);
        let bh = self.d(FIELD_H);
        let mut ay = self.y;
        if kind == ListKind::Names {
            let e = self.field("", 0, bx, ay, bw, Kind::NameEdit, 128);
            let hint = w(tr(M::FolderNameHint));
            // SAFETY: valid edit; the cue text is copied by the control.
            unsafe { SendMessageW(self.out[e].hwnd, windows_sys::Win32::UI::Controls::EM_SETCUEBANNER, 1, hint.as_ptr() as LPARAM) };
            crate::com::set_accessible_name(self.out[e].hwnd, tr(M::FolderNameHint));
            ay += bh + self.d(8.0);
        }
        let (aid, ahw) = self.make("BUTTON", add.0, WS_TABSTOP | BS_PUSHBUTTON as u32, 0, bx, ay, bw, bh, f);
        let a = self.push(aid, ahw, Kind::Button(add.1));
        self.out[a].primary = true;
        let (rid, rhw) = self.make("BUTTON", tr(M::Remove), WS_TABSTOP | BS_PUSHBUTTON as u32, 0, bx, ay + bh + self.d(8.0), bw, bh, f);
        // SAFETY: disabled until an item is selected.
        unsafe { EnableWindow(rhw, 0) };
        self.push(rid, rhw, Kind::Button(remove));
        let used = h.max(ay - self.y + 2 * bh + self.d(8.0));
        self.y += used + self.d(10.0);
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
    v.push(("custom".into(), tr(M::SetCustomName).to_string()));
    v
}

fn languages() -> Vec<(String, String)> {
    i18n::available(Some(&util::exe_dir().join("locales")))
}

fn accent_index(s: &Settings) -> usize {
    match s.accent {
        Accent::Seek => 0,
        Accent::System => 1,
        Accent::Custom(_) => 2,
    }
}

fn accent_hex(s: &Settings) -> String {
    match s.accent {
        Accent::Custom(c) => format!("#{c:06X}"),
        _ => format!("#{:06X}", crate::theme::base_accent(s, crate::theme::is_dark(s))),
    }
}

/// Paints a keyboard focus ring around `r` (x, y, w, h).
fn focus_ring(cv: &mut Canvas, pal: &Palette, (x, y, w, h): (f32, f32, f32, f32), r: f32, dpi: u32) {
    let o = px(3.0, dpi) as f32;
    cv.round_rect_outline(x - o, y - o, w + 2.0 * o, h + 2.0 * o, r + o, px(2.0, dpi) as f32, pal.text, 1.0);
}

impl SettingsUi {
    pub fn new() -> SettingsUi {
        SettingsUi {
            hwnd: Cell::new(std::ptr::null_mut()),
            nav: Cell::new(std::ptr::null_mut()),
            page_wnd: Cell::new(std::ptr::null_mut()),
            page: Cell::new(Page::General),
            ctls: RefCell::new(Vec::new()),
            fonts: RefCell::new(None),
            brushes: RefCell::new(None),
            dpi: Cell::new(96),
            scroll: Cell::new(0),
            content_h: Cell::new(0),
            dividers: RefCell::new(Vec::new()),
            nav_hover: Cell::new(-1),
            nav_tracking: Cell::new(false),
            hover: Cell::new(std::ptr::null_mut()),
            drag: Cell::new(None),
            canvas: RefCell::new(None),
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
            let icon = LoadIconW(hinstance(), util::res_id(1));
            let mut small = std::ptr::null_mut();
            windows_sys::Win32::UI::Controls::LoadIconMetric(hinstance(), util::res_id(1), windows_sys::Win32::UI::Controls::LIM_SMALL, &mut small);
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
                    hIconSm: if small.is_null() { icon } else { small },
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
            self.style_frame();
            let dpi = GetDpiForWindow(hwnd).max(96);
            self.make_fonts(dpi);
            self.make_brushes();
            // Size: 940×700 DIP client area, kept inside the work area.
            let mut rc = RECT { left: 0, top: 0, right: px(940.0, dpi), bottom: px(700.0, dpi) };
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
            SendMessageW(nav, LB_SETITEMHEIGHT, 0, px(NAV_ITEM_H, dpi) as LPARAM);
            let pc = w(PAGE_CLASS);
            let page = CreateWindowExW(
                WS_EX_CONTROLPARENT,
                pc.as_ptr(),
                std::ptr::null(),
                WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN,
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

    /// Title bar colours: dark mode and, on Windows 11, a caption that
    /// blends into the sidebar.
    fn style_frame(&self) {
        let hwnd = self.hwnd.get();
        if hwnd.is_null() {
            return;
        }
        let pal = app().palette();
        // SAFETY: documented DWM attributes with correctly sized values.
        unsafe {
            let dark: i32 = pal.dark as i32;
            windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(hwnd, 20, (&dark as *const i32).cast(), 4);
            if !pal.high_contrast {
                let cap = crate::theme::cref(pal.base);
                let txt = crate::theme::cref(pal.text);
                windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(hwnd, 35, (&cap as *const u32).cast(), 4);
                windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(hwnd, 36, (&txt as *const u32).cast(), 4);
            } else {
                let def: u32 = 0xFFFF_FFFF;
                windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(hwnd, 35, (&def as *const u32).cast(), 4);
                windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(hwnd, 36, (&def as *const u32).cast(), 4);
            }
        }
    }

    fn make_brushes(&self) {
        let pal = app().palette();
        // SAFETY: brushes owned by `Brushes` (deleted on drop).
        let b = unsafe { Brushes { bg: CreateSolidBrush(crate::theme::cref(pal.bg)), field: CreateSolidBrush(crate::theme::cref(pal.field)) } };
        *self.brushes.borrow_mut() = Some(b);
    }

    /// Re-applies colours after a theme or accent change.
    pub fn restyle(&self) {
        let h = self.hwnd.get();
        if h.is_null() {
            return;
        }
        self.style_frame();
        self.make_brushes();
        // SAFETY: repaint everything with the new colours.
        unsafe { RedrawWindow(h, std::ptr::null(), std::ptr::null_mut(), RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_FRAME) };
    }

    fn make_fonts(&self, dpi: u32) {
        self.dpi.set(dpi);
        let face = ui_face();
        let f = |dip: f32, wt: i32| Font::new(face, px(dip, dpi), wt);
        *self.fonts.borrow_mut() = Some(Fonts {
            body: f(14.0, 400),
            body_b: f(14.0, 600),
            small: f(12.5, 400),
            title: Font::new(display_face(), px(28.0, dpi), 600),
            brand: f(15.0, 600),
        });
        *self.canvas.borrow_mut() = None;
    }

    fn nav_w(&self) -> i32 {
        px(NAV_W, self.dpi.get())
    }

    fn layout(&self) {
        let hwnd = self.hwnd.get();
        let dpi = self.dpi.get();
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: valid windows.
        unsafe {
            GetClientRect(hwnd, &mut rc);
            let nav_w = self.nav_w();
            let top = px(NAV_TOP, dpi);
            SetWindowPos(
                self.nav.get(),
                std::ptr::null_mut(),
                px(8.0, dpi),
                top,
                nav_w - px(16.0, dpi),
                rc.bottom - top - px(12.0, dpi),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            SetWindowPos(self.page_wnd.get(), std::ptr::null_mut(), nav_w, 0, rc.right - nav_w, rc.bottom, SWP_NOZORDER | SWP_NOACTIVATE);
        }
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
        self.hover.set(std::ptr::null_mut());
        let dpi = self.dpi.get();
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: valid window.
        unsafe { GetClientRect(page_wnd, &mut rc) };
        let width = (rc.right - 2 * px(PAGE_PAD_X, dpi)).clamp(px(360.0, dpi), px(PAGE_MAX_W, dpi));
        let mut b = Builder {
            ui: self,
            parent: page_wnd,
            x: px(PAGE_PAD_X, dpi),
            y: px(30.0, dpi),
            w: width,
            dpi,
            next: FIRST_ID,
            out: Vec::new(),
            dividers: Vec::new(),
        };
        let s = app().settings();
        let p = self.page.get();
        if p != Page::About {
            b.title(p.title());
        }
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
                b.y += px(24.0, dpi);
                b.buttons(&[(tr(M::Restore), Btn::Restore)]);
            }
            Page::Appearance => {
                let opts = vec![tr(M::ThemeSystem).to_string(), tr(M::ThemeLight).to_string(), tr(M::ThemeDark).to_string()];
                b.choice(tr(M::SetTheme), &opts, |s| idx_of(&THEMES, s.theme), |s, i| s.theme = THEMES[i]);
                let opts = vec![tr(M::AccentSeek).to_string(), tr(M::AccentSystem).to_string(), tr(M::AccentCustom).to_string()];
                b.choice(tr(M::SetAccent), &opts, accent_index, |s, i| {
                    let dark = crate::theme::is_dark(s);
                    s.accent = match i {
                        0 => Accent::Seek,
                        1 => Accent::System,
                        _ => Accent::Custom(crate::theme::base_accent(s, dark)),
                    }
                });
                let i = b.text(
                    tr(M::SetCustomColor),
                    accent_hex,
                    |s, t| {
                        let t = t.trim().trim_start_matches('#');
                        match u32::from_str_radix(t, 16) {
                            Ok(v) if t.len() == 6 => {
                                s.accent = Accent::Custom(v);
                                true
                            }
                            _ => false,
                        }
                    },
                    M::InvalidColor,
                );
                b.out[i].enabled = Some(|s| matches!(s.accent, Accent::Custom(_)));
                let opts: Vec<String> = SCALES.iter().map(|v| format!("{v}%")).collect();
                b.choice(tr(M::SetFontScale), &opts, |s| nearest(&SCALES, s.font_scale), |s, i| s.font_scale = SCALES[i]);
                let opts = vec![tr(M::DensityComfortable).to_string(), tr(M::DensityCompact).to_string()];
                b.choice(tr(M::SetDensity), &opts, |s| idx_of(&DENSITIES, s.density), |s, i| s.density = DENSITIES[i]);
            }
            Page::Launcher => {
                let h = px(ROW_H, dpi);
                let cw = px(CHOICE_W, dpi).min(b.w / 2);
                b.label(tr(M::SetHotkey), h, b.w - cw - px(16.0, dpi));
                let cx = b.x + b.w - cw;
                let i = b.field(&s.hotkey, ES_READONLY as u32 | ES_CENTER as u32, cx, b.y + (h - px(FIELD_H, dpi)) / 2, cw, Kind::Hotkey, 64);
                let hw = b.out[i].hwnd;
                crate::com::set_accessible_name(hw, tr(M::SetHotkey));
                // SAFETY: subclass for key capture.
                unsafe { SetWindowSubclass(hw, Some(hotkey_proc), 4, 0) };
                b.y += h;
                let f = b.font(|f| &f.small);
                let sh = b.text_h(f) * 2 + px(4.0, dpi);
                let (sid, shw) = b.make("STATIC", "", SS_NOPREFIX | SS_LEFT, 0, b.x, b.y, b.w, sh, f);
                b.push(sid, shw, Kind::HotkeyStatus);
                b.y += sh + px(6.0, dpi);
                b.divider();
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
                b.check(
                    tr(M::SetShowWidget),
                    |s| s.widget_enabled(),
                    |s, v| {
                        s.mode = match (v, s.mode) {
                            (true, Mode::Launcher) => Mode::Both,
                            (false, Mode::Both | Mode::Widget) => Mode::Launcher,
                            (_, m) => m,
                        }
                    },
                );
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
                b.y += px(24.0, dpi);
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
                b.header(tr(M::SetMatching));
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
                let f = b.font(|f| &f.body);
                let sh = b.text_h(f) * 2 + px(6.0, dpi);
                let (sid, shw) = b.make("STATIC", "", SS_NOPREFIX | SS_LEFT, 0, b.x, b.y, b.w, sh, f);
                b.push(sid, shw, Kind::Status);
                b.y += sh + px(10.0, dpi);
                let pause = if s.index_paused { tr(M::Resume) } else { tr(M::Pause) };
                b.buttons(&[(pause, Btn::PauseResume), (tr(M::Rebuild), Btn::Rebuild)]);
                b.header(tr(M::SetIncluded));
                b.list(ListKind::Roots, &s.index_roots, tr(M::SetIncluded), (tr(M::Add), Btn::AddRoot), Btn::RemoveRoot);
                b.header(tr(M::SetExcluded));
                b.list(ListKind::Excludes, &s.exclude_paths, tr(M::SetExcluded), (tr(M::Add), Btn::AddExclude), Btn::RemoveExclude);
                b.header(tr(M::SetExcludedNames));
                b.list(ListKind::Names, &s.exclude_names, tr(M::SetExcludedNames), (tr(M::AddName), Btn::AddName), Btn::RemoveName);
                b.y += px(8.0, dpi);
                b.divider();
                b.check(tr(M::SetIndexHidden), |s| s.index_hidden, |s, v| s.index_hidden = v);
                b.check(tr(M::SetIndexSystem), |s| s.index_system, |s, v| s.index_system = v);
                b.check(tr(M::SetFollowLinks), |s| s.follow_links, |s, v| s.follow_links = v);
                b.check(tr(M::SetRescan), |s| s.rescan_on_startup, |s, v| s.rescan_on_startup = v);
                b.header(tr(M::SetContentHeader));
                b.note(tr(M::SetContentNote));
                b.check(tr(M::SetContent), |s| s.content_search, |s, v| s.content_search = v);
                let opts: Vec<String> = CONTENT_KB.iter().map(|v| if *v >= 1024 { format!("{} MB", v / 1024) } else { format!("{v} KB") }).collect();
                let i = b.choice(tr(M::SetContentMax), &opts, |s| nearest(&CONTENT_KB, s.content_max_kb), |s, i| s.content_max_kb = CONTENT_KB[i]);
                b.out[i].enabled = Some(|s| s.content_search);
            }
            Page::Privacy => {
                b.note(tr(M::PrivacyNote));
                b.divider();
                b.check(tr(M::SetHistory), |s| s.history, |s, v| s.history = v);
                b.y += px(20.0, dpi);
                b.buttons(&[(tr(M::ClearHistory), Btn::ClearHistory), (tr(M::ClearCache), Btn::ClearCache)]);
                let f = b.font(|f| &f.small);
                let eh = b.text_h(f);
                let (sid, shw) = b.make("STATIC", "", SS_NOPREFIX, 0, b.x, b.y - px(4.0, dpi), b.w, eh, f);
                // SAFETY: hidden until there is something to say.
                unsafe { ShowWindow(shw, SW_HIDE) };
                b.push(sid, shw, Kind::Note);
                b.y += eh + px(4.0, dpi);
                b.header(tr(M::AboutDataFolder));
                b.note(&app().engine().data_dir().display().to_string());
                b.buttons(&[(tr(M::OpenDataFolder), Btn::OpenData)]);
            }
            Page::About => {
                // The logo is painted by the page at (x, y).
                b.y += px(88.0, dpi);
                let f = b.font(|f| &f.title);
                let th = b.text_h(f);
                let (id, hw) = b.make("STATIC", tr(M::AppName), SS_NOPREFIX, 0, b.x, b.y, b.w, th, f);
                b.push(id, hw, Kind::Title);
                b.y += th + px(2.0, dpi);
                let f = b.font(|f| &f.body);
                let lh = b.text_h(f);
                let (id, hw) = b.make("STATIC", tr(M::Tagline), SS_NOPREFIX, 0, b.x, b.y, b.w, lh, f);
                b.push(id, hw, Kind::Static);
                b.y += lh + px(18.0, dpi);
                b.divider();
                b.y += px(14.0, dpi);
                b.note(&fmt(M::AboutVersion, &[env!("CARGO_PKG_VERSION")]));
                b.note(&fmt(M::AboutBuild, &[env!("SEEK_BUILD")]));
                b.note(tr(M::AboutLicense));
                b.y += px(12.0, dpi);
                b.buttons(&[(tr(M::AboutThirdParty), Btn::ThirdParty), (tr(M::OpenDataFolder), Btn::OpenData)]);
            }
        }
        let content = b.y + px(32.0, dpi);
        let Builder { out, dividers, .. } = b;
        *self.ctls.borrow_mut() = out;
        *self.dividers.borrow_mut() = dividers;
        self.content_h.set(content);
        self.building.set(false);
        self.sync_enabled();
        self.refresh_status();
        self.refresh_hotkey_status();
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

    fn view_h(&self) -> i32 {
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: valid window.
        unsafe { GetClientRect(self.page_wnd.get(), &mut rc) };
        rc.bottom
    }

    fn scroll_to(&self, pos: i32) {
        let pw = self.page_wnd.get();
        let max = (self.content_h.get() - self.view_h()).max(0);
        let pos = pos.clamp(0, max);
        let old = self.scroll.replace(pos);
        if old != pos {
            // SAFETY: moves child controls along with the content, then
            // repaints the page (dividers, frames, scroll thumb).
            unsafe {
                ScrollWindowEx(pw, 0, old - pos, std::ptr::null(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), SW_SCROLLCHILDREN);
                RedrawWindow(pw, std::ptr::null(), std::ptr::null_mut(), RDW_INVALIDATE | RDW_ALLCHILDREN | RDW_UPDATENOW);
            }
        }
    }

    /// Scrolls the focused control into view (keyboard navigation).
    pub fn after_dialog_message(&self) {
        let pw = self.page_wnd.get();
        if pw.is_null() {
            return;
        }
        // SAFETY: plain window queries.
        unsafe {
            let f = GetFocus();
            if f.is_null() || GetParent(f) != pw {
                return;
            }
            let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            GetWindowRect(f, &mut rc);
            let mut tl = POINT { x: rc.left, y: rc.top };
            let mut br = POINT { x: rc.right, y: rc.bottom };
            ScreenToClient(pw, &mut tl);
            ScreenToClient(pw, &mut br);
            let margin = px(24.0, self.dpi.get());
            let vh = self.view_h();
            if tl.y < margin {
                self.scroll_to(self.scroll.get() + tl.y - margin);
            } else if br.y > vh - margin {
                self.scroll_to(self.scroll.get() + br.y - vh + margin);
            }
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
        // Field frames reflect the enabled state.
        // SAFETY: repaint request.
        unsafe { InvalidateRect(self.page_wnd.get(), std::ptr::null(), 0) };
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
        if window_text(h) != text {
            let b = w(&text);
            // SAFETY: valid control.
            unsafe { SetWindowTextW(h, b.as_ptr()) };
        }
        // Keep the pause button label in sync.
        if let Some(bh) = self.ctls.borrow().iter().find(|c| matches!(c.kind, Kind::Button(Btn::PauseResume))).map(|c| c.hwnd) {
            let l = if s.index_paused { tr(M::Resume) } else { tr(M::Pause) };
            if window_text(bh) != l {
                let l = w(l);
                // SAFETY: valid control.
                unsafe { SetWindowTextW(bh, l.as_ptr()) };
            }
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

    /// Rebuilds the page keeping the scroll position (list sizes changed).
    fn rebuild_keep_scroll(&self) {
        let pos = self.scroll.get();
        self.build();
        self.scroll_to(pos);
    }

    fn set_note(&self, text: &str) {
        let target = self.ctls.borrow().iter().rev().find(|c| matches!(c.kind, Kind::Note)).map(|c| c.hwnd);
        if let Some(h) = target {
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
                    alert(owner, tr(M::NoThirdParty));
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
                    self.rebuild_keep_scroll();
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
                    self.rebuild_keep_scroll();
                }
            }
            Btn::AddName => {
                let Some(e) = self.find_kind(|k| matches!(k, Kind::NameEdit)) else { return };
                let text = window_text(e);
                let t = text.trim().to_string();
                if t.is_empty() || t.contains('\\') || t.contains('/') || t.len() > 128 {
                    alert(owner, tr(M::InvalidName));
                    return;
                }
                self.apply(|s| {
                    if !s.exclude_names.iter().any(|x| x.eq_ignore_ascii_case(&t)) {
                        s.exclude_names.push(t.clone());
                    }
                });
                self.rebuild_keep_scroll();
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
                    self.apply(|s| set(s, i as usize));
                    let s = app().settings();
                    if s.language != lang_before {
                        // Rebuild texts in the new language.
                        let t = w(tr(M::SettingsTitle));
                        // SAFETY: valid window.
                        unsafe { SetWindowTextW(self.hwnd.get(), t.as_ptr()) };
                        self.rebuild_nav();
                        self.build();
                    } else if self.page.get() == Page::Appearance {
                        // Show the colour now in use.
                        if let Some(t) = self.find_kind(|k| matches!(k, Kind::Text(..))) {
                            let b = w(&accent_hex(&s));
                            self.building.set(true);
                            // SAFETY: valid edit.
                            unsafe { SetWindowTextW(t, b.as_ptr()) };
                            self.building.set(false);
                        }
                    }
                }
            }
            Kind::Choice(..) if code == CBN_DROPDOWN || code == CBN_CLOSEUP || code == CBN_SETFOCUS || code == CBN_KILLFOCUS => {
                // SAFETY: repaint the closed box (focus / open state).
                unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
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
                }
            }
            Kind::Text(_) | Kind::NameEdit | Kind::Hotkey if code == EN_SETFOCUS || code == EN_KILLFOCUS => self.invalidate_frame(hwnd),
            Kind::Button(b) if code == BN_CLICKED => self.button(b),
            Kind::List(k) if code == LBN_SELCHANGE => self.update_remove(k),
            Kind::List(_) if code == LBN_SETFOCUS || code == LBN_KILLFOCUS => {
                self.invalidate_frame(hwnd);
                // SAFETY: repaint request.
                unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
            }
            _ => {}
        }
    }

    fn invalidate_frame(&self, ctl: HWND) {
        let ctls = self.ctls.borrow();
        let Some(f) = ctls.iter().find(|c| c.hwnd == ctl).and_then(|c| c.frame) else { return };
        let s = self.scroll.get();
        let m = px(4.0, self.dpi.get());
        let rc = RECT { left: f.left - m, top: f.top - s - m, right: f.right + m, bottom: f.bottom - s + m };
        // SAFETY: repaint request on our page.
        unsafe { InvalidateRect(self.page_wnd.get(), &rc, 0) };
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

    fn with_canvas(&self, w: i32, h: i32, f: impl FnOnce(&mut Canvas)) {
        let mut slot = self.canvas.borrow_mut();
        if slot.as_ref().is_none_or(|c| c.w < w || c.h < h) {
            *slot = Canvas::new(w.max(1), h.max(1));
        }
        if let Some(cv) = slot.as_mut() {
            f(cv);
        }
    }

    fn draw_nav(&self, dis: &DRAWITEMSTRUCT) {
        if dis.itemID == u32::MAX {
            return;
        }
        let rc = dis.rcItem;
        let (wd, ht) = (rc.right - rc.left, rc.bottom - rc.top);
        let pal = app().palette();
        let dpi = self.dpi.get();
        let i = dis.itemID as i32;
        let sel = dis.itemState & ODS_SELECTED != 0;
        let hover = self.nav_hover.get() == i && !sel;
        let fonts = self.fonts.borrow();
        let Some(f) = fonts.as_ref() else { return };
        let Some(p) = PAGES.get(i as usize) else { return };
        let icons = &app().icons;
        self.with_canvas(wd, ht, |cv| {
            cv.fill(0, 0, wd, ht, pal.base);
            let r = px(6.0, dpi) as f32;
            let (bx, by, bw, bh) = (0.0, px(2.0, dpi) as f32, wd as f32, (ht - px(4.0, dpi)) as f32);
            if sel {
                if pal.high_contrast {
                    cv.fill(0, 0, wd, ht, pal.sel_bg);
                } else {
                    cv.round_rect(bx, by, bw, bh, r, mix(pal.base, pal.text, if pal.dark { 0.09 } else { 0.065 }), 1.0);
                    let ih = px(16.0, dpi) as f32;
                    cv.round_rect(bx, (ht as f32 - ih) / 2.0, px(3.0, dpi) as f32, ih, px(1.5, dpi) as f32, pal.accent_fill, 1.0);
                }
            } else if hover && !pal.high_contrast {
                cv.round_rect(bx, by, bw, bh, r, mix(pal.base, pal.text, if pal.dark { 0.05 } else { 0.035 }), 1.0);
            }
            let fg = if sel && pal.high_contrast { pal.sel_text } else { pal.text };
            let isz = px(16.0, dpi);
            let ix = px(14.0, dpi);
            let sym = icons.symbol(p.symbol(), isz, if sel && !pal.high_contrast { pal.accent } else { fg });
            cv.blit(ix, (ht - isz) / 2, isz, isz, &sym.bgra);
            let t = Text { dc: cv.dc, font: &f.body };
            let s: Vec<u16> = p.title().encode_utf16().collect();
            t.draw(&s, ix + isz + px(14.0, dpi), (ht - t.line_height()) / 2, fg);
            // SAFETY: copies the drawn row into the list's DC.
            unsafe { BitBlt(dis.hDC, rc.left, rc.top, wd, ht, cv.dc, 0, 0, SRCCOPY) };
        });
    }

    /// Sidebar: brand mark and name above the section list.
    fn paint_main(&self, hwnd: HWND, dc: HDC) {
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: valid window.
        unsafe { GetClientRect(hwnd, &mut rc) };
        let pal = app().palette();
        let dpi = self.dpi.get();
        let nav_w = self.nav_w();
        let top = px(NAV_TOP, dpi);
        let fonts = self.fonts.borrow();
        self.with_canvas(nav_w, top, |cv| {
            cv.fill(0, 0, nav_w, top, pal.base);
            let ls = px(28.0, dpi);
            let (lx, ly) = (px(22.0, dpi), px(18.0, dpi));
            match app().icons.brand(ls).filter(|_| !pal.high_contrast) {
                Some(img) => cv.blit(lx, ly, img.w, img.h, &img.bgra),
                None => {
                    let img = app().icons.symbol(Symbol::Search, ls, pal.text);
                    cv.blit(lx, ly, img.w, img.h, &img.bgra);
                }
            }
            if let Some(f) = fonts.as_ref() {
                let t = Text { dc: cv.dc, font: &f.brand };
                let s: Vec<u16> = tr(M::AppName).encode_utf16().collect();
                t.draw(&s, lx + ls + px(12.0, dpi), ly + (ls - t.line_height()) / 2, pal.text);
            }
            // SAFETY: copies into the window DC.
            unsafe { BitBlt(dc, 0, 0, nav_w, top, cv.dc, 0, 0, SRCCOPY) };
        });
        // Below the header: plain sidebar colour (the list paints itself).
        // SAFETY: valid DC; temporary brush.
        unsafe {
            let br = CreateSolidBrush(crate::theme::cref(pal.base));
            let r = RECT { left: 0, top, right: nav_w, bottom: rc.bottom };
            FillRect(dc, &r, br);
            DeleteObject(br);
        }
    }

    fn paint_page(&self, hwnd: HWND, dc: HDC) {
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: valid window.
        unsafe { GetClientRect(hwnd, &mut rc) };
        let (w, h) = (rc.right, rc.bottom);
        let pal = app().palette();
        let dpi = self.dpi.get();
        let scroll = self.scroll.get();
        let ctls = self.ctls.borrow();
        let dividers = self.dividers.borrow();
        let focus = {
            // SAFETY: plain query.
            unsafe { GetFocus() }
        };
        self.with_canvas(w, h, |cv| {
            // Content panel: lighter surface with a rounded top-left corner.
            cv.fill(0, 0, w, h, pal.base);
            let r = px(8.0, dpi) as f32;
            if pal.high_contrast {
                cv.fill(0, 0, w, h, pal.bg);
            } else {
                cv.round_rect(0.0, 0.0, w as f32 + r * 2.0, h as f32 + r * 2.0, r, pal.divider, 1.0);
                cv.round_rect(1.0, 1.0, w as f32 + r * 2.0, h as f32 + r * 2.0, r - 1.0, pal.bg, 1.0);
            }
            for &(y, x0, x1) in dividers.iter() {
                let y = y - scroll;
                if y > 0 && y < h {
                    cv.fill(x0, y, x1 - x0, 1, pal.divider);
                }
            }
            for c in ctls.iter() {
                let Some(f) = c.frame else { continue };
                // SAFETY: plain query.
                let enabled = unsafe { IsWindowEnabled(c.hwnd) } != 0;
                let focused = focus == c.hwnd;
                let (x, y, fw, fh) = (f.left as f32, (f.top - scroll) as f32, (f.right - f.left) as f32, (f.bottom - f.top) as f32);
                if y + fh < 0.0 || y > h as f32 {
                    continue;
                }
                let rr = px(5.0, dpi) as f32;
                let is_list = matches!(c.kind, Kind::List(_));
                let fill = if is_list { pal.bg } else { pal.field };
                let border = if !enabled {
                    pal.divider
                } else if focused && !is_list {
                    pal.accent
                } else {
                    pal.field_border
                };
                cv.round_rect(x, y, fw, fh, rr, border, 1.0);
                cv.round_rect(x + 1.0, y + 1.0, fw - 2.0, fh - 2.0, rr - 1.0, fill, 1.0);
                if focused && !is_list && !pal.high_contrast {
                    // Fluent text box: an accent underline while editing.
                    cv.round_rect(x + 1.0, y + fh - px(2.0, dpi) as f32, fw - 2.0, px(2.0, dpi) as f32, 0.0, pal.accent, 1.0);
                }
            }
            if self.page.get() == Page::About {
                let size = px(72.0, dpi);
                let (lx, ly) = (px(PAGE_PAD_X, dpi), px(30.0, dpi) - scroll);
                match app().icons.brand(size) {
                    Some(img) => cv.blit(lx, ly, img.w, img.h, &img.bgra),
                    None => {
                        let img = app().icons.symbol(Symbol::Search, size, pal.text);
                        cv.blit(lx, ly, img.w, img.h, &img.bgra);
                    }
                }
            }
            // Overlay scroll thumb.
            if let Some((tx, ty, tw, th)) = self.thumb(w, h) {
                let hot = self.drag.get().is_some();
                cv.round_rect(tx as f32, ty as f32, tw as f32, th as f32, tw as f32 / 2.0, if hot { pal.subtext } else { pal.field_hover }, 1.0);
            }
            // SAFETY: copies into the window DC.
            unsafe { BitBlt(dc, 0, 0, w, h, cv.dc, 0, 0, SRCCOPY) };
        });
    }

    /// Scroll thumb rectangle (x, y, w, h) when the content overflows.
    fn thumb(&self, w: i32, h: i32) -> Option<(i32, i32, i32, i32)> {
        let content = self.content_h.get();
        if content <= h || h <= 0 {
            return None;
        }
        let dpi = self.dpi.get();
        let tw = px(4.0, dpi);
        let margin = px(6.0, dpi);
        let track = h - 2 * margin;
        let th = (track as i64 * h as i64 / content as i64).max(px(32.0, dpi) as i64) as i32;
        let max = content - h;
        let ty = margin + ((track - th) as i64 * self.scroll.get() as i64 / max.max(1) as i64) as i32;
        Some((w - tw - px(5.0, dpi), ty, tw, th))
    }

    /// Custom draw for check boxes (switch rows) and push buttons.
    fn custom_draw(&self, cd: &NMCUSTOMDRAW) -> LRESULT {
        if cd.dwDrawStage != CDDS_PREPAINT {
            return CDRF_DODEFAULT as LRESULT;
        }
        let hwnd = cd.hdr.hwndFrom;
        let ctls = self.ctls.borrow();
        let Some(c) = ctls.iter().find(|c| c.hwnd == hwnd) else { return CDRF_DODEFAULT as LRESULT };
        let rc = cd.rc;
        let (wd, ht) = (rc.right - rc.left, rc.bottom - rc.top);
        if wd <= 0 || ht <= 0 {
            return CDRF_SKIPDEFAULT as LRESULT;
        }
        let pal = app().palette();
        let dpi = self.dpi.get();
        let st = cd.uItemState;
        let (hot, pressed, disabled) = (st & CDIS_HOT != 0, st & CDIS_SELECTED != 0, st & CDIS_DISABLED != 0);
        let focus = st & CDIS_FOCUS != 0 && st & CDIS_SHOWKEYBOARDCUES != 0;
        let fonts = self.fonts.borrow();
        let Some(f) = fonts.as_ref() else { return CDRF_DODEFAULT as LRESULT };
        let label = window_text(hwnd);
        let lb: Vec<u16> = label.encode_utf16().collect();
        match c.kind {
            Kind::Check(_) => {
                // SAFETY: valid control.
                let on = unsafe { SendMessageW(hwnd, BM_GETCHECK, 0, 0) } == 1;
                self.with_canvas(wd, ht, |cv| {
                    cv.fill(0, 0, wd, ht, pal.bg);
                    let t = Text { dc: cv.dc, font: &f.body };
                    let text_rgb = if disabled { pal.hint } else { pal.text };
                    // Switch on the right, "On"/"Off" before it.
                    let (sw, sh) = (px(40.0, dpi) as f32, px(20.0, dpi) as f32);
                    let sx = wd as f32 - sw - px(2.0, dpi) as f32;
                    let sy = (ht as f32 - sh) / 2.0;
                    let state: Vec<u16> = tr(if on { M::On } else { M::Off }).encode_utf16().collect();
                    let stw = t.width(&state);
                    let state_x = sx as i32 - px(12.0, dpi) - stw;
                    let max = state_x - px(16.0, dpi);
                    let n = t.fit(&lb, max);
                    t.draw(&lb[..n], 0, (ht - t.line_height()) / 2, text_rgb);
                    t.draw(&state, state_x, (ht - t.line_height()) / 2, if disabled { pal.hint } else { pal.subtext });
                    let knob_r;
                    let knob_x;
                    if on {
                        let fill = if disabled {
                            pal.hint
                        } else if pressed || hot {
                            mix(pal.accent_fill, if pal.dark { 0xFFFFFF } else { 0x000000 }, 0.1)
                        } else {
                            pal.accent_fill
                        };
                        cv.round_rect(sx, sy, sw, sh, sh / 2.0, fill, 1.0);
                        knob_r = sh * 0.3 + if hot && !disabled { 0.5 } else { 0.0 };
                        knob_x = sx + sw - sh / 2.0;
                        cv.round_rect(knob_x - knob_r, sy + sh / 2.0 - knob_r, knob_r * 2.0, knob_r * 2.0, knob_r, pal.on_accent, 1.0);
                    } else {
                        let edge = if disabled { pal.divider } else { pal.switch_off };
                        cv.round_rect(sx, sy, sw, sh, sh / 2.0, edge, 1.0);
                        cv.round_rect(sx + 1.0, sy + 1.0, sw - 2.0, sh - 2.0, sh / 2.0 - 1.0, if hot && !disabled { pal.hover_bg } else { pal.bg }, 1.0);
                        knob_r = sh * 0.25 + if hot && !disabled { 0.5 } else { 0.0 };
                        knob_x = sx + sh / 2.0;
                        cv.round_rect(knob_x - knob_r, sy + sh / 2.0 - knob_r, knob_r * 2.0, knob_r * 2.0, knob_r, edge, 1.0);
                    }
                    if focus {
                        focus_ring(cv, &pal, (sx, sy, sw, sh), sh / 2.0, dpi);
                    }
                    // SAFETY: copies into the control's DC.
                    unsafe { BitBlt(cd.hdc, rc.left, rc.top, wd, ht, cv.dc, 0, 0, SRCCOPY) };
                });
            }
            Kind::Button(_) => {
                let primary = c.primary && !pal.high_contrast;
                self.with_canvas(wd, ht, |cv| {
                    cv.fill(0, 0, wd, ht, pal.bg);
                    let r = px(5.0, dpi) as f32;
                    let o = px(3.0, dpi) as f32;
                    let (x, y, bw, bh) = (o, o, wd as f32 - 2.0 * o, ht as f32 - 2.0 * o);
                    let (fill, edge, ink) = if primary {
                        let base = if disabled { pal.hint } else { pal.accent_fill };
                        let k = if pressed {
                            0.16
                        } else if hot {
                            0.08
                        } else {
                            0.0
                        };
                        let f = mix(base, if pal.dark { 0xFFFFFF } else { 0x000000 }, k);
                        (f, f, pal.on_accent)
                    } else {
                        let fill = if pressed {
                            pal.press_bg
                        } else if hot && !disabled {
                            pal.hover_bg
                        } else {
                            pal.field
                        };
                        (fill, if hot && !disabled { pal.field_hover } else { pal.field_border }, if disabled { pal.hint } else { pal.text })
                    };
                    cv.round_rect(x, y, bw, bh, r, edge, 1.0);
                    cv.round_rect(x + 1.0, y + 1.0, bw - 2.0, bh - 2.0, r - 1.0, fill, 1.0);
                    let t = Text { dc: cv.dc, font: &f.body };
                    let n = t.fit(&lb, (bw as i32 - px(16.0, dpi)).max(0));
                    let tw = t.width(&lb[..n]);
                    t.draw(&lb[..n], (wd - tw) / 2, (ht - t.line_height()) / 2, if pressed && !primary { pal.subtext } else { ink });
                    if focus {
                        focus_ring(cv, &pal, (x, y, bw, bh), r, dpi);
                    }
                    // SAFETY: copies into the control's DC.
                    unsafe { BitBlt(cd.hdc, rc.left, rc.top, wd, ht, cv.dc, 0, 0, SRCCOPY) };
                });
            }
            _ => return CDRF_DODEFAULT as LRESULT,
        }
        CDRF_SKIPDEFAULT as LRESULT
    }

    /// Owner-drawn items of drop-down lists and folder lists.
    fn draw_item(&self, dis: &DRAWITEMSTRUCT) {
        if dis.itemID == u32::MAX {
            return;
        }
        let rc = dis.rcItem;
        let (wd, ht) = (rc.right - rc.left, rc.bottom - rc.top);
        if wd <= 0 || ht <= 0 {
            return;
        }
        let pal = app().palette();
        let dpi = self.dpi.get();
        let sel = dis.itemState & ODS_SELECTED != 0;
        let disabled = dis.itemState & ODS_DISABLED != 0;
        let is_list = dis.CtlType == ODT_LISTBOX;
        // SAFETY: valid control; buffer sized from the reported length.
        let text = unsafe {
            let (len_msg, get_msg) = if is_list { (LB_GETTEXTLEN, LB_GETTEXT) } else { (CB_GETLBTEXTLEN, CB_GETLBTEXT) };
            let n = SendMessageW(dis.hwndItem, len_msg, dis.itemID as usize, 0).max(0) as usize;
            let mut b = vec![0u16; n + 1];
            let got = SendMessageW(dis.hwndItem, get_msg, dis.itemID as usize, b.as_mut_ptr() as LPARAM).max(0) as usize;
            b.truncate(got.min(n));
            b
        };
        let fonts = self.fonts.borrow();
        let Some(f) = fonts.as_ref() else { return };
        // SAFETY: plain query.
        let list_focused = unsafe { GetFocus() } == dis.hwndItem;
        self.with_canvas(wd, ht, |cv| {
            let bg = if is_list { pal.bg } else { pal.field };
            cv.fill(0, 0, wd, ht, bg);
            let r = px(4.0, dpi) as f32;
            let i = px(3.0, dpi) as f32;
            let show_sel = sel && (!is_list || list_focused);
            if show_sel {
                if pal.high_contrast {
                    cv.fill(0, 0, wd, ht, pal.sel_bg);
                } else {
                    cv.round_rect(i, 1.0, wd as f32 - 2.0 * i, ht as f32 - 2.0, r, pal.sel_bg, 1.0);
                    if !is_list {
                        let ih = (ht as f32 * 0.45).round();
                        cv.round_rect(i, (ht as f32 - ih) / 2.0, px(3.0, dpi) as f32, ih, px(1.5, dpi) as f32, pal.accent_fill, 1.0);
                    }
                }
            } else if sel && is_list && !pal.high_contrast {
                cv.round_rect(i, 1.0, wd as f32 - 2.0 * i, ht as f32 - 2.0, r, pal.hover_bg, 1.0);
            }
            let fg = if show_sel && pal.high_contrast {
                pal.sel_text
            } else if disabled {
                pal.hint
            } else {
                pal.text
            };
            let mut x = px(12.0, dpi);
            if is_list {
                let isz = px(16.0, dpi);
                let sym = app().icons.symbol(Symbol::Folder, isz, if show_sel { pal.accent } else { pal.subtext });
                cv.blit(x, (ht - isz) / 2, isz, isz, &sym.bgra);
                x += isz + px(10.0, dpi);
            }
            let t = Text { dc: cv.dc, font: &f.body };
            let s = String::from_utf16_lossy(&text);
            t.draw_in(&s, RECT { left: x, top: 0, right: wd - px(10.0, dpi), bottom: ht }, fg, DT_END_ELLIPSIS);
            // SAFETY: copies into the control's DC.
            unsafe { BitBlt(dis.hDC, rc.left, rc.top, wd, ht, cv.dc, 0, 0, SRCCOPY) };
        });
    }

    /// Paints a closed drop-down box.
    fn paint_combo(&self, hwnd: HWND, dc: HDC) {
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: valid window.
        unsafe { GetClientRect(hwnd, &mut rc) };
        let (wd, ht) = (rc.right, rc.bottom);
        let pal = app().palette();
        let dpi = self.dpi.get();
        // SAFETY: plain queries on our control.
        let (enabled, focused, dropped, sel) = unsafe {
            (IsWindowEnabled(hwnd) != 0, GetFocus() == hwnd, SendMessageW(hwnd, CB_GETDROPPEDSTATE, 0, 0) != 0, SendMessageW(hwnd, CB_GETCURSEL, 0, 0))
        };
        let hot = self.hover.get() == hwnd && enabled;
        // SAFETY: buffer sized from the reported length.
        let text = unsafe {
            if sel >= 0 {
                let n = SendMessageW(hwnd, CB_GETLBTEXTLEN, sel as usize, 0).max(0) as usize;
                let mut b = vec![0u16; n + 1];
                let got = SendMessageW(hwnd, CB_GETLBTEXT, sel as usize, b.as_mut_ptr() as LPARAM).max(0) as usize;
                String::from_utf16_lossy(&b[..got.min(n)])
            } else {
                String::new()
            }
        };
        let fonts = self.fonts.borrow();
        let Some(f) = fonts.as_ref() else { return };
        let keyboard = {
            // SAFETY: plain query.
            let ui = unsafe { SendMessageW(hwnd, WM_QUERYUISTATE, 0, 0) } as u32;
            ui & UISF_HIDEFOCUS == 0
        };
        self.with_canvas(wd, ht, |cv| {
            cv.fill(0, 0, wd, ht, pal.bg);
            let r = px(5.0, dpi) as f32;
            let (x, y, bw, bh) = (0.0, 0.0, wd as f32, ht as f32);
            let edge = if !enabled {
                pal.divider
            } else if focused || dropped {
                pal.accent
            } else if hot {
                pal.field_hover
            } else {
                pal.field_border
            };
            let fill = if !enabled {
                mix(pal.bg, pal.text, 0.03)
            } else if dropped {
                pal.press_bg
            } else if hot {
                pal.hover_bg
            } else {
                pal.field
            };
            cv.round_rect(x, y, bw, bh, r, edge, 1.0);
            cv.round_rect(x + 1.0, y + 1.0, bw - 2.0, bh - 2.0, r - 1.0, fill, 1.0);
            let t = Text { dc: cv.dc, font: &f.body };
            let csz = px(14.0, dpi);
            let cx = wd - csz - px(12.0, dpi);
            t.draw_in(
                &text,
                RECT { left: px(12.0, dpi), top: 0, right: cx - px(8.0, dpi), bottom: ht },
                if enabled { pal.text } else { pal.hint },
                DT_END_ELLIPSIS,
            );
            let chev = app().icons.symbol(Symbol::ChevronDown, csz, if enabled { pal.subtext } else { pal.hint });
            cv.blit(cx, (ht - csz) / 2, csz, csz, &chev.bgra);
            if focused && keyboard && !dropped {
                let o = px(1.0, dpi) as f32;
                cv.round_rect_outline(x + o, y + o, bw - 2.0 * o, bh - 2.0 * o, r, px(1.0, dpi) as f32, pal.accent, 1.0);
            }
            // SAFETY: copies into the control's DC.
            unsafe { BitBlt(dc, 0, 0, wd, ht, cv.dc, 0, 0, SRCCOPY) };
        });
    }

    fn ctl_color(&self, msg: u32, dc: HDC, ctl: HWND) -> LRESULT {
        let pal = app().palette();
        let ctls = self.ctls.borrow();
        let kind = ctls.iter().find(|x| x.hwnd == ctl).map(|c| c.kind.clone());
        let brushes = self.brushes.borrow();
        let Some(b) = brushes.as_ref() else { return 0 };
        // SAFETY: valid DC from the message.
        unsafe { SetBkMode(dc, TRANSPARENT as i32) };
        let (fg, bg, brush) = match (msg, &kind) {
            (WM_CTLCOLOREDIT, _) | (_, Some(Kind::Hotkey | Kind::Text(_) | Kind::NameEdit)) => {
                // SAFETY: plain query.
                let enabled = unsafe { IsWindowEnabled(ctl) } != 0;
                if enabled { (pal.text, pal.field, b.field) } else { (pal.hint, pal.field, b.field) }
            }
            (WM_CTLCOLORLISTBOX, _) => (pal.text, pal.bg, b.bg),
            (_, Some(Kind::Error)) => (pal.error, pal.bg, b.bg),
            (_, Some(Kind::Note | Kind::HotkeyStatus)) => (pal.subtext, pal.bg, b.bg),
            (_, Some(Kind::Status)) => (pal.text, pal.bg, b.bg),
            _ => (pal.text, pal.bg, b.bg),
        };
        // A disabled text field's error/label pairs keep their colours; a
        // disabled STATIC is drawn by the system in grey.
        // SAFETY: valid DC.
        unsafe {
            SetTextColor(dc, crate::theme::cref(fg));
            SetBkColor(dc, crate::theme::cref(bg));
        }
        brush as LRESULT
    }

    fn page_mouse(&self, msg: u32, lp: LPARAM) -> bool {
        let pw = self.page_wnd.get();
        let (x, y) = crate::util::lparam_xy(lp);
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: valid window.
        unsafe { GetClientRect(pw, &mut rc) };
        match msg {
            WM_LBUTTONDOWN => {
                if let Some((tx, ty, tw, th)) = self.thumb(rc.right, rc.bottom) {
                    let grab = px(10.0, self.dpi.get());
                    if x >= tx - grab && x <= tx + tw + grab {
                        if y >= ty && y <= ty + th {
                            self.drag.set(Some((y, self.scroll.get())));
                            // SAFETY: capture for the drag.
                            unsafe { SetCapture(pw) };
                        } else {
                            let page = rc.bottom - px(40.0, self.dpi.get());
                            self.scroll_to(self.scroll.get() + if y < ty { -page } else { page });
                        }
                        return true;
                    }
                }
                // A click in a field's padding focuses the field.
                let s = self.scroll.get();
                let hit = self
                    .ctls
                    .borrow()
                    .iter()
                    .find(|c| c.frame.is_some_and(|f| x >= f.left && x < f.right && y + s >= f.top && y + s < f.bottom))
                    .map(|c| c.hwnd);
                if let Some(h) = hit {
                    // SAFETY: valid control.
                    unsafe { SetFocus(h) };
                    return true;
                }
            }
            WM_MOUSEMOVE => {
                if let Some((y0, s0)) = self.drag.get() {
                    let content = self.content_h.get();
                    let track = rc.bottom - px(12.0, self.dpi.get());
                    let th = (track as i64 * rc.bottom as i64 / content.max(1) as i64).max(px(32.0, self.dpi.get()) as i64) as i32;
                    let max = (content - rc.bottom).max(1);
                    let k = max as f32 / (track - th).max(1) as f32;
                    self.scroll_to(s0 + ((y - y0) as f32 * k) as i32);
                    return true;
                }
            }
            WM_LBUTTONUP if self.drag.take().is_some() => {
                // SAFETY: release our capture.
                unsafe {
                    ReleaseCapture();
                    InvalidateRect(pw, std::ptr::null(), 0);
                }
                return true;
            }
            _ => {}
        }
        false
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
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            // SAFETY: paired BeginPaint/EndPaint.
            unsafe {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let dc = BeginPaint(hwnd, &mut ps);
                ui.paint_main(hwnd, dc);
                EndPaint(hwnd, &ps);
            }
            return 0;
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
            mis.itemHeight = px(NAV_ITEM_H, ui.dpi.get()) as u32;
            return 1;
        }
        WM_CTLCOLORLISTBOX => {
            let pal = a.palette();
            // SAFETY: valid DC; the brush is owned by `Brushes`... the nav
            // uses the sidebar colour, painted by its items and erase.
            unsafe { SetBkColor(wp as HDC, crate::theme::cref(pal.base)) };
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
                SendMessageW(ui.nav.get(), LB_SETITEMHEIGHT, 0, px(NAV_ITEM_H, ui.dpi.get()) as LPARAM);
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
            mm.ptMinTrackSize = POINT { x: px(700.0, d), y: px(460.0, d) };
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
            *ui.canvas.borrow_mut() = None;
            *ui.brushes.borrow_mut() = None;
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
        WM_NOTIFY => {
            // SAFETY: lParam is an NMHDR (and an NMCUSTOMDRAW for NM_CUSTOMDRAW).
            let hdr = unsafe { &*(lp as *const NMHDR) };
            if hdr.code == NM_CUSTOMDRAW {
                // SAFETY: as above.
                let cd = unsafe { &*(lp as *const NMCUSTOMDRAW) };
                return ui.custom_draw(cd);
            }
        }
        WM_DRAWITEM => {
            // SAFETY: lParam is a DRAWITEMSTRUCT.
            let dis = unsafe { &*(lp as *const DRAWITEMSTRUCT) };
            ui.draw_item(dis);
            return 1;
        }
        WM_MEASUREITEM => {
            // SAFETY: lParam is a MEASUREITEMSTRUCT.
            let mis = unsafe { &mut *(lp as *mut MEASUREITEMSTRUCT) };
            let d = ui.dpi.get();
            mis.itemHeight = match mis.CtlType {
                ODT_COMBOBOX if mis.itemID == u32::MAX => (px(FIELD_H, d) - 6) as u32,
                ODT_COMBOBOX => px(32.0, d) as u32,
                ODT_LISTBOX => px(LIST_ITEM_H, d) as u32,
                _ => mis.itemHeight,
            };
            return 1;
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
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let r = ui.ctl_color(msg, wp as HDC, lp as HWND);
            if r != 0 {
                return r;
            }
        }
        WM_SIZE => {
            ui.scroll_to(ui.scroll.get());
            return 0;
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as i16 as i32;
            ui.scroll_to(ui.scroll.get() - delta * px(56.0, ui.dpi.get()) / 120);
            return 0;
        }
        WM_LBUTTONDOWN | WM_MOUSEMOVE | WM_LBUTTONUP if ui.page_mouse(msg, lp) => return 0,
        _ => {}
    }
    // SAFETY: default processing.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

unsafe extern "system" fn nav_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    let Some(a) = try_app() else {
        // SAFETY: default processing.
        return unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
    };
    let ui = &a.settings_ui;
    match msg {
        WM_ERASEBKGND => {
            let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            // SAFETY: valid DC from the message.
            unsafe {
                GetClientRect(hwnd, &mut rc);
                let br = CreateSolidBrush(crate::theme::cref(a.palette().base));
                FillRect(wp as HDC, &rc, br);
                DeleteObject(br);
            }
            return 1;
        }
        WM_MOUSEMOVE => {
            // SAFETY: LB_ITEMFROMPOINT packs the index in LOWORD and an
            // "outside" flag in HIWORD.
            let r = unsafe { SendMessageW(hwnd, LB_ITEMFROMPOINT, 0, lp) } as usize;
            let i = if (r >> 16) & 1 != 0 { -1 } else { (r & 0xFFFF) as i32 };
            if i != ui.nav_hover.get() {
                ui.nav_hover.set(i);
                // SAFETY: repaint request.
                unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
            }
            if !ui.nav_tracking.replace(true) {
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                // SAFETY: valid struct.
                unsafe { TrackMouseEvent(&mut t) };
            }
        }
        WM_MOUSELEAVE => {
            ui.nav_tracking.set(false);
            ui.nav_hover.set(-1);
            // SAFETY: repaint request.
            unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
        }
        _ => {}
    }
    // SAFETY: default processing.
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}

/// Drop-downs: Seek paints the closed box; the list is owner-drawn.
unsafe extern "system" fn combo_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    let Some(a) = try_app() else {
        // SAFETY: default processing.
        return unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
    };
    let ui = &a.settings_ui;
    match msg {
        WM_PAINT => {
            // SAFETY: paired BeginPaint/EndPaint.
            unsafe {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let dc = BeginPaint(hwnd, &mut ps);
                ui.paint_combo(hwnd, dc);
                EndPaint(hwnd, &ps);
            }
            return 0;
        }
        WM_ERASEBKGND => return 1,
        WM_MOUSEMOVE => {
            if ui.hover.get() != hwnd {
                let old = ui.hover.replace(hwnd);
                // SAFETY: repaint requests; tracking for the leave event.
                unsafe {
                    if !old.is_null() {
                        InvalidateRect(old, std::ptr::null(), 0);
                    }
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                    let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    TrackMouseEvent(&mut t);
                }
            }
        }
        WM_MOUSELEAVE => {
            if ui.hover.get() == hwnd {
                ui.hover.set(std::ptr::null_mut());
                // SAFETY: repaint request.
                unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
            }
        }
        WM_ENABLE | WM_SETFOCUS | WM_KILLFOCUS => {
            // SAFETY: default processing, then repaint.
            let r = unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
            // SAFETY: repaint request.
            unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
            return r;
        }
        _ => {}
    }
    // SAFETY: default processing.
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}

/// Folder lists: a quiet "nothing added" line while empty.
unsafe extern "system" fn list_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    // SAFETY: default processing first; then drawing on our own list.
    let r = unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
    if msg != WM_PAINT {
        return r;
    }
    // SAFETY: plain query on our own list.
    let empty = unsafe { SendMessageW(hwnd, LB_GETCOUNT, 0, 0) } == 0;
    if empty && let Some(a) = try_app() {
        let ui = &a.settings_ui;
        let fonts = ui.fonts.borrow();
        if let Some(f) = fonts.as_ref() {
            // SAFETY: our own control; the DC is released below.
            unsafe {
                let dc = GetDC(hwnd);
                let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                GetClientRect(hwnd, &mut rc);
                let br = CreateSolidBrush(crate::theme::cref(a.palette().bg));
                FillRect(dc, &rc, br);
                DeleteObject(br);
                SetBkMode(dc, TRANSPARENT as i32);
                rc.left += px(12.0, ui.dpi.get());
                Text { dc, font: &f.body }.draw_in(tr(M::ListEmpty), rc, a.palette().hint, DT_END_ELLIPSIS);
                ReleaseDC(hwnd, dc);
            }
        }
    }
    r
}

/// The drop-down list's border in the theme colour.
unsafe extern "system" fn droplist_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    if msg == WM_NCPAINT
        && let Some(a) = try_app()
    {
        // SAFETY: window DC of our own list, released below.
        unsafe {
            let dc = GetWindowDC(hwnd);
            let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            GetWindowRect(hwnd, &mut rc);
            let r = RECT { left: 0, top: 0, right: rc.right - rc.left, bottom: rc.bottom - rc.top };
            let br = CreateSolidBrush(crate::theme::cref(a.palette().field_border));
            FrameRect(dc, &r, br);
            DeleteObject(br);
            ReleaseDC(hwnd, dc);
        }
        return 0;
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
