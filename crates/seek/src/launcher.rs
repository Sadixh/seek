//! The launcher: a centred search panel opened with the global shortcut.
//! It is created once at startup and only shown/hidden afterwards, so
//! opening it costs a window move and a repaint.

use std::cell::{Cell, RefCell};

use seek_core::i18n::{M, tr};
use seek_core::results::ItemKind;
use seek_core::settings::MonitorChoice;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::app::{app, try_app};
use crate::gfx::{Canvas, Text};
use crate::searchui::{ID_EDIT, View, ViewKind};
use crate::util::{px, w};

pub const CLASS: &str = "SeekLauncher";

pub struct Launcher {
    pub hwnd: Cell<HWND>,
    pub view: View,
    prev_fg: Cell<HWND>,
    dpi: Cell<u32>,
    work: Cell<RECT>,
    canvas: RefCell<Option<Canvas>>,
    mark: RefCell<Option<(i32, u32, Vec<u8>)>>,
    pub shown_at: Cell<u64>,
}

/// Layout in physical pixels.
struct Layout {
    w: i32,
    h: i32,
    search_h: i32,
    list_y: i32,
    list_h: i32,
    footer_y: i32,
    footer_h: i32,
    edit: RECT,
}

impl Launcher {
    pub fn new() -> Launcher {
        Launcher {
            hwnd: Cell::new(std::ptr::null_mut()),
            view: View::new(ViewKind::Launcher),
            prev_fg: Cell::new(std::ptr::null_mut()),
            dpi: Cell::new(0),
            work: Cell::new(RECT { left: 0, top: 0, right: 1280, bottom: 720 }),
            canvas: RefCell::new(None),
            mark: RefCell::new(None),
            shown_at: Cell::new(0),
        }
    }

    pub fn create(&self) {
        let cls = w(CLASS);
        // SAFETY: class registration and window creation with our wndproc.
        unsafe {
            let hinst = crate::app::hinstance();
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: Some(wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: std::ptr::null_mut(),
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: cls.as_ptr(),
                hIconSm: std::ptr::null_mut(),
            };
            RegisterClassExW(&wc);
            let title = w(tr(M::AppName));
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                cls.as_ptr(),
                title.as_ptr(),
                WS_POPUP | WS_CLIPCHILDREN,
                0,
                0,
                600,
                80,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinst,
                std::ptr::null(),
            );
            self.hwnd.set(hwnd);
            crate::app::style_popup(hwnd);
            self.view.create(hwnd, hwnd);
        }
        self.ensure_dpi(96);
    }

    fn ensure_dpi(&self, dpi: u32) {
        if self.dpi.get() == dpi {
            return;
        }
        self.dpi.set(dpi);
        self.view.update_metrics(dpi, 20.0);
        *self.mark.borrow_mut() = None;
    }

    /// Recreates fonts and colours (theme, text size or density changed).
    pub fn restyle(&self) {
        let d = self.dpi.get().max(96);
        self.dpi.set(0);
        self.ensure_dpi(d);
        crate::app::style_popup(self.hwnd.get());
        self.relayout();
    }

    pub fn is_visible(&self) -> bool {
        // SAFETY: valid window handle (or null, which returns false).
        unsafe { IsWindowVisible(self.hwnd.get()) != 0 }
    }

    fn layout(&self) -> Layout {
        let s = app().settings();
        let dpi = self.dpi.get().max(96);
        let k = s.font_scale.clamp(80, 160) as f32 / 100.0;
        let work = self.work.get();
        let ww = work.right - work.left;
        let w = px(s.launcher_width.clamp(420, 1400) as f32, dpi).min(ww - px(32.0, dpi)).max(px(320.0, dpi));
        let search_h = px(58.0 * k.max(1.0), dpi);
        let rows = self.view.visible_rows() as i32;
        let pad = px(6.0, dpi);
        let list_h = rows * self.view.row_h();
        let list_y = search_h + 1 + pad;
        let footer_h = px(32.0, dpi);
        let footer_y = if rows > 0 { list_y + list_h + pad } else { search_h };
        let h = footer_y + 1 + footer_h;
        let q = self.view.fonts.borrow().as_ref().map_or(px(26.0, dpi), |f| {
            // SAFETY: a screen DC is only used for measuring.
            let dc = unsafe { GetDC(std::ptr::null_mut()) };
            let lh = Text { dc, font: &f.query }.line_height();
            // SAFETY: releases the DC obtained above.
            unsafe { ReleaseDC(std::ptr::null_mut(), dc) };
            lh
        });
        let ex = px(54.0, dpi);
        let edit = RECT { left: ex, top: (search_h - q) / 2, right: w - px(18.0, dpi), bottom: (search_h - q) / 2 + q };
        Layout { w, h, search_h, list_y, list_h, footer_y, footer_h, edit }
    }

    /// Sizes and positions the window and its children for the current rows.
    pub fn relayout(&self) {
        let l = self.layout();
        let work = self.work.get();
        let s = app().settings();
        let ww = work.right - work.left;
        let wh = work.bottom - work.top;
        let x = work.left + (ww - l.w) / 2;
        let y = work.top + (wh as f32 * s.launcher_top.clamp(0, 60) as f32 / 100.0) as i32;
        let y = y.min(work.bottom - l.h).max(work.top);
        let hwnd = self.hwnd.get();
        let dpi = self.dpi.get().max(96);
        // SAFETY: valid windows.
        unsafe {
            SetWindowPos(hwnd, HWND_TOPMOST, x, y, l.w, l.h, SWP_NOACTIVATE | SWP_NOREDRAW);
            let e = l.edit;
            SetWindowPos(self.view.edit.get(), std::ptr::null_mut(), e.left, e.top, e.right - e.left, e.bottom - e.top, SWP_NOZORDER | SWP_NOACTIVATE);
            let list = self.view.list.get();
            if l.list_h > 0 {
                SetWindowPos(list, std::ptr::null_mut(), px(4.0, dpi), l.list_y, l.w - px(8.0, dpi), l.list_h, SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            } else {
                ShowWindow(list, SW_HIDE);
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
            RedrawWindow(hwnd, std::ptr::null(), std::ptr::null_mut(), RDW_INVALIDATE | RDW_ALLCHILDREN | RDW_UPDATENOW);
        }
    }

    fn pick_monitor(&self) -> HMONITOR {
        let s = app().settings();
        // SAFETY: monitor queries with valid arguments.
        unsafe {
            match s.launcher_monitor {
                MonitorChoice::Cursor => {
                    let mut pt = POINT { x: 0, y: 0 };
                    GetCursorPos(&mut pt);
                    MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST)
                }
                MonitorChoice::Focused => {
                    let fg = GetForegroundWindow();
                    if fg.is_null() {
                        MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY)
                    } else {
                        MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST)
                    }
                }
                MonitorChoice::Primary => MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY),
            }
        }
    }

    /// Shows the launcher on the chosen monitor and focuses the search box.
    pub fn show(&self) {
        let hwnd = self.hwnd.get();
        let s = app().settings();
        // SAFETY: plain window/monitor queries and state changes.
        unsafe {
            let fg = GetForegroundWindow();
            if !fg.is_null() && !app().owns(fg) {
                self.prev_fg.set(fg);
            }
            let mon = self.pick_monitor();
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(mon, &mut mi) != 0 {
                self.work.set(mi.rcWork);
            }
            let (mut dx, mut dy) = (96u32, 96u32);
            if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) < 0 {
                dx = 96;
            }
            self.ensure_dpi(dx);
        }
        match s.query_memory {
            seek_core::settings::QueryMemory::Clear => {
                if self.view.text().is_empty() {
                    // Recent items and pins may have changed since last time.
                    self.view.refresh();
                } else {
                    // Fires EN_CHANGE, which starts the search.
                    self.view.set_text("", false);
                }
            }
            seek_core::settings::QueryMemory::KeepSelected => {
                // SAFETY: select all text in the edit box.
                unsafe { SendMessageW(self.view.edit.get(), windows_sys::Win32::UI::Controls::EM_SETSEL, 0, -1) };
                self.view.refresh();
            }
        }
        self.view.hide_actions();
        *self.view.note.borrow_mut() = None;
        self.relayout();
        // SAFETY: show and focus our own window.
        unsafe {
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
            SetFocus(self.view.edit.get());
            // Paint now rather than at the next idle moment.
            RedrawWindow(hwnd, std::ptr::null(), std::ptr::null_mut(), RDW_UPDATENOW | RDW_ALLCHILDREN);
        }
        app().maybe_refresh_apps();
    }

    /// Hides the launcher, optionally returning focus to the window that was
    /// active before it opened.
    pub fn hide(&self, restore_focus: bool) {
        if !self.is_visible() {
            return;
        }
        // SAFETY: valid windows; the previous window may be gone (checked).
        unsafe {
            ShowWindow(self.hwnd.get(), SW_HIDE);
            let prev = self.prev_fg.get();
            if restore_focus && !prev.is_null() && IsWindow(prev) != 0 {
                SetForegroundWindow(prev);
            }
        }
        self.prev_fg.set(std::ptr::null_mut());
    }

    pub fn toggle(&self) {
        // SAFETY: plain query.
        let fg = unsafe { GetForegroundWindow() };
        if self.is_visible() && fg == self.hwnd.get() {
            self.hide(true);
        } else {
            self.show();
        }
    }

    fn mark_image(&self, size: i32, color: u32) -> Vec<u8> {
        let mut m = self.mark.borrow_mut();
        if let Some((s, c, img)) = &*m
            && *s == size
            && *c == color
        {
            return img.clone();
        }
        let img = seek_core::art::mark(size as usize, color).to_bgra_premul();
        *m = Some((size, color, img.clone()));
        img
    }

    fn paint(&self, hdc: HDC) {
        let l = self.layout();
        let mut slot = self.canvas.borrow_mut();
        if slot.as_ref().is_none_or(|c| c.w != l.w || c.h != l.h) {
            *slot = Canvas::new(l.w, l.h);
        }
        let Some(cv) = slot.as_mut() else { return };
        let app = app();
        let pal = app.palette();
        let dpi = self.dpi.get().max(96);
        cv.fill(0, 0, l.w, l.h, pal.bg);
        // Search mark.
        let ms = px(20.0, dpi);
        let img = self.mark_image(ms, pal.accent);
        cv.blit(px(20.0, dpi), (l.search_h - ms) / 2, ms, ms, &img);
        // Dividers.
        if l.list_h > 0 {
            cv.fill(0, l.search_h, l.w, 1, pal.divider);
        }
        cv.fill(0, l.footer_y, l.w, 1, pal.divider);
        // Footer.
        self.paint_footer(cv, &l);
        // Border where DWM does not draw one (Windows 10).
        if !crate::app::dwm_rounded() || pal.high_contrast {
            let b = pal.border;
            cv.fill(0, 0, l.w, 1, b);
            cv.fill(0, l.h - 1, l.w, 1, b);
            cv.fill(0, 0, 1, l.h, b);
            cv.fill(l.w - 1, 0, 1, l.h, b);
        }
        cv.present(hdc, 0, 0);
    }

    fn paint_footer(&self, cv: &mut Canvas, l: &Layout) {
        let app = app();
        let pal = app.palette();
        let dpi = self.dpi.get().max(96);
        let fonts = self.view.fonts.borrow();
        let Some(f) = fonts.as_ref() else { return };
        let y0 = l.footer_y + 1;
        let fh = l.footer_h;
        let t = Text { dc: cv.dc, font: &f.small };
        let tb = Text { dc: cv.dc, font: &f.small_b };
        let pad = px(16.0, dpi);
        // Right side: key hints for the selection.
        let hints: Vec<(&str, &str)> = if self.view.actions.borrow().is_some() {
            vec![("Enter", tr(M::FooterOpen)), ("Esc", tr(M::Cancel))]
        } else {
            match self.view.selected_item().map(|i| i.kind) {
                Some(ItemKind::File | ItemKind::Folder) => {
                    vec![("Enter", tr(M::FooterOpen)), ("Ctrl+Enter", tr(M::FooterFolder)), ("Tab", tr(M::FooterActions))]
                }
                Some(ItemKind::App) => vec![("Enter", tr(M::FooterOpen)), ("Tab", tr(M::FooterActions))],
                Some(ItemKind::Calc) => vec![("Enter", tr(M::ActCopyValue))],
                Some(ItemKind::Setting | ItemKind::Web | ItemKind::Command) => vec![("Enter", tr(M::FooterOpen))],
                _ => vec![],
            }
        };
        let mut x = l.w - pad;
        let lh = t.line_height();
        let ty = y0 + (fh - lh) / 2;
        let key_pad = px(5.0, dpi);
        for (key, label) in hints.iter().rev() {
            let lb: Vec<u16> = label.encode_utf16().collect();
            let kb: Vec<u16> = key.encode_utf16().collect();
            let lw = t.width(&lb);
            x -= lw;
            t.draw(&lb, x, ty, pal.hint);
            let kw = tb.width(&kb) + 2 * key_pad;
            x -= px(6.0, dpi) + kw;
            let kh = tb.line_height() + px(2.0, dpi);
            let ky = y0 + (fh - kh) / 2;
            if pal.high_contrast {
                cv.round_rect_outline(x as f32, ky as f32, kw as f32, kh as f32, px(4.0, dpi) as f32, 1.0, pal.text, 1.0);
            } else {
                cv.round_rect(x as f32, ky as f32, kw as f32, kh as f32, px(4.0, dpi) as f32, pal.key_bg, 1.0);
            }
            tb.draw(&kb, x + key_pad, ky + (kh - tb.line_height()) / 2, pal.subtext);
            x -= px(14.0, dpi);
        }
        // Left side: transient note, else index status.
        let note = self.view.note.borrow().clone().or_else(|| self.view.status.borrow().clone()).or_else(|| app.footer_status());
        if let Some(n) = note {
            let right = x - px(8.0, dpi);
            if right > pad {
                t.draw_in(&n, RECT { left: pad, top: y0, right, bottom: y0 + fh }, pal.subtext, windows_sys::Win32::Graphics::Gdi::DT_END_ELLIPSIS);
            }
        }
    }

    /// Repaints just the footer (selection or note changed).
    pub fn repaint_footer(&self) {
        let l = self.layout();
        let rc = RECT { left: 0, top: l.footer_y, right: l.w, bottom: l.h };
        // SAFETY: repaint request on our window.
        unsafe { InvalidateRect(self.hwnd.get(), &rc, 0) };
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(app) = try_app() else {
        // SAFETY: default processing before the app is ready.
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    };
    let l = &app.launcher;
    match msg {
        WM_PAINT => {
            // SAFETY: paired BeginPaint/EndPaint.
            unsafe {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let dc = BeginPaint(hwnd, &mut ps);
                l.paint(dc);
                EndPaint(hwnd, &ps);
            }
            return 0;
        }
        WM_ERASEBKGND => return 1,
        WM_ACTIVATE => {
            if crate::util::loword(wp) as u32 == WA_INACTIVE {
                if app.settings().hide_on_focus_loss && !app.menu_open.get() && l.is_visible() {
                    l.hide(false);
                }
            } else {
                // SAFETY: keep focus in the edit box.
                unsafe {
                    if GetFocus() != l.view.edit.get() {
                        SetFocus(l.view.edit.get());
                    }
                }
                if crate::util::tracing() && l.shown_at.get() != 0 {
                    app.trace_activation();
                }
            }
            return 0;
        }
        WM_COMMAND => {
            if crate::util::loword(wp) as i32 == ID_EDIT && crate::util::hiword(wp) as u32 == windows_sys::Win32::UI::WindowsAndMessaging::EN_CHANGE {
                l.view.on_change();
                return 0;
            }
        }
        WM_CTLCOLOREDIT => return app.edit_colors(wp as HDC),
        WM_DRAWITEM => {
            // SAFETY: lParam is a DRAWITEMSTRUCT for owner-drawn controls.
            let dis = unsafe { &*(lp as *const DRAWITEMSTRUCT) };
            l.view.draw_item(dis);
            return 1;
        }
        WM_MEASUREITEM => {
            // SAFETY: lParam is a MEASUREITEMSTRUCT.
            let mis = unsafe { &mut *(lp as *mut MEASUREITEMSTRUCT) };
            mis.itemHeight = l.view.row_h().max(1) as u32;
            return 1;
        }
        WM_DPICHANGED => {
            l.ensure_dpi(crate::util::loword(wp) as u32);
            l.relayout();
            return 0;
        }
        WM_MOUSEACTIVATE => return MA_ACTIVATE as LRESULT,
        _ => {}
    }
    // SAFETY: default processing.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}
