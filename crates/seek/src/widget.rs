//! The desktop widget: a small search bar that stays on the desktop, with
//! results in a dropdown that never takes focus. It is only activated when
//! the user clicks it (or uses the shortcut/tray when the launcher is off).
//!
//! Desktop behaviour uses documented mechanisms only: a WinEvent hook for
//! foreground changes (to stay visible after "Show desktop" and hide
//! behind full-screen apps) and the appbar full-screen notification.

use std::cell::{Cell, RefCell};

use seek_core::i18n::{M, tr};
use seek_core::settings::{Mode, Settings, WidgetSize};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture, SetFocus};
use windows_sys::Win32::UI::Shell::{ABM_NEW, ABM_REMOVE, APPBARDATA, SHAppBarMessage};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::app::{app, hinstance, style_popup, try_app};
use crate::gfx::Canvas;
use crate::searchui::{ID_EDIT, View, ViewKind};
use crate::util::{loword, lparam_xy, px, w};

const BAR_CLASS: &str = "SeekWidget";
const DROP_CLASS: &str = "SeekWidgetResults";
const WM_APP_APPBAR: u32 = WM_APP + 40;
const MENU_LOCK: usize = 1;
const MENU_TOP: usize = 2;
const MENU_COLLAPSE: usize = 3;
const MENU_SETTINGS: usize = 4;
const MENU_HIDE: usize = 5;

pub struct Widget {
    pub bar: Cell<HWND>,
    pub drop: Cell<HWND>,
    pub view: View,
    dpi: Cell<u32>,
    collapsed: Cell<bool>,
    hidden_fs: Cell<bool>,
    hook: Cell<HWINEVENTHOOK>,
    appbar: Cell<bool>,
    prev_fg: Cell<HWND>,
    press: Cell<Option<(i32, i32)>>,
    active: Cell<bool>,
    canvas: RefCell<Option<Canvas>>,
    drop_canvas: RefCell<Option<Canvas>>,
    mark: RefCell<Option<(i32, u32, Vec<u8>)>>,
    classes: Cell<bool>,
}

fn class_name(h: HWND) -> String {
    let mut b = [0u16; 64];
    // SAFETY: buffer of the stated size.
    let n = unsafe { GetClassNameW(h, b.as_mut_ptr(), b.len() as i32) };
    String::from_utf16_lossy(&b[..n.max(0) as usize])
}

fn is_desktop(h: HWND) -> bool {
    matches!(class_name(h).as_str(), "WorkerW" | "Progman")
}

fn is_shell(h: HWND) -> bool {
    matches!(class_name(h).as_str(), "WorkerW" | "Progman" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd")
}

fn monitor_rect(m: HMONITOR, work: bool) -> Option<RECT> {
    // SAFETY: out struct with size set.
    unsafe {
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        (GetMonitorInfoW(m, &mut mi) != 0).then_some(if work { mi.rcWork } else { mi.rcMonitor })
    }
}

impl Widget {
    pub fn new() -> Widget {
        Widget {
            bar: Cell::new(std::ptr::null_mut()),
            drop: Cell::new(std::ptr::null_mut()),
            view: View::new(ViewKind::Widget),
            dpi: Cell::new(96),
            collapsed: Cell::new(false),
            hidden_fs: Cell::new(false),
            hook: Cell::new(std::ptr::null_mut()),
            appbar: Cell::new(false),
            prev_fg: Cell::new(std::ptr::null_mut()),
            press: Cell::new(None),
            active: Cell::new(false),
            canvas: RefCell::new(None),
            drop_canvas: RefCell::new(None),
            mark: RefCell::new(None),
            classes: Cell::new(false),
        }
    }

    pub fn exists(&self) -> bool {
        !self.bar.get().is_null()
    }

    fn register_classes(&self) {
        if self.classes.replace(true) {
            return;
        }
        // SAFETY: class registration with our window procedures.
        unsafe {
            for (name, proc_, style) in [(BAR_CLASS, bar_proc as WndProc, 0u32), (DROP_CLASS, drop_proc as WndProc, CS_DROPSHADOW)] {
                let cls = w(name);
                let wc = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    style,
                    lpfnWndProc: Some(proc_),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinstance(),
                    hIcon: std::ptr::null_mut(),
                    hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                    hbrBackground: std::ptr::null_mut(),
                    lpszMenuName: std::ptr::null(),
                    lpszClassName: cls.as_ptr(),
                    hIconSm: std::ptr::null_mut(),
                };
                RegisterClassExW(&wc);
            }
        }
    }

    pub fn create(&self) {
        if self.exists() {
            return;
        }
        self.register_classes();
        let s = app().settings();
        let (bc, dc, title) = (w(BAR_CLASS), w(DROP_CLASS), w(tr(M::AppName)));
        // SAFETY: window creation with registered classes.
        unsafe {
            let ex = WS_EX_TOOLWINDOW | if s.widget_topmost { WS_EX_TOPMOST } else { 0 };
            let bar = CreateWindowExW(
                ex,
                bc.as_ptr(),
                title.as_ptr(),
                WS_POPUP | WS_CLIPCHILDREN,
                0,
                0,
                300,
                40,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinstance(),
                std::ptr::null(),
            );
            if bar.is_null() {
                return;
            }
            let drop = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                dc.as_ptr(),
                title.as_ptr(),
                WS_POPUP | WS_CLIPCHILDREN,
                0,
                0,
                300,
                100,
                bar,
                std::ptr::null_mut(),
                hinstance(),
                std::ptr::null(),
            );
            self.bar.set(bar);
            self.drop.set(drop);
            style_popup(bar);
            style_popup(drop);
            self.view.create(bar, drop);
            let hook = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                std::ptr::null_mut(),
                Some(fg_hook),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            self.hook.set(hook);
            let mut abd: APPBARDATA = std::mem::zeroed();
            abd.cbSize = size_of::<APPBARDATA>() as u32;
            abd.hWnd = bar;
            abd.uCallbackMessage = WM_APP_APPBAR;
            self.appbar.set(SHAppBarMessage(ABM_NEW, &mut abd) != 0);
        }
        self.collapsed.set(s.widget_autohide);
        self.place(&s);
        self.apply_opacity(&s);
        // SAFETY: shows without activating (no focus stealing).
        unsafe { ShowWindow(self.bar.get(), SW_SHOWNOACTIVATE) };
    }

    pub fn destroy(&self) {
        let bar = self.bar.replace(std::ptr::null_mut());
        if bar.is_null() {
            return;
        }
        // SAFETY: tearing down what create() made.
        unsafe {
            let hook = self.hook.replace(std::ptr::null_mut());
            if !hook.is_null() {
                UnhookWinEvent(hook);
            }
            if self.appbar.replace(false) {
                let mut abd: APPBARDATA = std::mem::zeroed();
                abd.cbSize = size_of::<APPBARDATA>() as u32;
                abd.hWnd = bar;
                SHAppBarMessage(ABM_REMOVE, &mut abd);
            }
            DestroyWindow(bar); // also destroys the owned dropdown
        }
        self.drop.set(std::ptr::null_mut());
        self.view.edit.set(std::ptr::null_mut());
        self.view.list.set(std::ptr::null_mut());
        self.view.items.borrow_mut().clear();
        *self.canvas.borrow_mut() = None;
        *self.drop_canvas.borrow_mut() = None;
    }

    fn metrics(&self, s: &Settings) -> (i32, i32) {
        let dpi = self.dpi.get().max(96);
        let h = px(s.widget_height() as f32, dpi);
        let w = if self.collapsed.get() { h } else { px(s.widget_width.clamp(200, 1200) as f32, dpi) };
        (w, h)
    }

    fn ensure_dpi(&self, dpi: u32) {
        let s = app().settings();
        let q = match s.widget_size {
            WidgetSize::Small => 13.5,
            WidgetSize::Medium => 15.0,
            WidgetSize::Large => 17.0,
        };
        self.dpi.set(dpi);
        self.view.update_metrics(dpi, q);
        *self.mark.borrow_mut() = None;
    }

    fn default_pos(&self, s: &Settings) -> (i32, i32) {
        // SAFETY: monitor query for the primary monitor.
        let m = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
        let work = monitor_rect(m, true).unwrap_or(RECT { left: 0, top: 0, right: 1280, bottom: 720 });
        let (w, _) = self.metrics(s);
        (work.left + (work.right - work.left - w) / 2, work.top + (work.bottom - work.top) / 10)
    }

    /// Positions and sizes the bar from settings.
    fn place(&self, s: &Settings) {
        let bar = self.bar.get();
        let (mut x, mut y) = if s.widget_placed { (s.widget_x, s.widget_y) } else { (0, 0) };
        // DPI of the target monitor first, so the size is right.
        let pt = POINT { x, y };
        // SAFETY: monitor queries.
        let mon = unsafe {
            if s.widget_placed { MonitorFromPoint(pt, MONITOR_DEFAULTTONULL) } else { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }
        };
        let mon = if mon.is_null() {
            // Saved position is off-screen (monitor removed): use the default.
            // SAFETY: monitor query.
            unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }
        } else {
            mon
        };
        let mut dx = 96u32;
        let mut dy = 96u32;
        // SAFETY: valid monitor.
        unsafe {
            if windows_sys::Win32::UI::HiDpi::GetDpiForMonitor(mon, windows_sys::Win32::UI::HiDpi::MDT_EFFECTIVE_DPI, &mut dx, &mut dy) < 0 {
                dx = 96;
            }
        }
        self.ensure_dpi(dx);
        if !s.widget_placed || monitor_rect(mon, true).is_none() {
            (x, y) = self.default_pos(s);
        }
        let (w, h) = self.metrics(s);
        if let Some(work) = monitor_rect(mon, true) {
            x = x.clamp(work.left, (work.right - w).max(work.left));
            y = y.clamp(work.top, (work.bottom - h).max(work.top));
        }
        let z = if s.widget_topmost { HWND_TOPMOST } else { HWND_NOTOPMOST };
        // SAFETY: valid window.
        unsafe { SetWindowPos(bar, z, x, y, w, h, SWP_NOACTIVATE) };
        self.layout_children();
    }

    fn layout_children(&self) {
        let s = app().settings();
        let (w, h) = self.metrics(&s);
        let dpi = self.dpi.get().max(96);
        let edit = self.view.edit.get();
        if self.collapsed.get() {
            // SAFETY: valid window.
            unsafe { ShowWindow(edit, SW_HIDE) };
        } else {
            let lh = self.view.fonts.borrow().as_ref().map_or(px(20.0, dpi), |f| f.query.px + px(6.0, dpi));
            let left = h - px(4.0, dpi);
            let right = w - if s.widget_locked { px(12.0, dpi) } else { px(26.0, dpi) };
            // SAFETY: valid window.
            unsafe { SetWindowPos(edit, std::ptr::null_mut(), left, (h - lh) / 2, (right - left).max(10), lh, SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW) };
        }
        // SAFETY: repaint request.
        unsafe { InvalidateRect(self.bar.get(), std::ptr::null(), 0) };
    }

    pub fn restyle(&self) {
        style_popup(self.bar.get());
        style_popup(self.drop.get());
        let d = self.dpi.get();
        self.ensure_dpi(d);
        self.place(&app().settings());
        self.relayout();
    }

    pub fn apply_settings(&self, old: &Settings, new: &Settings) {
        let geometry = old.widget_width != new.widget_width
            || old.widget_size != new.widget_size
            || old.widget_topmost != new.widget_topmost
            || old.widget_locked != new.widget_locked;
        let moved = (old.widget_x, old.widget_y, old.widget_placed) != (new.widget_x, new.widget_y, new.widget_placed);
        if old.widget_autohide != new.widget_autohide {
            self.collapsed.set(new.widget_autohide && !self.active.get());
        }
        if geometry || moved || old.widget_autohide != new.widget_autohide || old.font_scale != new.font_scale {
            if old.widget_size != new.widget_size || old.font_scale != new.font_scale {
                let d = self.dpi.get();
                self.ensure_dpi(d);
            }
            self.place(new);
        }
        if old.widget_opacity != new.widget_opacity {
            self.apply_opacity(new);
        }
        if old.widget_hide_fullscreen != new.widget_hide_fullscreen && !new.widget_hide_fullscreen && self.hidden_fs.replace(false) {
            // SAFETY: show without activation.
            unsafe { ShowWindow(self.bar.get(), SW_SHOWNOACTIVATE) };
        }
    }

    fn apply_opacity(&self, s: &Settings) {
        let bar = self.bar.get();
        let alpha = (s.widget_opacity.clamp(30, 100) * 255 / 100) as u8;
        // SAFETY: style change and layered attributes on our window.
        unsafe {
            let ex = GetWindowLongPtrW(bar, GWL_EXSTYLE) as u32;
            if alpha < 255 {
                SetWindowLongPtrW(bar, GWL_EXSTYLE, (ex | WS_EX_LAYERED) as isize);
                SetLayeredWindowAttributes(bar, 0, alpha, LWA_ALPHA);
            } else if ex & WS_EX_LAYERED != 0 {
                SetWindowLongPtrW(bar, GWL_EXSTYLE, (ex & !WS_EX_LAYERED) as isize);
                RedrawWindow(bar, std::ptr::null(), std::ptr::null_mut(), RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN);
            }
        }
    }

    /// Moves the widget back on screen after display changes.
    pub fn validate_position(&self) {
        if self.exists() {
            self.place(&app().settings());
            self.relayout();
        }
    }

    /// Shows or hides the results dropdown to match the current state.
    pub fn relayout(&self) {
        if !self.exists() {
            return;
        }
        let drop = self.drop.get();
        let rows = self.view.visible_rows() as i32;
        let has_query = !self.view.query.borrow().trim().is_empty() || self.view.actions.borrow().is_some();
        let show = self.active.get() && !self.collapsed.get() && rows > 0 && has_query;
        if !show {
            // SAFETY: valid window.
            unsafe { ShowWindow(drop, SW_HIDE) };
            return;
        }
        let dpi = self.dpi.get().max(96);
        let pad = px(6.0, dpi);
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: valid windows.
        unsafe { GetWindowRect(self.bar.get(), &mut rc) };
        let width = (rc.right - rc.left).max(px(380.0, dpi));
        let height = rows * self.view.row_h() + 2 * pad;
        // SAFETY: monitor query.
        let mon = unsafe { MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST) };
        let work = monitor_rect(mon, true).unwrap_or(rc);
        let gap = px(6.0, dpi);
        let below = rc.bottom + gap;
        let y = if below + height <= work.bottom || rc.top - gap - height < work.top { below } else { rc.top - gap - height };
        let x = rc.left.min(work.right - width).max(work.left);
        // SAFETY: valid windows.
        unsafe {
            SetWindowPos(drop, HWND_TOPMOST, x, y, width, height, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            SetWindowPos(
                self.view.list.get(),
                std::ptr::null_mut(),
                px(2.0, dpi),
                pad,
                width - px(4.0, dpi),
                rows * self.view.row_h(),
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            InvalidateRect(self.view.list.get(), std::ptr::null(), 0);
        }
    }

    fn expand(&self) {
        if self.collapsed.replace(false) {
            self.place(&app().settings());
        }
    }

    fn collapse(&self) {
        if !self.collapsed.replace(true) {
            self.place(&app().settings());
            self.relayout();
        }
    }

    /// Brings the widget up with keyboard focus (shortcut or tray when the
    /// launcher is off).
    pub fn focus(&self) {
        if !self.exists() {
            self.create();
        }
        self.hidden_fs.set(false);
        self.expand();
        // SAFETY: explicit user request; activates our own window.
        unsafe {
            let fg = GetForegroundWindow();
            if !fg.is_null() && !app().owns(fg) {
                self.prev_fg.set(fg);
            }
            ShowWindow(self.bar.get(), SW_SHOW);
            SetForegroundWindow(self.bar.get());
            SetFocus(self.view.edit.get());
        }
    }

    pub fn escape(&self) {
        if !self.view.text().is_empty() {
            self.view.set_text("", false);
            self.relayout();
            return;
        }
        self.dismiss(true);
    }

    /// After an action: clear, hide the dropdown, give focus back.
    pub fn dismiss(&self, restore_focus: bool) {
        if !self.view.text().is_empty() {
            self.view.set_text("", false);
        }
        // SAFETY: valid windows; the previous window may be gone (checked).
        unsafe {
            ShowWindow(self.drop.get(), SW_HIDE);
            let prev = self.prev_fg.get();
            if restore_focus && !prev.is_null() && IsWindow(prev) != 0 {
                SetForegroundWindow(prev);
            }
        }
    }

    fn on_foreground(&self, fg: HWND) {
        if !self.exists() {
            return;
        }
        let s = app().settings();
        let bar = self.bar.get();
        if is_desktop(fg) && !s.widget_topmost {
            // "Show desktop": keep the widget above the desktop.
            // SAFETY: z-order change without activation.
            unsafe { SetWindowPos(bar, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
        }
        self.check_fullscreen(fg);
    }

    fn check_fullscreen(&self, fg: HWND) {
        let s = app().settings();
        if !s.widget_hide_fullscreen {
            return;
        }
        let bar = self.bar.get();
        let fs = !fg.is_null() && !is_shell(fg) && !app().owns(fg) && {
            let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            // SAFETY: plain queries.
            unsafe {
                GetWindowRect(fg, &mut r);
                let fm = MonitorFromWindow(fg, MONITOR_DEFAULTTONULL);
                let bm = MonitorFromWindow(bar, MONITOR_DEFAULTTONEAREST);
                fm == bm && monitor_rect(fm, false).is_some_and(|m| r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom)
            }
        };
        if fs && !self.hidden_fs.get() {
            self.hidden_fs.set(true);
            // SAFETY: valid windows.
            unsafe {
                ShowWindow(self.drop.get(), SW_HIDE);
                ShowWindow(bar, SW_HIDE);
            }
        } else if !fs && self.hidden_fs.get() {
            self.hidden_fs.set(false);
            // SAFETY: show without activation.
            unsafe { ShowWindow(bar, SW_SHOWNOACTIVATE) };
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

    fn paint_bar(&self, hdc: HDC) {
        let s = app().settings();
        let (w, h) = self.metrics(&s);
        let mut slot = self.canvas.borrow_mut();
        if slot.as_ref().is_none_or(|c| c.w != w || c.h != h) {
            *slot = Canvas::new(w, h);
        }
        let Some(cv) = slot.as_mut() else { return };
        let pal = app().palette();
        let dpi = self.dpi.get().max(96);
        cv.fill(0, 0, w, h, pal.bg);
        let ms = (h as f32 * 0.42).round() as i32;
        let img = self.mark_image(ms, pal.accent);
        let mx = if self.collapsed.get() { (w - ms) / 2 } else { (h - ms) / 2 };
        cv.blit(mx, (h - ms) / 2, ms, ms, &img);
        if !self.collapsed.get() && !s.widget_locked {
            // Grip: two columns of dots, a hint that the bar can be dragged.
            let r = px(1.5, dpi) as f32;
            let gx = (w - px(14.0, dpi)) as f32;
            for row in -1..=1 {
                for col in 0..2 {
                    let cx = gx + col as f32 * px(5.0, dpi) as f32;
                    let cy = h as f32 / 2.0 + row as f32 * px(5.0, dpi) as f32;
                    cv.round_rect(cx - r, cy - r, 2.0 * r, 2.0 * r, r, pal.hint, 1.0);
                }
            }
        }
        if !crate::app::dwm_rounded() || pal.high_contrast {
            let b = pal.border;
            cv.fill(0, 0, w, 1, b);
            cv.fill(0, h - 1, w, 1, b);
            cv.fill(0, 0, 1, h, b);
            cv.fill(w - 1, 0, 1, h, b);
        }
        cv.present(hdc, 0, 0);
    }

    fn paint_drop(&self, hwnd: HWND, hdc: HDC) {
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: valid window.
        unsafe { GetClientRect(hwnd, &mut rc) };
        let (w, h) = (rc.right, rc.bottom);
        let mut slot = self.drop_canvas.borrow_mut();
        if slot.as_ref().is_none_or(|c| c.w != w || c.h != h) {
            *slot = Canvas::new(w, h);
        }
        let Some(cv) = slot.as_mut() else { return };
        let pal = app().palette();
        cv.fill(0, 0, w, h, pal.bg);
        if !crate::app::dwm_rounded() || pal.high_contrast {
            let b = pal.border;
            cv.fill(0, 0, w, 1, b);
            cv.fill(0, h - 1, w, 1, b);
            cv.fill(0, 0, 1, h, b);
            cv.fill(w - 1, 0, 1, h, b);
        }
        cv.present(hdc, 0, 0);
    }

    fn context_menu(&self, x: i32, y: i32) {
        let a = app();
        let s = a.settings();
        // SAFETY: menu created, tracked and destroyed here.
        let cmd = unsafe {
            let m = CreatePopupMenu();
            let add = |id: usize, text: &str, checked: bool| {
                let t = w(text);
                AppendMenuW(m, MF_STRING | if checked { MF_CHECKED } else { 0 }, id, t.as_ptr());
            };
            add(MENU_LOCK, tr(M::SetLocked), s.widget_locked);
            add(MENU_TOP, tr(M::SetTopmost), s.widget_topmost);
            add(MENU_COLLAPSE, tr(M::SetAutoHide), s.widget_autohide);
            AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
            add(MENU_SETTINGS, tr(M::TraySettings), false);
            add(MENU_HIDE, tr(M::CmdToggleWidget), false);
            a.menu_open.set(true);
            let c = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, x, y, 0, self.bar.get(), std::ptr::null());
            a.menu_open.set(false);
            DestroyMenu(m);
            c as usize
        };
        let mut ns = (*s).clone();
        match cmd {
            MENU_LOCK => ns.widget_locked = !ns.widget_locked,
            MENU_TOP => ns.widget_topmost = !ns.widget_topmost,
            MENU_COLLAPSE => ns.widget_autohide = !ns.widget_autohide,
            MENU_SETTINGS => {
                a.settings_ui.open(Some(crate::settings_ui::Page::Widget));
                return;
            }
            MENU_HIDE => ns.mode = Mode::Launcher,
            _ => return,
        }
        a.apply_settings(ns);
    }

    fn save_position(&self) {
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: valid window.
        unsafe { GetWindowRect(self.bar.get(), &mut rc) };
        let a = app();
        let mut s = (*a.settings()).clone();
        s.widget_x = rc.left;
        s.widget_y = rc.top;
        s.widget_placed = true;
        a.apply_settings(s);
    }
}

type WndProc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

unsafe extern "system" fn fg_hook(_h: HWINEVENTHOOK, _ev: u32, hwnd: HWND, _obj: i32, _child: i32, _thread: u32, _time: u32) {
    if let Some(a) = try_app() {
        a.widget.on_foreground(hwnd);
    }
}

unsafe extern "system" fn bar_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(a) = try_app() else {
        // SAFETY: default processing before startup.
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    };
    let wd = &a.widget;
    match msg {
        WM_PAINT => {
            // SAFETY: paired BeginPaint/EndPaint.
            unsafe {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let dc = BeginPaint(hwnd, &mut ps);
                wd.paint_bar(dc);
                EndPaint(hwnd, &ps);
            }
            return 0;
        }
        WM_ERASEBKGND => return 1,
        WM_ACTIVATE => {
            let active = loword(wp) as u32 != WA_INACTIVE;
            wd.active.set(active);
            if active {
                let other = lp as HWND;
                if !other.is_null() && !a.owns(other) {
                    wd.prev_fg.set(other);
                }
                wd.expand();
                // SAFETY: focus our edit box.
                unsafe { SetFocus(wd.view.edit.get()) };
            } else if a.settings().widget_autohide && !a.menu_open.get() {
                wd.collapse();
            }
            wd.relayout();
            return 0;
        }
        WM_COMMAND => {
            if loword(wp) as i32 == ID_EDIT && crate::util::hiword(wp) as u32 == EN_CHANGE {
                wd.view.on_change();
                if wd.view.text().trim().is_empty() {
                    wd.relayout();
                }
                return 0;
            }
        }
        WM_CTLCOLOREDIT => return a.edit_colors(wp as HDC),
        WM_LBUTTONDOWN => {
            let (x, y) = lparam_xy(lp);
            let mut pt = POINT { x, y };
            // SAFETY: coordinate conversion and mouse capture on our window.
            unsafe {
                ClientToScreen(hwnd, &mut pt);
                SetCapture(hwnd);
            }
            wd.press.set(Some((pt.x, pt.y)));
            return 0;
        }
        WM_MOUSEMOVE => {
            if let Some((px0, py0)) = wd.press.get()
                // SAFETY: plain query.
                && unsafe { GetCapture() } == hwnd
                && !a.settings().widget_locked
            {
                let (x, y) = lparam_xy(lp);
                let mut pt = POINT { x, y };
                // SAFETY: plain queries.
                let (dx, dy) = unsafe {
                    ClientToScreen(hwnd, &mut pt);
                    (GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG))
                };
                if (pt.x - px0).abs() > dx || (pt.y - py0).abs() > dy {
                    wd.press.set(None);
                    // SAFETY: hands the drag to the system move loop.
                    unsafe {
                        ReleaseCapture();
                        SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as usize, ((py0 as u32 as isize) << 16) | (px0 as u16 as isize));
                    }
                }
            }
            return 0;
        }
        WM_LBUTTONUP => {
            // SAFETY: plain query/release.
            unsafe {
                if GetCapture() == hwnd {
                    ReleaseCapture();
                }
            }
            if wd.press.replace(None).is_some() {
                // A click (not a drag): open the search box.
                wd.focus();
            }
            return 0;
        }
        WM_RBUTTONUP => {
            let (x, y) = lparam_xy(lp);
            let mut pt = POINT { x, y };
            // SAFETY: coordinate conversion.
            unsafe { ClientToScreen(hwnd, &mut pt) };
            wd.context_menu(pt.x, pt.y);
            return 0;
        }
        WM_CONTEXTMENU => {
            let (x, y) = lparam_xy(lp);
            if x == -1 && y == -1 {
                let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                // SAFETY: valid window.
                unsafe { GetWindowRect(hwnd, &mut rc) };
                wd.context_menu(rc.left, rc.bottom);
            } else {
                wd.context_menu(x, y);
            }
            return 0;
        }
        WM_EXITSIZEMOVE => {
            wd.save_position();
            wd.relayout();
            return 0;
        }
        WM_MOVING => {
            // Keep the bar on a monitor's work area while dragging.
            // SAFETY: lParam is the proposed RECT.
            let r = unsafe { &mut *(lp as *mut RECT) };
            // SAFETY: monitor query.
            let mon = unsafe { MonitorFromRect(r, MONITOR_DEFAULTTONEAREST) };
            if let Some(work) = monitor_rect(mon, true) {
                let (w, h) = (r.right - r.left, r.bottom - r.top);
                r.left = r.left.clamp(work.left, (work.right - w).max(work.left));
                r.top = r.top.clamp(work.top, (work.bottom - h).max(work.top));
                r.right = r.left + w;
                r.bottom = r.top + h;
            }
            return 1;
        }
        WM_DPICHANGED => {
            wd.ensure_dpi(loword(wp) as u32);
            // SAFETY: lParam is the suggested RECT.
            let r = unsafe { &*(lp as *const RECT) };
            let s = a.settings();
            let (w, h) = wd.metrics(&s);
            // SAFETY: valid window.
            unsafe { SetWindowPos(hwnd, std::ptr::null_mut(), r.left, r.top, w, h, SWP_NOZORDER | SWP_NOACTIVATE) };
            wd.layout_children();
            wd.relayout();
            return 0;
        }
        WM_APP_APPBAR => {
            // ABN_FULLSCREENAPP = 2: a full-screen app opened or closed.
            if wp == 2 {
                // SAFETY: plain query.
                let fg = unsafe { GetForegroundWindow() };
                wd.check_fullscreen(fg);
            }
            return 0;
        }
        WM_MOUSEACTIVATE => {
            // Clicks on the bar activate it (the user chose to use it).
            return MA_ACTIVATE as LRESULT;
        }
        _ => {}
    }
    let _ = GetDpiForWindow;
    // SAFETY: default processing.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

unsafe extern "system" fn drop_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(a) = try_app() else {
        // SAFETY: default processing before startup.
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    };
    let wd = &a.widget;
    match msg {
        WM_PAINT => {
            // SAFETY: paired BeginPaint/EndPaint.
            unsafe {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let dc = BeginPaint(hwnd, &mut ps);
                wd.paint_drop(hwnd, dc);
                EndPaint(hwnd, &ps);
            }
            return 0;
        }
        WM_ERASEBKGND => return 1,
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_DRAWITEM => {
            // SAFETY: lParam is a DRAWITEMSTRUCT.
            let dis = unsafe { &*(lp as *const DRAWITEMSTRUCT) };
            wd.view.draw_item(dis);
            return 1;
        }
        WM_MEASUREITEM => {
            // SAFETY: lParam is a MEASUREITEMSTRUCT.
            let mis = unsafe { &mut *(lp as *mut MEASUREITEMSTRUCT) };
            mis.itemHeight = wd.view.row_h().max(1) as u32;
            return 1;
        }
        _ => {}
    }
    // SAFETY: default processing.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}
