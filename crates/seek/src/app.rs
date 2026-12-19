//! Application state and the hidden main window that receives engine
//! notifications, the global shortcut, tray events and system broadcasts.
//!
//! All UI lives on one thread. The `App` is leaked once at startup and
//! reached through a thread-local, so window procedures can find it.
//! `RefCell` borrows are never held across calls that may re-enter a
//! window procedure (SendMessage, ShowWindow, SetWindowPos, menus).

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use seek_core::engine::{Engine, Notice, Phase};
use seek_core::i18n::{self, M, fmt, tr};
use seek_core::results::{App as AppEntryData, Command};
use seek_core::settings::{Mode, Settings};
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{CreateSolidBrush, DeleteObject, HBRUSH, HDC, SetBkColor, SetTextColor};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::icons::Icons;
use crate::launcher::Launcher;
use crate::searchui::View;
use crate::settings_ui::SettingsUi;
use crate::shell::{self, Exec};
use crate::theme::{self, Palette};
use crate::tray::Tray;
use crate::util::{self, SendHwnd, w};
use crate::widget::Widget;

pub const WM_APP_RESULTS: u32 = WM_APP + 1;
pub const WM_APP_STATUS: u32 = WM_APP + 2;
pub const WM_APP_ICONS: u32 = WM_APP + 3;
pub const WM_APP_ERROR: u32 = WM_APP + 4;
pub const WM_APP_APPS: u32 = WM_APP + 5;
pub const WM_APP_TRAY: u32 = WM_APP + 6;

pub const MAIN_CLASS: &str = "SeekMain";
/// `dwData` tag for commands sent by a second instance.
pub const COPYDATA_TAG: usize = 0x5345_454B;

const HOTKEY_ID: i32 = 1;
const TIMER_FLUSH: usize = 1;
const TIMER_STATUS: usize = 2;
const TIMER_SAVE: usize = 3;
const TIMER_APPS: usize = 4;

/// Which search surface an action came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Host {
    Launcher,
    Widget,
}

/// Commands accepted from a second instance (whitelist).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Remote {
    Show,
    Settings,
    Quit,
    ToggleWidget,
    Background,
}

impl Remote {
    pub fn parse(s: &str) -> Option<Remote> {
        Some(match s {
            "show" => Remote::Show,
            "settings" => Remote::Settings,
            "quit" => Remote::Quit,
            "toggle-widget" => Remote::ToggleWidget,
            "background" => Remote::Background,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Remote::Show => "show",
            Remote::Settings => "settings",
            Remote::Quit => "quit",
            Remote::ToggleWidget => "toggle-widget",
            Remote::Background => "background",
        }
    }
}

/// State of the global shortcut.
#[derive(Clone, Debug, Default)]
pub struct HotkeyState {
    /// The shortcut currently registered.
    pub active: Option<String>,
    /// Problem to report in settings.
    pub problem: Option<String>,
}

pub struct App {
    pub main: HWND,
    pub engine: Engine,
    pub icons: Icons,
    pub launcher: Launcher,
    pub widget: Widget,
    pub tray: Tray,
    pub settings_ui: SettingsUi,
    pub menu_open: Cell<bool>,
    /// Theme last applied to popup menus (0 = not yet).
    menu_mode: Cell<u8>,
    pub hotkey: RefCell<HotkeyState>,
    palette: Cell<Palette>,
    edit_brush: Cell<HBRUSH>,
    errors: Arc<Mutex<Vec<String>>>,
    apps_out: Arc<Mutex<Option<Vec<AppEntryData>>>>,
    apps_running: Cell<bool>,
    apps_at: Cell<u64>,
    status_posted: Arc<AtomicBool>,
    trace_key: Cell<u64>,
    trace_hotkey: Cell<u64>,
    settings_path: PathBuf,
    pending_save: Cell<bool>,
    rounded: Cell<bool>,
    taskbar_created: u32,
    quitting: Cell<bool>,
}

thread_local! {
    static APP: Cell<Option<&'static App>> = const { Cell::new(None) };
    static HINST: Cell<HINSTANCE> = const { Cell::new(std::ptr::null_mut()) };
}

pub fn try_app() -> Option<&'static App> {
    APP.with(|a| a.get())
}

/// The application. Only valid after startup on the UI thread.
pub fn app() -> &'static App {
    try_app().expect("Seek UI used before startup")
}

pub fn hinstance() -> HINSTANCE {
    HINST.with(|h| {
        if h.get().is_null() {
            // SAFETY: a null module name returns this executable's handle.
            h.set(unsafe { GetModuleHandleW(std::ptr::null()) });
        }
        h.get()
    })
}

/// True once DWM accepted a rounded-corner request (Windows 11).
pub fn dwm_rounded() -> bool {
    try_app().is_some_and(|a| a.rounded.get())
}

/// Applies Seek's DWM look to a popup: rounded corners, border colour and
/// dark-mode frame hints.
pub fn style_popup(hwnd: HWND) {
    let Some(a) = try_app() else { return };
    let pal = a.palette();
    // SAFETY: documented DWM attributes with correctly sized values.
    unsafe {
        let dark: i32 = pal.dark as i32;
        DwmSetWindowAttribute(hwnd, 20, (&dark as *const i32).cast(), 4);
        let corner: i32 = 2; // DWMWCP_ROUND
        let hr = DwmSetWindowAttribute(hwnd, 33, (&corner as *const i32).cast(), 4);
        a.rounded.set(hr >= 0);
        let border: u32 = if pal.high_contrast { 0xFFFF_FFFF } else { theme::cref(pal.border) };
        DwmSetWindowAttribute(hwnd, 34, (&border as *const u32).cast(), 4);
    }
}

fn tz_offset_secs() -> i64 {
    // SAFETY: out parameter.
    unsafe {
        let mut tz: TIME_ZONE_INFORMATION = std::mem::zeroed();
        let r = GetTimeZoneInformation(&mut tz);
        let mut bias = tz.Bias as i64;
        if r == 2 {
            bias += tz.DaylightBias as i64;
        } else if r == 1 {
            bias += tz.StandardBias as i64;
        }
        -bias * 60
    }
}

/// Reads settings; on first run, prepares sensible defaults.
pub fn load_settings(path: &std::path::Path) -> (Settings, bool) {
    let defaults = Settings::default();
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let (s, problems) = Settings::parse(&text, &defaults);
            for p in problems.iter().take(20) {
                util::log(&format!("settings: {p}"));
            }
            (s, false)
        }
        Err(_) => {
            let mut s = defaults;
            if let Some(home) = util::profile_dir() {
                s.index_roots = vec![home.to_string_lossy().to_string()];
            }
            // The installer (or the user) decides about sign-in start; adopt
            // what is registered instead of adding an entry silently.
            s.start_with_windows = crate::system::run_at_login_is_current();
            (s, true)
        }
    }
}

impl App {
    /// Creates the application. `main` is the already created main window.
    pub fn init(main: HWND, data_dir: PathBuf, settings: Settings, first_run: bool) -> &'static App {
        let notify_hwnd = SendHwnd::new(main);
        let status_posted = Arc::new(AtomicBool::new(false));
        let sp = status_posted.clone();
        let engine = Engine::start(data_dir.clone(), settings.clone(), move |n| match n {
            Notice::Results(g) => notify_hwnd.post(WM_APP_RESULTS, g as usize, 0),
            Notice::Status => {
                if !sp.swap(true, Ordering::AcqRel) {
                    notify_hwnd.post(WM_APP_STATUS, 0, 0);
                }
            }
        });
        engine.set_tz_offset(tz_offset_secs());
        let settings_path = data_dir.join("settings.ini");
        let app = Box::leak(Box::new(App {
            main,
            engine,
            icons: Icons::new(SendHwnd::new(main), WM_APP_ICONS, data_dir.display().to_string()),
            launcher: Launcher::new(),
            widget: Widget::new(),
            tray: Tray::new(),
            settings_ui: SettingsUi::new(),
            menu_open: Cell::new(false),
            menu_mode: Cell::new(0),
            hotkey: RefCell::new(HotkeyState::default()),
            palette: Cell::new(theme::palette(&settings)),
            edit_brush: Cell::new(std::ptr::null_mut()),
            errors: Arc::new(Mutex::new(Vec::new())),
            apps_out: Arc::new(Mutex::new(None)),
            apps_running: Cell::new(false),
            apps_at: Cell::new(0),
            status_posted,
            trace_key: Cell::new(0),
            trace_hotkey: Cell::new(0),
            settings_path,
            pending_save: Cell::new(first_run),
            rounded: Cell::new(false),
            // SAFETY: registering a well-known shell message name.
            taskbar_created: unsafe { RegisterWindowMessageW(w("TaskbarCreated").as_ptr()) },
            quitting: Cell::new(false),
        }));
        APP.with(|a| a.set(Some(app)));
        app.rebuild_brush();
        app.launcher.create();
        if settings.widget_enabled() {
            app.widget.create();
        }
        if settings.tray_icon {
            app.tray.add();
        }
        app.register_hotkey(&settings);
        if first_run {
            app.save_now();
        }
        // Enumerate applications shortly after startup, off the UI thread.
        // SAFETY: timer on our own window.
        unsafe { SetTimer(main, TIMER_APPS, 1500, None) };
        app
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    pub fn settings(&self) -> Arc<Settings> {
        self.engine.settings()
    }

    pub fn palette(&self) -> Palette {
        self.palette.get()
    }

    /// Matches popup menus to the current theme; called just before a menu
    /// opens, so startup pays nothing for it.
    pub fn prepare_menu(&self) {
        let p = self.palette();
        let mode = if p.high_contrast {
            1
        } else if p.dark {
            2
        } else {
            3
        };
        if self.menu_mode.replace(mode) != mode {
            theme::set_menu_mode(p.dark, p.high_contrast);
        }
    }

    pub fn widget_view(&self) -> Option<&View> {
        self.widget.exists().then_some(&self.widget.view)
    }

    /// True if `hwnd` belongs to this process.
    pub fn owns(&self, hwnd: HWND) -> bool {
        let mut pid = 0u32;
        // SAFETY: plain queries.
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
            pid == GetCurrentProcessId()
        }
    }

    fn rebuild_brush(&self) {
        let old = self.edit_brush.get();
        // SAFETY: brush created here, old one deleted after replacement.
        unsafe {
            self.edit_brush.set(CreateSolidBrush(theme::cref(self.palette().bg)));
            if !old.is_null() {
                DeleteObject(old);
            }
        }
    }

    /// Colours for the search edit boxes (WM_CTLCOLOREDIT).
    pub fn edit_colors(&self, dc: HDC) -> LRESULT {
        let p = self.palette();
        // SAFETY: valid DC from the message.
        unsafe {
            SetTextColor(dc, theme::cref(p.text));
            SetBkColor(dc, theme::cref(p.bg));
        }
        self.edit_brush.get() as LRESULT
    }

    /// Recomputes colours after a theme or settings change.
    pub fn restyle(&self) {
        self.palette.set(theme::palette(&self.settings()));
        self.rebuild_brush();
        self.icons.clear();
        self.launcher.restyle();
        if self.widget.exists() {
            self.widget.restyle();
        }
        self.settings_ui.restyle();
        self.tray.update_icon();
    }

    pub fn relayout(&self, host: Host) {
        match host {
            Host::Launcher => self.launcher.relayout(),
            Host::Widget => self.widget.relayout(),
        }
    }

    pub fn repaint_footer(&self, host: Host) {
        match host {
            Host::Launcher => self.launcher.repaint_footer(),
            Host::Widget => {}
        }
    }

    pub fn escape(&self, host: Host) {
        match host {
            Host::Launcher => self.launcher.hide(true),
            Host::Widget => self.widget.escape(),
        }
    }

    /// Hides the surface after an action.
    pub fn dismiss(&self, host: Host, restore_focus: bool) {
        match host {
            Host::Launcher => self.launcher.hide(restore_focus),
            Host::Widget => self.widget.dismiss(restore_focus),
        }
        // Persist history soon, batching several opens into one write.
        // SAFETY: timer on our own window.
        unsafe { SetTimer(self.main, TIMER_FLUSH, 2000, None) };
    }

    pub fn exec(&self, e: Exec) {
        shell::execute(e, self.errors.clone(), SendHwnd::new(self.main), WM_APP_ERROR);
    }

    pub fn copy(&self, text: &str) {
        shell::copy_text(self.main, text);
    }

    /// Runs a Seek command.
    pub fn command(&self, c: Command) {
        match c {
            Command::Settings => self.settings_ui.open(None),
            Command::Rebuild => self.engine.rebuild(),
            Command::Pause | Command::Resume => {
                let mut s = (*self.settings()).clone();
                s.index_paused = c == Command::Pause;
                self.apply_settings(s);
            }
            Command::ClearHistory => {
                if crate::settings_ui::confirm(std::ptr::null_mut(), tr(M::ClearHistoryConfirm)) {
                    self.engine.clear_history();
                    self.notify(tr(M::HistoryCleared));
                }
            }
            Command::Quit => self.quit(),
            Command::ToggleWidget => self.toggle_widget(),
        }
    }

    pub fn toggle_widget(&self) {
        let mut s = (*self.settings()).clone();
        s.mode = match s.mode {
            Mode::Launcher => Mode::Both,
            Mode::Both => Mode::Launcher,
            Mode::Widget => Mode::Both,
        };
        self.apply_settings(s);
    }

    pub fn quit(&self) {
        if self.quitting.replace(true) {
            return;
        }
        // SAFETY: destroying our own window ends the message loop.
        unsafe { DestroyWindow(self.main) };
    }

    /// Shows a short message: a tray notification if the icon is shown,
    /// otherwise the launcher footer (if open) or nothing.
    pub fn notify(&self, text: &str) {
        if self.launcher.is_visible() {
            self.launcher.view.flash(text);
        } else if self.tray.is_shown() {
            self.tray.balloon(tr(M::AppName), text, false);
        }
    }

    fn report_error(&self, text: &str) {
        util::log("open failed");
        if self.tray.is_shown() {
            self.tray.balloon(tr(M::AppName), text, true);
        } else {
            let (t, c) = (w(text), w(tr(M::AppName)));
            // SAFETY: modal message box with valid strings.
            unsafe { MessageBoxW(std::ptr::null_mut(), t.as_ptr(), c.as_ptr(), MB_OK | MB_ICONWARNING | MB_SETFOREGROUND) };
        }
    }

    /// Status line for the launcher footer.
    pub fn footer_status(&self) -> Option<String> {
        let st = self.engine.status();
        let s = self.settings();
        if !s.provider_files {
            return None;
        }
        match st.phase {
            Phase::Building => Some(fmt(M::IndexingProgress, &[&util::group(st.scanned.max(st.entries))])),
            Phase::Paused => Some(tr(M::IndexingPaused).to_string()),
            Phase::NoRoots => Some(tr(M::IndexEmptyHint).to_string()),
            _ => None,
        }
    }

    // ── global shortcut ──────────────────────────────────────────────

    /// (Re)registers the launcher shortcut. If the default Alt+Space is
    /// taken, falls back to Ctrl+Alt+Space and says so.
    pub fn register_hotkey(&self, s: &Settings) {
        crate::system::unregister_hotkey(self.main, HOTKEY_ID);
        let mut st = HotkeyState::default();
        if s.launcher_enabled() {
            match s.hotkey() {
                None => st.problem = Some(fmt(M::HotkeyInvalid, &[&s.hotkey])),
                Some(hk) => match crate::system::register_hotkey(self.main, HOTKEY_ID, &hk) {
                    Ok(()) => st.active = Some(hk.to_string()),
                    Err(code) => {
                        util::log(&format!("hotkey {hk} failed: {code}"));
                        let fallback = seek_core::hotkey::Hotkey::parse("Ctrl+Alt+Space");
                        let is_default = s.hotkey == Settings::default().hotkey;
                        match fallback {
                            Some(fb) if is_default && crate::system::register_hotkey(self.main, HOTKEY_ID, &fb).is_ok() => {
                                st.active = Some(fb.to_string());
                                st.problem = Some(fmt(M::HotkeyFallback, &[&hk.to_string(), &fb.to_string()]));
                            }
                            _ => st.problem = Some(fmt(M::HotkeyInUse, &[&hk.to_string()])),
                        }
                    }
                },
            }
        }
        let problem = st.problem.clone();
        *self.hotkey.borrow_mut() = st;
        self.tray.update_tip();
        if let Some(p) = problem {
            if self.tray.is_shown() {
                self.tray.balloon(tr(M::AppName), &p, true);
            } else {
                util::log("hotkey problem reported in settings");
            }
        }
    }

    fn on_hotkey(&self) {
        let s = self.settings();
        if crate::util::tracing() {
            self.trace_hotkey.set(util::now_us());
        }
        if s.ignore_hotkey_fullscreen && !self.launcher.is_visible() && crate::system::fullscreen_active() {
            return;
        }
        if s.launcher_enabled() {
            self.launcher.toggle();
            if self.launcher.is_visible() {
                self.start_status_timer();
            }
        }
        if crate::util::tracing() && self.trace_hotkey.get() != 0 && self.launcher.is_visible() {
            let t = util::now_us() - self.trace_hotkey.get();
            util::log(&format!("trace: hotkey->launcher painted {t} us"));
            self.trace_hotkey.set(0);
        }
    }

    pub fn trace_keystroke(&self, t: u64) {
        self.trace_key.set(t);
    }

    pub fn trace_activation(&self) {}

    fn trace_results(&self) {
        let t0 = self.trace_key.replace(0);
        if t0 != 0 {
            util::log(&format!("trace: keystroke->results painted {} us", util::now_us() - t0));
        }
    }

    fn start_status_timer(&self) {
        if self.engine.status().phase == Phase::Building {
            // SAFETY: timer on our own window.
            unsafe { SetTimer(self.main, TIMER_STATUS, 500, None) };
        }
    }

    // ── applications ────────────────────────────────────────────────

    /// Re-reads the installed applications if the list is older than a
    /// minute (on launcher open), on a background thread.
    pub fn maybe_refresh_apps(&self) {
        let now = util::now_us();
        if self.apps_running.get() || (self.apps_at.get() != 0 && now - self.apps_at.get() < 60_000_000) {
            return;
        }
        self.refresh_apps();
    }

    fn refresh_apps(&self) {
        if self.apps_running.replace(true) {
            return;
        }
        self.apps_at.set(util::now_us());
        let out = self.apps_out.clone();
        let hwnd = SendHwnd::new(self.main);
        let spawned = std::thread::Builder::new().name("seek-apps".into()).spawn(move || {
            let _com = crate::com::ComInit::sta();
            let list = crate::apps::enumerate();
            if let Ok(mut g) = out.lock() {
                *g = Some(list);
            }
            hwnd.post(WM_APP_APPS, 0, 0);
        });
        if spawned.is_err() {
            self.apps_running.set(false);
        }
    }

    // ── settings ────────────────────────────────────────────────────

    /// Applies new settings: updates the engine, the UI and Windows
    /// integration, then saves (debounced).
    pub fn apply_settings(&self, new: Settings) {
        let old = self.settings();
        if *old == new {
            return;
        }
        self.engine.set_settings(new.clone());
        if old.language != new.language {
            i18n::set_language(&new.language, Some(&util::exe_dir().join("locales")));
        }
        if old.start_with_windows != new.start_with_windows && !crate::system::set_run_at_login(new.start_with_windows) {
            util::log("could not update the sign-in start entry");
        }
        let look = old.theme != new.theme
            || old.accent != new.accent
            || old.font_scale != new.font_scale
            || old.density != new.density
            || old.language != new.language;
        if look {
            self.restyle();
        } else if old.launcher_width != new.launcher_width || old.max_results != new.max_results || old.launcher_top != new.launcher_top {
            self.launcher.relayout();
        }
        if old.hotkey != new.hotkey || old.mode != new.mode {
            self.register_hotkey(&new);
        }
        // Widget lifecycle.
        if new.widget_enabled() && !self.widget.exists() {
            self.widget.create();
        } else if !new.widget_enabled() && self.widget.exists() {
            self.widget.destroy();
        } else if self.widget.exists() {
            self.widget.apply_settings(&old, &new);
        }
        if new.mode == Mode::Widget && self.launcher.is_visible() {
            self.launcher.hide(true);
        }
        // Tray icon.
        if old.tray_icon != new.tray_icon {
            if new.tray_icon {
                self.tray.add();
            } else {
                self.tray.remove();
            }
        }
        if old.history && !new.history {
            self.engine.clear_history();
        }
        self.pending_save.set(true);
        // SAFETY: timer on our own window.
        unsafe { SetTimer(self.main, TIMER_SAVE, 400, None) };
    }

    /// Writes settings now if they changed.
    pub fn save_now(&self) {
        if !self.pending_save.replace(false) {
            return;
        }
        let text = self.settings().serialize();
        if let Err(e) = seek_core::engine::write_atomic(&self.settings_path, text.as_bytes()) {
            util::log(&format!("saving settings failed: {e}"));
        }
    }

    fn on_status(&self) {
        self.status_posted.store(false, Ordering::Release);
        if self.launcher.is_visible() {
            self.launcher.repaint_footer();
            self.start_status_timer();
        }
        self.settings_ui.refresh_status();
        self.tray.update_tip();
    }

    fn on_remote(&self, r: Remote) {
        match r {
            Remote::Show => {
                let s = self.settings();
                if s.launcher_enabled() {
                    self.launcher.show();
                } else {
                    self.widget.focus();
                }
            }
            Remote::Settings => self.settings_ui.open(None),
            Remote::Quit => self.quit(),
            Remote::ToggleWidget => self.toggle_widget(),
            Remote::Background => {}
        }
    }

    fn shutdown(&self) {
        crate::system::unregister_hotkey(self.main, HOTKEY_ID);
        self.save_now();
        self.tray.remove();
        self.settings_ui.close();
        self.engine.shutdown();
    }
}

/// Main window procedure.
pub unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(a) = try_app() else {
        // SAFETY: default processing during creation.
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    };
    match msg {
        WM_APP_RESULTS => {
            let g = wp as u64;
            let mut shown = a.launcher.view.on_results(g);
            if !shown && let Some(v) = a.widget_view() {
                shown = v.on_results(g);
            }
            if shown && util::tracing() {
                a.trace_results();
            }
            return 0;
        }
        WM_APP_STATUS => {
            a.on_status();
            return 0;
        }
        WM_APP_ICONS => {
            if a.icons.drain() {
                // SAFETY: repaint requests for our own windows.
                unsafe {
                    windows_sys::Win32::Graphics::Gdi::InvalidateRect(a.launcher.view.list.get(), std::ptr::null(), 0);
                    if let Some(v) = a.widget_view() {
                        windows_sys::Win32::Graphics::Gdi::InvalidateRect(v.list.get(), std::ptr::null(), 0);
                    }
                }
            }
            return 0;
        }
        WM_APP_ERROR => {
            let errs: Vec<String> = a.errors.lock().map(|mut g| std::mem::take(&mut *g)).unwrap_or_default();
            if let Some(e) = errs.last() {
                a.report_error(e);
            }
            return 0;
        }
        WM_APP_APPS => {
            a.apps_running.set(false);
            let list = a.apps_out.lock().ok().and_then(|mut g| g.take());
            if let Some(list) = list {
                a.engine.set_apps(list);
                if a.launcher.is_visible() {
                    a.launcher.view.refresh();
                }
            }
            return 0;
        }
        WM_APP_TRAY => {
            a.tray.on_message(wp, lp);
            return 0;
        }
        WM_HOTKEY => {
            if wp as i32 == HOTKEY_ID {
                a.on_hotkey();
            }
            return 0;
        }
        WM_TIMER => {
            match wp {
                TIMER_FLUSH => {
                    // SAFETY: one-shot timer.
                    unsafe { KillTimer(hwnd, TIMER_FLUSH) };
                    a.engine.flush();
                }
                TIMER_STATUS => {
                    if !a.launcher.is_visible() || a.engine.status().phase != Phase::Building {
                        // SAFETY: stop our own timer.
                        unsafe { KillTimer(hwnd, TIMER_STATUS) };
                    }
                    if a.launcher.is_visible() {
                        a.launcher.repaint_footer();
                    }
                }
                TIMER_SAVE => {
                    // SAFETY: one-shot timer.
                    unsafe { KillTimer(hwnd, TIMER_SAVE) };
                    a.save_now();
                }
                TIMER_APPS => {
                    // SAFETY: one-shot timer.
                    unsafe { KillTimer(hwnd, TIMER_APPS) };
                    a.refresh_apps();
                }
                _ => {}
            }
            return 0;
        }
        WM_COPYDATA => {
            // SAFETY: lParam is a COPYDATASTRUCT valid for this message.
            let cds = unsafe { &*(lp as *const COPYDATASTRUCT) };
            if cds.dwData == COPYDATA_TAG && !cds.lpData.is_null() && cds.cbData <= 64 && cds.cbData % 2 == 0 {
                // SAFETY: length validated above.
                let units = unsafe { std::slice::from_raw_parts(cds.lpData as *const u16, cds.cbData as usize / 2) };
                if let Some(r) = Remote::parse(&String::from_utf16_lossy(units)) {
                    a.on_remote(r);
                    return 1;
                }
            }
            return 0;
        }
        WM_SETTINGCHANGE => {
            // SAFETY: for WM_SETTINGCHANGE a non-zero lParam is a NUL-terminated string.
            let what = if lp == 0 { String::new() } else { unsafe { util::from_wide_ptr(lp as *const u16) } };
            if what == "ImmersiveColorSet" || what.is_empty() || what == "WindowsThemeElement" {
                a.restyle();
            }
            if what == "intl" || what.is_empty() {
                a.engine.set_tz_offset(tz_offset_secs());
            }
            return 0;
        }
        WM_SYSCOLORCHANGE | WM_THEMECHANGED => {
            a.restyle();
            return 0;
        }
        WM_TIMECHANGE => {
            a.engine.set_tz_offset(tz_offset_secs());
            return 0;
        }
        WM_DISPLAYCHANGE => {
            if a.widget.exists() {
                a.widget.validate_position();
            }
            return 0;
        }
        WM_POWERBROADCAST => {
            if wp as u32 == PBT_APMRESUMEAUTOMATIC {
                // Displays may have changed while asleep, and drives may
                // have been connected.
                if a.widget.exists() {
                    a.widget.validate_position();
                }
                a.engine.recheck_roots();
            }
            return 1;
        }
        WM_DEVICECHANGE => {
            // A volume arrived (USB drive, mapped network drive, mounted
            // image): indexed folders that were missing may be back. The
            // re-check only looks at folders reported missing, so lParam is
            // not inspected.
            if wp as u32 == DBT_DEVICEARRIVAL {
                a.engine.recheck_roots();
            }
            return 1;
        }
        WM_QUERYENDSESSION => {
            a.engine.flush();
            a.save_now();
            return 1;
        }
        WM_ENDSESSION => {
            // Sign-out, shutdown, or an installer asking running apps to
            // close: save and exit.
            if wp != 0 {
                a.quit();
            }
            return 0;
        }
        WM_DESTROY => {
            a.shutdown();
            // SAFETY: ends the message loop.
            unsafe { PostQuitMessage(0) };
            return 0;
        }
        _ => {
            if msg == a.taskbar_created && a.taskbar_created != 0 {
                a.tray.readd();
                return 0;
            }
        }
    }
    // SAFETY: default processing.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}
