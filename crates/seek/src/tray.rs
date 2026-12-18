//! Notification-area icon with a small menu.

use std::cell::Cell;

use seek_core::i18n::{M, fmt, tr};
use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows_sys::Win32::UI::Controls::{LIM_SMALL, LoadIconMetric};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::app::{WM_APP_TRAY, app, hinstance};
use crate::util::{loword, w};

const ICON_ID: u32 = 1;
const NIN_KEYSELECT_V: u32 = NIN_SELECT | NINF_KEY;
const CMD_OPEN: usize = 1;
const CMD_WIDGET: usize = 2;
const CMD_SETTINGS: usize = 3;
const CMD_PAUSE: usize = 4;
const CMD_QUIT: usize = 5;

pub struct Tray {
    shown: Cell<bool>,
    icon: Cell<HICON>,
}

fn copy_into(dst: &mut [u16], s: &str) {
    let v: Vec<u16> = s.encode_utf16().take(dst.len() - 1).collect();
    dst[..v.len()].copy_from_slice(&v);
    dst[v.len()] = 0;
}

impl Tray {
    pub fn new() -> Tray {
        Tray { shown: Cell::new(false), icon: Cell::new(std::ptr::null_mut()) }
    }

    pub fn is_shown(&self) -> bool {
        self.shown.get()
    }

    fn load_icon(&self) -> HICON {
        // Resource 3 is the light glyph for dark taskbars, 2 the dark glyph.
        let id = if crate::theme::taskbar_dark() || crate::theme::high_contrast() { 3usize } else { 2 };
        let mut h: HICON = std::ptr::null_mut();
        // SAFETY: loads an icon resource from this module at small size.
        unsafe {
            if LoadIconMetric(hinstance(), id as *const u16, LIM_SMALL, &mut h) < 0 {
                h = LoadIconW(hinstance(), std::ptr::dangling::<u16>());
            }
        }
        let old = self.icon.replace(h);
        if !old.is_null() {
            // SAFETY: icon we loaded earlier.
            unsafe { DestroyIcon(old) };
        }
        h
    }

    fn tip(&self) -> String {
        match app().hotkey.borrow().active.clone() {
            Some(hk) if app().settings().launcher_enabled() => fmt(M::TrayTooltip, &[&hk]),
            _ => tr(M::TrayTooltipNoHotkey).to_string(),
        }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        // SAFETY: plain data, zero is a valid initial state.
        let mut d: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        d.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        d.hWnd = app().main;
        d.uID = ICON_ID;
        d
    }

    pub fn add(&self) {
        if self.shown.get() {
            return;
        }
        let mut d = self.data();
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        d.uCallbackMessage = WM_APP_TRAY;
        d.hIcon = self.load_icon();
        copy_into(&mut d.szTip, &self.tip());
        // SAFETY: valid notify data.
        unsafe {
            if Shell_NotifyIconW(NIM_ADD, &d) != 0 {
                d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                Shell_NotifyIconW(NIM_SETVERSION, &d);
                self.shown.set(true);
            }
        }
    }

    pub fn remove(&self) {
        if !self.shown.replace(false) {
            return;
        }
        let d = self.data();
        // SAFETY: valid notify data.
        unsafe { Shell_NotifyIconW(NIM_DELETE, &d) };
    }

    /// Explorer restarted: add the icon again.
    pub fn readd(&self) {
        if self.shown.replace(false) {
            self.add();
        }
    }

    pub fn update_icon(&self) {
        if !self.shown.get() {
            return;
        }
        let mut d = self.data();
        d.uFlags = NIF_ICON;
        d.hIcon = self.load_icon();
        // SAFETY: valid notify data.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
    }

    pub fn update_tip(&self) {
        if !self.shown.get() {
            return;
        }
        let mut d = self.data();
        d.uFlags = NIF_TIP | NIF_SHOWTIP;
        copy_into(&mut d.szTip, &self.tip());
        // SAFETY: valid notify data.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
    }

    /// Shows a notification (respecting Focus assist / quiet time).
    pub fn balloon(&self, title: &str, text: &str, warning: bool) {
        if !self.shown.get() {
            return;
        }
        let mut d = self.data();
        d.uFlags = NIF_INFO;
        copy_into(&mut d.szInfoTitle, title);
        copy_into(&mut d.szInfo, text);
        d.dwInfoFlags = (if warning { NIIF_WARNING } else { NIIF_INFO }) | NIIF_RESPECT_QUIET_TIME;
        // SAFETY: valid notify data.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
    }

    fn menu(&self, x: i32, y: i32) {
        let a = app();
        let s = a.settings();
        // SAFETY: menu created, tracked and destroyed here; the owner is
        // brought to the foreground first as TrackPopupMenu requires.
        let cmd = unsafe {
            let m = CreatePopupMenu();
            let add = |id: usize, text: &str, flags: u32| {
                let t = w(text);
                AppendMenuW(m, MF_STRING | flags, id, t.as_ptr());
            };
            if s.launcher_enabled() {
                add(CMD_OPEN, tr(M::TrayOpen), 0);
                SetMenuDefaultItem(m, CMD_OPEN as u32, 0);
            }
            add(CMD_WIDGET, tr(M::TrayWidget), if s.widget_enabled() { MF_CHECKED } else { 0 });
            add(CMD_SETTINGS, tr(M::TraySettings), 0);
            if s.provider_files && !s.index_roots.is_empty() {
                add(CMD_PAUSE, tr(M::TrayPause), if s.index_paused { MF_CHECKED } else { 0 });
            }
            AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
            add(CMD_QUIT, tr(M::TrayQuit), 0);
            SetForegroundWindow(a.main);
            a.menu_open.set(true);
            let c = TrackPopupMenuEx(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, x, y, a.main, std::ptr::null());
            a.menu_open.set(false);
            PostMessageW(a.main, WM_NULL, 0, 0);
            DestroyMenu(m);
            c as usize
        };
        match cmd {
            CMD_OPEN => a.launcher.show(),
            CMD_WIDGET => a.toggle_widget(),
            CMD_SETTINGS => a.settings_ui.open(None),
            CMD_PAUSE => {
                let mut ns = (*s).clone();
                ns.index_paused = !ns.index_paused;
                a.apply_settings(ns);
            }
            CMD_QUIT => a.quit(),
            _ => {}
        }
    }

    /// Callback message (NOTIFYICON_VERSION_4 layout).
    pub fn on_message(&self, wp: WPARAM, lp: LPARAM) {
        let event = loword(lp as usize) as u32;
        let a = app();
        match event {
            NIN_SELECT | NIN_KEYSELECT_V => {
                if a.settings().launcher_enabled() {
                    a.launcher.toggle();
                } else {
                    a.widget.focus();
                }
            }
            WM_CONTEXTMENU => {
                let (x, y) = (loword(wp) as i16 as i32, crate::util::hiword(wp) as i16 as i32);
                let _ = POINT { x, y };
                self.menu(x, y);
            }
            _ => {}
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let h = self.icon.get();
        if !h.is_null() {
            // SAFETY: icon we loaded.
            unsafe { DestroyIcon(h) };
        }
    }
}

#[allow(dead_code)]
fn _assert_hwnd(_: HWND) {}
