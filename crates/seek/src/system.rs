//! Windows integration: start at sign-in, global shortcut registration,
//! full-screen detection and screen-reader announcements.

use seek_core::hotkey::Hotkey;
use windows_sys::Win32::Foundation::{GetLastError, HWND, SysAllocString, SysFreeString};
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::Accessibility::{
    NotificationKind_ActionCompleted, NotificationProcessing_ImportantMostRecent, UiaClientsAreListening, UiaHostProviderFromHwnd, UiaRaiseNotificationEvent,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey};
use windows_sys::Win32::UI::Shell::SHQueryUserNotificationState;

use crate::com::{Com, IUnknownVtbl};
use crate::util::w;

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_VALUE: &str = "Seek";

fn run_command() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(format!("\"{}\" --background", exe.display()))
}

/// The current "start at sign-in" registration, if any.
pub fn run_at_login() -> Option<String> {
    let (k, v) = (w(RUN_KEY), w(RUN_VALUE));
    let mut buf = vec![0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: valid strings and buffer of the stated size.
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len) };
    (r == 0).then(|| crate::util::from_wide(&buf))
}

/// True if Seek is registered to start at sign-in with this executable.
pub fn run_at_login_is_current() -> bool {
    run_at_login().is_some_and(|c| Some(c) == run_command())
}

/// Adds or removes the per-user "start at sign-in" entry (HKCU only; no
/// administrator rights are needed or used).
pub fn set_run_at_login(on: bool) -> bool {
    let (k, v) = (w(RUN_KEY), w(RUN_VALUE));
    // SAFETY: valid strings; the data buffer outlives the call.
    unsafe {
        if on {
            let Some(cmd) = run_command() else { return false };
            let data = w(&cmd);
            RegSetKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr(), REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32) == 0
        } else {
            let r = RegDeleteKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), v.as_ptr());
            r == 0 || r == 2 // ERROR_FILE_NOT_FOUND: already absent
        }
    }
}

/// Registers a global shortcut. On failure returns the Win32 error
/// (1409 = ERROR_HOTKEY_ALREADY_REGISTERED means another app owns it).
pub fn register_hotkey(hwnd: HWND, id: i32, hk: &Hotkey) -> Result<(), u32> {
    const MOD_NOREPEAT: u32 = 0x4000;
    // SAFETY: plain registration on our own window.
    let ok = unsafe { RegisterHotKey(hwnd, id, hk.modifiers() | MOD_NOREPEAT, hk.vk as u32) };
    // SAFETY: reads the calling thread's last error.
    if ok != 0 { Ok(()) } else { Err(unsafe { GetLastError() }) }
}

pub fn unregister_hotkey(hwnd: HWND, id: i32) {
    // SAFETY: unregistering an id that is not registered is harmless.
    unsafe {
        UnregisterHotKey(hwnd, id);
    }
}

/// True while a full-screen application (game, video, presentation) is in
/// front, as reported by the shell's notification state.
pub fn fullscreen_active() -> bool {
    let mut state = 0;
    // SAFETY: out parameter.
    let hr = unsafe { SHQueryUserNotificationState(&mut state) };
    // QUNS_BUSY = 2, QUNS_RUNNING_D3D_FULL_SCREEN = 3, QUNS_PRESENTATION_MODE = 4
    hr >= 0 && matches!(state, 2..=4)
}

/// Asks screen readers to speak `text` (UI Automation notification).
pub fn announce(hwnd: HWND, text: &str) {
    // SAFETY: the provider is released by `Com`; BSTRs are freed after use.
    unsafe {
        if UiaClientsAreListening() == 0 {
            return;
        }
        let mut provider = std::ptr::null_mut();
        if UiaHostProviderFromHwnd(hwnd, &mut provider) < 0 || provider.is_null() {
            return;
        }
        let provider = Com(provider);
        let _ = size_of::<IUnknownVtbl>();
        let (t, id) = (w(text), w("seek-results"));
        let (bt, bid) = (SysAllocString(t.as_ptr()), SysAllocString(id.as_ptr()));
        UiaRaiseNotificationEvent(provider.0, NotificationKind_ActionCompleted, NotificationProcessing_ImportantMostRecent, bt, bid);
        SysFreeString(bt);
        SysFreeString(bid);
    }
}
