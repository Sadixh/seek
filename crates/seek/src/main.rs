//! Seek — find anything, instantly.
//!
//! Command line:
//!   seek.exe               start (or open the launcher of the running copy)
//!   seek.exe --background  start without opening anything (sign-in start)
//!   seek.exe --settings    open settings
//!   seek.exe --toggle-widget
//!   seek.exe --quit        close the running copy

#![windows_subsystem = "windows"]

mod app;
mod apps;
mod com;
mod gfx;
mod icons;
mod launcher;
mod places;
mod searchui;
mod settings_ui;
mod shell;
mod system;
mod theme;
mod tray;
mod util;
mod widget;

use app::{App, COPYDATA_TAG, MAIN_CLASS, Remote, hinstance};
use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::Ole::OleInitialize;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::util::w;

fn parse_args() -> Remote {
    let mut r = Remote::Show;
    for a in std::env::args().skip(1) {
        match a.as_str() {
            "--background" => r = Remote::Background,
            "--settings" => r = Remote::Settings,
            "--quit" => r = Remote::Quit,
            "--toggle-widget" => r = Remote::ToggleWidget,
            _ => {}
        }
    }
    r
}

/// Sends `cmd` to the running instance. Returns true if delivered.
fn forward(cmd: Remote) -> bool {
    let cls = w(MAIN_CLASS);
    // SAFETY: plain window lookup and a synchronous WM_COPYDATA with a
    // buffer that outlives the call.
    unsafe {
        let target = FindWindowW(cls.as_ptr(), std::ptr::null());
        if target.is_null() {
            return false;
        }
        // Let the running copy bring its window to the front.
        let mut pid = 0u32;
        GetWindowThreadProcessId(target, &mut pid);
        AllowSetForegroundWindow(pid);
        let data: Vec<u16> = cmd.as_str().encode_utf16().collect();
        let cds = COPYDATASTRUCT { dwData: COPYDATA_TAG, cbData: (data.len() * 2) as u32, lpData: data.as_ptr() as *mut _ };
        let mut result = 0usize;
        SendMessageTimeoutW(target, WM_COPYDATA, 0, &cds as *const _ as isize, SMTO_ABORTIFHUNG, 3000, &mut result) != 0
    }
}

fn create_main_window() -> HWND {
    let cls = w(MAIN_CLASS);
    // SAFETY: class registration and creation of a hidden top-level
    // window (not message-only, so it receives shell broadcasts).
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(app::main_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance(),
            hIcon: LoadIconW(hinstance(), util::res_id(1)),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: cls.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        RegisterClassExW(&wc);
        let title = w("Seek");
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            cls.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance(),
            std::ptr::null(),
        )
    }
}

fn main() {
    let t0 = util::now_us();
    let cmd = parse_args();

    // One copy per user session.
    let name = w("Local\\Seek.SingleInstance.6f1c2b7e");
    // SAFETY: named mutex; the handle is kept for the life of the process.
    let _mutex = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    // SAFETY: reads the error of the call above.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        // Retry briefly: the first copy may still be creating its window.
        for _ in 0..20 {
            if forward(cmd) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        return;
    }
    if cmd == Remote::Quit {
        return;
    }

    let data_dir = util::data_dir();
    let _ = std::fs::create_dir_all(&data_dir);
    util::init_log(&data_dir);
    // A panic ends only its own thread (search, indexer, ...), which would
    // otherwise go unnoticed in a GUI process. Log where it happened, but
    // not the message, which can quote query text or file names.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let at = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
        util::log(&format!("panic in thread {thread} at {at}"));
        default_hook(info);
    }));
    if util::tracing() {
        seek_core::trace::set_sink(|m| util::log(&format!("trace: {m}")));
    }
    let (settings, first_run) = app::load_settings(&data_dir.join("settings.ini"));
    seek_core::i18n::set_language(&settings.language, Some(&util::exe_dir().join("locales")));

    // SAFETY: COM/OLE on the UI thread (folder picker, clipboard).
    unsafe { OleInitialize(std::ptr::null_mut()) };

    let main = create_main_window();
    if main.is_null() {
        util::log("could not create the main window");
        return;
    }
    let show_on_startup = settings.show_on_startup;
    let app = App::init(main, data_dir, settings, first_run);
    if util::tracing() {
        util::log(&format!("trace: startup to ready {} us", util::now_us() - t0));
    }

    match cmd {
        Remote::Settings => app.settings_ui.open(None),
        Remote::ToggleWidget => app.toggle_widget(),
        Remote::Show if (first_run || show_on_startup) && app.settings().launcher_enabled() => {
            app.launcher.show();
        }
        _ => {}
    }
    if first_run && !app.settings().launcher_enabled() {
        app.widget.focus();
    }

    // SAFETY: standard message loop; dialog navigation for settings.
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            let settings = app.settings_ui.hwnd();
            if !settings.is_null() && IsDialogMessageW(settings, &msg) != 0 {
                app.settings_ui.after_dialog_message();
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
