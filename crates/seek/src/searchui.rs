//! The search view shared by the launcher and the desktop widget: a real
//! EDIT control (IME, clipboard, screen readers) and an owner-drawn LISTBOX
//! whose items carry accessible names. Keyboard focus always stays in the
//! edit box; arrow keys move the list selection.

use std::cell::{Cell, RefCell};

use seek_core::art::Symbol;
use seek_core::engine::ResultSet;
use seek_core::i18n::{M, fmt, tr};
use seek_core::results::{Action, IconKey, Item, ItemKind};
use seek_core::settings::Density;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{DT_END_ELLIPSIS, InvalidateRect, ScreenToClient};
use windows_sys::Win32::UI::Controls::{DRAWITEMSTRUCT, EM_GETSEL, EM_LIMITTEXT, EM_REPLACESEL, EM_SETSEL, ODS_SELECTED, WM_MOUSELEAVE};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::app::{Host, app};
use crate::gfx::{Canvas, Font, Text, display_face, draw_marked, ui_face};
use crate::icons::glyph_for;
use crate::shell::Exec;
use crate::util::{loword, lparam_xy, px, w};

pub const ID_EDIT: i32 = 100;
pub const ID_LIST: i32 = 101;
const TIMER_ANNOUNCE: usize = 7;

/// Secondary actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Open,
    RunAs,
    Reveal,
    CopyPath,
    CopyName,
    CopyValue,
    Properties,
    Pin,
    Unpin,
    Forget,
    SearchIn,
    OpenBrowser,
    Run,
}

impl Act {
    pub fn label(self) -> &'static str {
        tr(match self {
            Act::Open => M::ActOpen,
            Act::RunAs => M::ActRunAsAdmin,
            Act::Reveal => M::ActOpenFolder,
            Act::CopyPath => M::ActCopyPath,
            Act::CopyName => M::ActCopyName,
            Act::CopyValue => M::ActCopyValue,
            Act::Properties => M::ActProperties,
            Act::Pin => M::ActPin,
            Act::Unpin => M::ActUnpin,
            Act::Forget => M::ActForget,
            Act::SearchIn => M::ActSearchInFolder,
            Act::OpenBrowser => M::ActOpenInBrowser,
            Act::Run => M::ActRun,
        })
    }

    /// Keyboard shortcut shown next to the action.
    pub fn keys(self) -> &'static str {
        match self {
            Act::Open | Act::Run | Act::OpenBrowser => "Enter",
            Act::CopyValue => "Enter",
            Act::Reveal => "Ctrl+Enter",
            Act::RunAs => "Ctrl+Shift+Enter",
            Act::Properties => "Alt+Enter",
            Act::CopyPath => "Ctrl+C",
            Act::CopyName => "Ctrl+Shift+C",
            Act::Pin | Act::Unpin => "Ctrl+P",
            Act::Forget => "Ctrl+Delete",
            Act::SearchIn => "Ctrl+F",
        }
    }
}

fn is_exe_like(p: &str) -> bool {
    let l = p.to_ascii_lowercase();
    [".exe", ".lnk", ".bat", ".cmd", ".msc", ".com"].iter().any(|e| l.ends_with(e))
}

/// Actions available for an item, primary first.
pub fn actions_for(it: &Item) -> Vec<Act> {
    let mut v = Vec::new();
    match (&it.kind, &it.action) {
        (ItemKind::File, Action::Open(p)) => {
            v.push(Act::Open);
            if is_exe_like(p) {
                v.push(Act::RunAs);
            }
            v.extend([Act::Reveal, Act::CopyPath, Act::CopyName, Act::Properties]);
        }
        (ItemKind::Folder, Action::Open(_)) => v.extend([Act::Open, Act::SearchIn, Act::Reveal, Act::CopyPath, Act::CopyName, Act::Properties]),
        (ItemKind::App, Action::Launch { path, .. }) => {
            v.push(Act::Open);
            if path.as_deref().is_none_or(is_exe_like) {
                v.push(Act::RunAs);
            }
            if path.is_some() {
                v.extend([Act::Reveal, Act::CopyPath]);
            }
            v.push(Act::CopyName);
        }
        (ItemKind::Setting, _) => v.push(Act::Open),
        (ItemKind::Web, _) => v.extend([Act::OpenBrowser, Act::CopyPath]),
        (ItemKind::Calc, _) => v.push(Act::CopyValue),
        (ItemKind::Command, _) => v.push(Act::Run),
        _ => {}
    }
    if matches!(it.kind, ItemKind::File | ItemKind::Folder | ItemKind::App | ItemKind::Setting) {
        v.push(if it.pinned { Act::Unpin } else { Act::Pin });
        v.push(Act::Forget);
    }
    v
}

pub struct Fonts {
    pub query: Font,
    pub title: Font,
    pub title_b: Font,
    pub sub: Font,
    pub small: Font,
    pub small_b: Font,
}

impl Fonts {
    /// Fonts for the search views at `dpi`, with the query in `query_dip`.
    pub fn new(dpi: u32, query_dip: f32) -> Fonts {
        let s = app().settings();
        let k = s.font_scale.clamp(80, 160) as f32 / 100.0;
        let face = ui_face();
        let f = |dip: f32, wt: i32| Font::new(face, px(dip * k, dpi), wt);
        Fonts {
            query: Font::new(display_face(), px(query_dip * k, dpi), 400),
            title: f(14.0, 400),
            title_b: f(14.0, 600),
            sub: f(12.0, 400),
            small: f(12.0, 400),
            small_b: f(12.0, 600),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Metrics {
    pub dpi: u32,
    pub row_h: i32,
    pub icon: i32,
    pub inset: i32,
    pub two_line: bool,
}

/// Which host a view belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewKind {
    Launcher,
    Widget,
}

pub struct View {
    pub kind: ViewKind,
    pub edit: Cell<HWND>,
    pub list: Cell<HWND>,
    pub items: RefCell<Vec<Item>>,
    pub pending: Cell<u64>,
    pub query: RefCell<String>,
    /// Actions mode: the item and its actions.
    pub actions: RefCell<Option<(Item, Vec<Act>)>>,
    pub hover: Cell<i32>,
    pub note: RefCell<Option<String>>,
    pub status: RefCell<Option<String>>,
    pub metrics: Cell<Metrics>,
    pub fonts: RefCell<Option<Fonts>>,
    row_canvas: RefCell<Option<Canvas>>,
    tracking: Cell<bool>,
    press: Cell<i32>,
}

impl View {
    pub fn new(kind: ViewKind) -> View {
        View {
            kind,
            edit: Cell::new(std::ptr::null_mut()),
            list: Cell::new(std::ptr::null_mut()),
            items: RefCell::new(Vec::new()),
            pending: Cell::new(0),
            query: RefCell::new(String::new()),
            actions: RefCell::new(None),
            hover: Cell::new(-1),
            note: RefCell::new(None),
            status: RefCell::new(None),
            metrics: Cell::new(Metrics::default()),
            fonts: RefCell::new(None),
            row_canvas: RefCell::new(None),
            tracking: Cell::new(false),
            press: Cell::new(-1),
        }
    }

    fn host(&self) -> Host {
        match self.kind {
            ViewKind::Launcher => Host::Launcher,
            ViewKind::Widget => Host::Widget,
        }
    }

    /// Creates the edit box in `edit_parent` and the list in `list_parent`.
    pub fn create(&self, edit_parent: HWND, list_parent: HWND) {
        let (ec, lc) = (w("EDIT"), w("LISTBOX"));
        // SAFETY: standard child-window creation; subclass data identifies
        // the view.
        unsafe {
            let hinst = crate::app::hinstance();
            let edit = CreateWindowExW(
                0,
                ec.as_ptr(),
                std::ptr::null(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | ES_AUTOHSCROLL as u32,
                0,
                0,
                10,
                10,
                edit_parent,
                ID_EDIT as usize as HMENU,
                hinst,
                std::ptr::null(),
            );
            let list = CreateWindowExW(
                0,
                lc.as_ptr(),
                std::ptr::null(),
                WS_CHILD | (LBS_OWNERDRAWFIXED | LBS_HASSTRINGS | LBS_NOTIFY | LBS_NOINTEGRALHEIGHT) as u32,
                0,
                0,
                10,
                10,
                list_parent,
                ID_LIST as usize as HMENU,
                hinst,
                std::ptr::null(),
            );
            self.edit.set(edit);
            self.list.set(list);
            let tag = self.kind as usize;
            SetWindowSubclass(edit, Some(edit_proc), 1, tag);
            SetWindowSubclass(list, Some(list_proc), 2, tag);
            SendMessageW(edit, EM_LIMITTEXT, 1024, 0);
        }
        // Screen readers: name the search box and the results list.
        crate::com::set_accessible_name(self.edit.get(), tr(M::A11ySearchBox));
        crate::com::set_accessible_name(self.list.get(), tr(M::A11yResultsList));
    }

    /// Recreates fonts and metrics for `dpi`.
    pub fn update_metrics(&self, dpi: u32, query_dip: f32) {
        let s = app().settings();
        let k = s.font_scale.clamp(80, 160) as f32 / 100.0;
        let compact = s.density == Density::Compact;
        let fonts = Fonts::new(dpi, query_dip);
        let row_dip = if compact { 36.0 } else { 48.0 };
        let m =
            Metrics { dpi, row_h: px(row_dip * k.max(1.0), dpi), icon: px(if compact { 20.0 } else { 32.0 }, dpi), inset: px(6.0, dpi), two_line: !compact };
        // SAFETY: valid windows and fonts; WM_SETFONT does not take ownership.
        unsafe {
            SendMessageW(self.edit.get(), WM_SETFONT, fonts.query.h as WPARAM, 1);
            SendMessageW(self.list.get(), LB_SETITEMHEIGHT, 0, m.row_h as LPARAM);
        }
        self.metrics.set(m);
        *self.fonts.borrow_mut() = Some(fonts);
        *self.row_canvas.borrow_mut() = None;
    }

    pub fn row_h(&self) -> i32 {
        self.metrics.get().row_h
    }

    /// Number of rows in the list (results or actions).
    pub fn count(&self) -> usize {
        match &*self.actions.borrow() {
            Some((_, a)) => a.len(),
            None => self.items.borrow().len(),
        }
    }

    pub fn visible_rows(&self) -> usize {
        self.count().min(app().settings().max_results.clamp(3, 16) as usize)
    }

    /// Current edit text.
    pub fn text(&self) -> String {
        let h = self.edit.get();
        // SAFETY: buffer sized from WM_GETTEXTLENGTH.
        unsafe {
            let n = SendMessageW(h, WM_GETTEXTLENGTH, 0, 0).max(0) as usize;
            let mut b = vec![0u16; n + 1];
            let got = SendMessageW(h, WM_GETTEXT, b.len(), b.as_mut_ptr() as LPARAM).max(0) as usize;
            String::from_utf16_lossy(&b[..got.min(n)])
        }
    }

    /// Replaces the edit text (fires EN_CHANGE → a new search).
    pub fn set_text(&self, s: &str, select_all: bool) {
        let b = w(s);
        // SAFETY: valid window and string.
        unsafe {
            SetWindowTextW(self.edit.get(), b.as_ptr());
            if select_all {
                SendMessageW(self.edit.get(), EM_SETSEL, 0, -1);
            } else {
                let n = s.encode_utf16().count();
                SendMessageW(self.edit.get(), EM_SETSEL, n, n as LPARAM);
            }
        }
    }

    /// Starts a search for the current text.
    pub fn on_change(&self) {
        let t = self.text();
        *self.query.borrow_mut() = t.clone();
        *self.actions.borrow_mut() = None;
        *self.note.borrow_mut() = None;
        if crate::util::tracing() {
            app().trace_keystroke(crate::util::now_us());
        }
        let g = app().engine().search(&t);
        self.pending.set(g);
    }

    /// Re-runs the current search (after pins or history change).
    pub fn refresh(&self) {
        let t = self.query.borrow().clone();
        let g = app().engine().search(&t);
        self.pending.set(g);
    }

    /// Takes results for `generation` if they belong to this view.
    pub fn on_results(&self, generation: u64) -> bool {
        if generation != self.pending.get() {
            return false;
        }
        let Some(rs) = app().engine().take_results(generation) else { return false };
        self.apply(rs);
        true
    }

    fn apply(&self, rs: ResultSet) {
        if crate::util::tracing() {
            crate::util::log(&format!("trace: results composed in {} us", rs.micros));
        }
        let mut items = rs.items;
        if items.is_empty() && !rs.query.trim().is_empty() {
            items.push(Item::new(
                ItemKind::Info,
                tr(M::NoResults),
                tr(M::NoResultsHint),
                "info:none".into(),
                Action::None,
                IconKey::Glyph(seek_core::results::Glyph::Info),
                0,
            ));
        }
        *self.status.borrow_mut() = rs.note;
        *self.items.borrow_mut() = items;
        *self.actions.borrow_mut() = None;
        self.reload_list(0);
        self.schedule_announce();
    }

    /// Fills the LISTBOX with the accessible names of the rows.
    pub fn reload_list(&self, select: usize) {
        let names: Vec<String> = match &*self.actions.borrow() {
            Some((_, acts)) => acts.iter().map(|a| format!("{}, {}", a.label(), a.keys())).collect(),
            None => self.items.borrow().iter().map(accessible_name).collect(),
        };
        let list = self.list.get();
        // SAFETY: valid list window; strings outlive each call.
        unsafe {
            SendMessageW(list, WM_SETREDRAW, 0, 0);
            SendMessageW(list, LB_RESETCONTENT, 0, 0);
            for n in &names {
                let b = w(n);
                SendMessageW(list, LB_ADDSTRING, 0, b.as_ptr() as LPARAM);
            }
            if !names.is_empty() {
                SendMessageW(list, LB_SETCURSEL, select.min(names.len() - 1), 0);
            }
            SendMessageW(list, WM_SETREDRAW, 1, 0);
        }
        self.hover.set(-1);
        app().relayout(self.host());
        // SAFETY: repaint request.
        unsafe { InvalidateRect(list, std::ptr::null(), 0) };
    }

    pub fn selected(&self) -> Option<usize> {
        // SAFETY: valid window.
        let i = unsafe { SendMessageW(self.list.get(), LB_GETCURSEL, 0, 0) };
        (i >= 0 && (i as usize) < self.count()).then_some(i as usize)
    }

    pub fn select(&self, i: usize, announce: bool) {
        let n = self.count();
        if n == 0 {
            return;
        }
        let i = i.min(n - 1);
        // SAFETY: valid window.
        unsafe { SendMessageW(self.list.get(), LB_SETCURSEL, i, 0) };
        app().repaint_footer(self.host());
        if announce {
            self.announce_selection();
        }
    }

    fn move_sel(&self, delta: i32) {
        let n = self.count() as i32;
        if n == 0 {
            return;
        }
        let cur = self.selected().map_or(-1, |s| s as i32);
        let next = if cur < 0 { 0 } else { (cur + delta).rem_euclid(n) };
        // Wrap only at single steps; page jumps clamp.
        let next = if delta.abs() > 1 { (cur + delta).clamp(0, n - 1) } else { next };
        self.select(next as usize, true);
    }

    fn schedule_announce(&self) {
        // SAFETY: timer on our own window.
        unsafe { SetTimer(self.edit.get(), TIMER_ANNOUNCE, 350, None) };
    }

    fn announce_results(&self) {
        let items = self.items.borrow();
        let text = if items.is_empty() || (items.len() == 1 && items[0].kind == ItemKind::Info) {
            tr(M::A11yNoResults).to_string()
        } else {
            let first = &items[0];
            format!(
                "{}. {}",
                fmt(M::A11yResultCount, &[&items.len().to_string()]),
                fmt(M::A11yResult, &[&first.title, kind_label(first), "1", &items.len().to_string()])
            )
        };
        drop(items);
        crate::system::announce(self.edit.get(), &text);
    }

    fn announce_selection(&self) {
        let Some(i) = self.selected() else { return };
        let n = self.count().to_string();
        let text = match &*self.actions.borrow() {
            Some((_, acts)) => fmt(M::A11yAction, &[acts[i].label(), &(i + 1).to_string(), &n]),
            None => {
                let items = self.items.borrow();
                let it = &items[i];
                let mut t = fmt(M::A11yResult, &[&it.title, kind_label(it), &(i + 1).to_string(), &n]);
                if !it.subtitle.is_empty() && matches!(it.kind, ItemKind::File | ItemKind::Folder) {
                    t.push_str(", ");
                    t.push_str(&it.subtitle);
                }
                t
            }
        };
        crate::system::announce(self.edit.get(), &text);
    }

    /// The selected item (results mode).
    pub fn selected_item(&self) -> Option<Item> {
        let i = self.selected()?;
        if let Some((it, _)) = &*self.actions.borrow() {
            return Some(it.clone());
        }
        self.items.borrow().get(i).cloned()
    }

    /// Switches the list to the actions of the selected item.
    pub fn show_actions(&self) {
        if self.actions.borrow().is_some() {
            return;
        }
        let Some(it) = self.selected_item() else { return };
        let acts = actions_for(&it);
        if acts.is_empty() {
            return;
        }
        *self.note.borrow_mut() = Some(fmt(M::ActionsFor, &[&it.title]));
        *self.actions.borrow_mut() = Some((it, acts));
        self.reload_list(0);
        self.announce_selection();
    }

    /// Leaves actions mode. Returns false if not in actions mode.
    pub fn hide_actions(&self) -> bool {
        if self.actions.borrow_mut().take().is_none() {
            return false;
        }
        *self.note.borrow_mut() = None;
        self.reload_list(0);
        self.announce_selection();
        true
    }

    /// Handles a key in the edit box. Returns true if consumed.
    pub fn key_down(&self, vk: u16) -> bool {
        // SAFETY: GetKeyState has no preconditions.
        let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k as i32) } < 0;
        let (ctrl, shift, alt) = (down(VK_CONTROL), down(VK_SHIFT), down(VK_MENU));
        let in_actions = self.actions.borrow().is_some();
        match vk {
            VK_DOWN => self.move_sel(1),
            VK_UP => self.move_sel(-1),
            VK_NEXT => self.move_sel(self.visible_rows().max(1) as i32),
            VK_PRIOR => self.move_sel(-(self.visible_rows().max(1) as i32)),
            VK_HOME if ctrl => self.select(0, true),
            VK_END if ctrl => self.select(self.count().saturating_sub(1), true),
            VK_TAB => {
                if shift || in_actions {
                    self.hide_actions();
                } else {
                    self.show_actions();
                }
            }
            VK_ESCAPE => {
                if !self.hide_actions() {
                    app().escape(self.host());
                }
            }
            VK_LEFT if in_actions => {
                self.hide_actions();
            }
            VK_RETURN => {
                let i = self.selected();
                if in_actions {
                    self.run_action_row(i);
                } else if ctrl && shift {
                    self.perform(i, Act::RunAs);
                } else if ctrl {
                    self.perform(i, Act::Reveal);
                } else if alt {
                    self.perform(i, Act::Properties);
                } else {
                    self.primary(i);
                }
            }
            0x43 /* C */ if ctrl => {
                // Copy the selected result only when the edit has no selection.
                let mut a = 0u32;
                let mut b = 0u32;
                // SAFETY: out parameters for the selection range.
                unsafe { SendMessageW(self.edit.get(), EM_GETSEL, &mut a as *mut u32 as WPARAM, &mut b as *mut u32 as LPARAM) };
                if a != b {
                    return false;
                }
                let it = self.selected_item();
                if it.as_ref().is_some_and(|i| i.kind == ItemKind::Calc) {
                    self.perform(self.selected(), Act::CopyValue);
                } else if shift {
                    self.perform(self.selected(), Act::CopyName);
                } else {
                    self.perform(self.selected(), Act::CopyPath);
                }
            }
            0x50 /* P */ if ctrl => {
                let it = self.selected_item();
                if let Some(it) = it {
                    self.perform(self.selected(), if it.pinned { Act::Unpin } else { Act::Pin });
                }
            }
            0x46 /* F */ if ctrl => self.perform(self.selected(), Act::SearchIn),
            VK_DELETE if ctrl => self.perform(self.selected(), Act::Forget),
            k @ 0x31..=0x39 if alt => {
                let i = (k - 0x31) as usize;
                if i < self.count() && !in_actions {
                    self.select(i, false);
                    self.primary(Some(i));
                }
            }
            _ => return false,
        }
        true
    }

    fn run_action_row(&self, i: Option<usize>) {
        let (Some(i), Some((_, acts))) = (i, self.actions.borrow().clone()) else { return };
        if let Some(&a) = acts.get(i) {
            self.perform_on_actions_item(a);
        }
    }

    fn perform_on_actions_item(&self, a: Act) {
        let Some(it) = self.actions.borrow().as_ref().map(|(it, _)| it.clone()) else { return };
        self.do_act(&it, a);
    }

    /// Runs the default action of row `i`.
    pub fn primary(&self, i: Option<usize>) {
        let Some(it) = i.and_then(|i| self.items.borrow().get(i).cloned()) else { return };
        let a = match &it.action {
            Action::Open(_) | Action::Launch { .. } => Act::Open,
            Action::Run { target, .. } if target.starts_with("http") => Act::OpenBrowser,
            Action::Run { .. } => Act::Open,
            Action::Copy(_) => Act::CopyValue,
            Action::Command(_) => Act::Run,
            Action::None => return,
        };
        self.do_act(&it, a);
    }

    /// Runs action `a` on row `i` (results mode) or the actions item.
    pub fn perform(&self, i: Option<usize>, a: Act) {
        let it = if let Some((it, _)) = &*self.actions.borrow() { Some(it.clone()) } else { i.and_then(|i| self.items.borrow().get(i).cloned()) };
        if let Some(it) = it
            && actions_for(&it).contains(&a)
        {
            self.do_act(&it, a);
        }
    }

    fn do_act(&self, it: &Item, a: Act) {
        let app = app();
        let query = self.query.borrow().clone();
        let path = it.path().map(str::to_string);
        let record = || app.engine().record_open(it, &query);
        match a {
            Act::Open | Act::OpenBrowser | Act::Run => match &it.action {
                Action::Open(p) => {
                    record();
                    app.exec(Exec::Open(p.clone()));
                    app.dismiss(self.host(), false);
                }
                Action::Launch { parsing, .. } => {
                    record();
                    app.exec(Exec::Launch(parsing.clone()));
                    app.dismiss(self.host(), false);
                }
                Action::Run { target, args } => {
                    record();
                    app.exec(Exec::Run(target.clone(), args.clone()));
                    app.dismiss(self.host(), false);
                }
                Action::Command(c) => {
                    app.dismiss(self.host(), true);
                    app.command(*c);
                }
                Action::Copy(v) => {
                    app.copy(v);
                    app.dismiss(self.host(), true);
                }
                Action::None => {}
            },
            Act::CopyValue => {
                if let Action::Copy(v) = &it.action {
                    app.copy(v);
                    app.dismiss(self.host(), true);
                }
            }
            Act::RunAs => {
                record();
                let target = match &it.action {
                    Action::Launch { parsing, path } => path.clone().filter(|p| is_exe_like(p)).unwrap_or_else(|| parsing.clone()),
                    Action::Open(p) => p.clone(),
                    _ => return,
                };
                app.exec(Exec::RunAs(target));
                app.dismiss(self.host(), false);
            }
            Act::Reveal => {
                if let Some(p) = path {
                    record();
                    app.exec(Exec::Reveal(p));
                    app.dismiss(self.host(), false);
                }
            }
            Act::Properties => {
                if let Some(p) = path {
                    app.exec(Exec::Properties(p));
                    app.dismiss(self.host(), false);
                }
            }
            Act::CopyPath => {
                let v = match &it.action {
                    Action::Run { target, .. } => Some(target.clone()),
                    _ => path,
                };
                if let Some(v) = v {
                    app.copy(&v);
                    self.flash(tr(M::Copied));
                }
            }
            Act::CopyName => {
                app.copy(&it.title);
                self.flash(tr(M::Copied));
            }
            Act::Pin => {
                app.engine().pin(it);
                self.hide_actions();
                self.refresh();
            }
            Act::Unpin => {
                app.engine().unpin(&it.key);
                self.hide_actions();
                self.refresh();
            }
            Act::Forget => {
                app.engine().forget(&it.key);
                self.hide_actions();
                self.refresh();
            }
            Act::SearchIn => {
                if let Some(p) = path {
                    self.hide_actions();
                    self.set_text(&format!("in:\"{p}\" "), false);
                }
            }
        }
    }

    fn draw_placeholder(&self, hwnd: HWND) {
        let fonts = self.fonts.borrow();
        let Some(f) = fonts.as_ref() else { return };
        let text = if self.kind == ViewKind::Launcher { tr(M::SearchPlaceholder) } else { tr(M::WidgetPlaceholder) };
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: our own control; the DC is released below.
        unsafe {
            SendMessageW(hwnd, windows_sys::Win32::UI::Controls::EM_GETRECT, 0, &mut rc as *mut RECT as LPARAM);
            HideCaret(hwnd);
            let dc = windows_sys::Win32::Graphics::Gdi::GetDC(hwnd);
            windows_sys::Win32::Graphics::Gdi::SetBkMode(dc, windows_sys::Win32::Graphics::Gdi::TRANSPARENT as i32);
            let b: Vec<u16> = text.encode_utf16().collect();
            let t = Text { dc, font: &f.query };
            let n = t.fit(&b, rc.right - rc.left);
            t.draw(&b[..n], rc.left, rc.top, app().palette().hint);
            windows_sys::Win32::Graphics::Gdi::ReleaseDC(hwnd, dc);
            ShowCaret(hwnd);
        }
    }

    /// Shows a short note in the footer.
    pub fn flash(&self, s: &str) {
        *self.note.borrow_mut() = Some(s.to_string());
        app().repaint_footer(self.host());
        crate::system::announce(self.edit.get(), s);
    }

    /// Context menu for row `i` at screen point (x, y).
    pub fn context_menu(&self, i: usize, x: i32, y: i32) {
        if self.actions.borrow().is_some() {
            return;
        }
        let Some(it) = self.items.borrow().get(i).cloned() else { return };
        let acts = actions_for(&it);
        if acts.is_empty() {
            return;
        }
        // SAFETY: menu created and destroyed here; TPM_RETURNCMD avoids
        // WM_COMMAND routing.
        let cmd = unsafe {
            let m = CreatePopupMenu();
            for (k, a) in acts.iter().enumerate() {
                let label = w(&format!("{}\t{}", a.label(), a.keys()));
                AppendMenuW(m, MF_STRING, k + 1, label.as_ptr());
            }
            let owner = GetParent(self.edit.get());
            app().menu_open.set(true);
            app().prepare_menu();
            let c = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, x, y, 0, owner, std::ptr::null());
            app().menu_open.set(false);
            DestroyMenu(m);
            c
        };
        if cmd > 0 && (cmd as usize) <= acts.len() {
            self.do_act(&it, acts[cmd as usize - 1]);
        }
    }

    /// Draws one list row.
    pub fn draw_item(&self, dis: &DRAWITEMSTRUCT) {
        if dis.itemID == u32::MAX {
            return;
        }
        let rc = dis.rcItem;
        let (wd, ht) = (rc.right - rc.left, rc.bottom - rc.top);
        if wd <= 0 || ht <= 0 {
            return;
        }
        let mut slot = self.row_canvas.borrow_mut();
        if slot.as_ref().is_none_or(|c| c.w != wd || c.h != ht) {
            *slot = Canvas::new(wd, ht);
        }
        let Some(cv) = slot.as_mut() else { return };
        let app = app();
        let pal = app.palette();
        let fonts_ref = self.fonts.borrow();
        let Some(fonts) = fonts_ref.as_ref() else { return };
        let m = self.metrics.get();
        let dpi = m.dpi;
        let i = dis.itemID as usize;
        let selected = dis.itemState & ODS_SELECTED != 0;
        let hover = self.hover.get() == i as i32 && !selected;
        cv.fill(0, 0, wd, ht, pal.bg);
        let inset = m.inset as f32;
        let vpad = px(1.5, dpi) as f32;
        let radius = px(8.0, dpi) as f32;
        if selected {
            if pal.high_contrast {
                cv.fill(0, 0, wd, ht, pal.sel_bg);
            } else {
                cv.round_rect(inset, vpad, wd as f32 - 2.0 * inset, ht as f32 - 2.0 * vpad, radius, pal.sel_bg, 1.0);
            }
        } else if hover && !pal.high_contrast {
            cv.round_rect(inset, vpad, wd as f32 - 2.0 * inset, ht as f32 - 2.0 * vpad, radius, pal.hover_bg, 1.0);
        }
        let (text_rgb, sub_rgb) = if selected { (pal.sel_text, pal.sel_subtext) } else { (pal.text, pal.subtext) };
        let dc = cv.dc;
        let tn = Text { dc, font: &fonts.title };
        let ts = Text { dc, font: &fonts.sub };
        let tsm = Text { dc, font: &fonts.small };
        let pad = m.inset + px(12.0, dpi);
        let actions = self.actions.borrow();
        if let Some((_, acts)) = &*actions {
            let Some(a) = acts.get(i) else { return };
            let label: Vec<u16> = a.label().encode_utf16().collect();
            let lh = tn.line_height();
            tn.draw(&label, pad, (ht - lh) / 2, text_rgb);
            draw_keys(cv, &tsm, a.keys(), wd - pad, 0, ht, if selected { pal.accent } else { pal.key_text }, &pal, selected, dpi);
        } else {
            let items = self.items.borrow();
            let Some(it) = items.get(i) else { return };
            // Icon.
            let isz = m.icon;
            let ix = pad;
            let iy = (ht - isz) / 2;
            let img = match &it.icon {
                IconKey::Glyph(seek_core::results::Glyph::Seek) if !pal.high_contrast => app.icons.brand(isz),
                IconKey::Glyph(_) => None,
                k => app.icons.get(k, isz),
            };
            match img {
                Some(img) => cv.blit(ix + (isz - img.w) / 2, iy + (isz - img.h) / 2, img.w, img.h, &img.bgra),
                None => {
                    let g = app.icons.glyph(glyph_for(&it.icon), isz, pal.tile, pal.tile_ink);
                    cv.blit(ix, iy, g.w, g.h, &g.bgra);
                }
            }
            // Right-hand side: the Enter action on the selected row, a pin
            // on pinned rows.
            let mut right = wd - pad;
            if selected && it.kind != ItemKind::Info {
                let label = primary_label(it);
                let ssz = px(14.0, dpi);
                let sym = app.icons.symbol(Symbol::Enter, ssz, pal.accent);
                right -= ssz;
                cv.blit(right, (ht - ssz) / 2, ssz, ssz, &sym.bgra);
                let lb: Vec<u16> = label.encode_utf16().collect();
                let lw = tsm.width(&lb);
                right -= lw + px(6.0, dpi);
                tsm.draw(&lb, right, (ht - tsm.line_height()) / 2, pal.accent);
            } else if it.pinned {
                let ssz = px(14.0, dpi);
                let sym = app.icons.symbol(Symbol::Pin, ssz, pal.hint);
                right -= ssz;
                cv.blit(right, (ht - ssz) / 2, ssz, ssz, &sym.bgra);
            }
            let tx = ix + isz + px(12.0, dpi);
            let tmax = (right - px(16.0, dpi) - tx).max(0);
            let lh = tn.line_height();
            let slh = ts.line_height();
            let title_rgb = if it.kind == ItemKind::Info { sub_rgb } else { text_rgb };
            let is_path = matches!(it.kind, ItemKind::File | ItemKind::Folder);
            let sub = |max: i32| if is_path { crate::places::fit(&it.subtitle, &ts, max) } else { it.subtitle.clone() };
            if m.two_line && !it.subtitle.is_empty() {
                let gap = px(1.0, dpi);
                let ty = (ht - (lh + slh + gap)) / 2;
                draw_marked(dc, &it.title, &it.highlight, tx, ty, tmax, &fonts.title, &fonts.title_b, title_rgb, title_rgb);
                ts.draw_in(&sub(tmax), RECT { left: tx, top: ty + lh + gap, right: tx + tmax, bottom: ty + lh + gap + slh }, sub_rgb, DT_END_ELLIPSIS);
            } else {
                let ty = (ht - lh) / 2;
                let used = draw_marked(dc, &it.title, &it.highlight, tx, ty, tmax, &fonts.title, &fonts.title_b, title_rgb, title_rgb);
                if !it.subtitle.is_empty() {
                    let sx = tx + used + px(10.0, dpi);
                    if sx < tx + tmax {
                        let room = tx + tmax - sx;
                        ts.draw_in(
                            &sub(room),
                            RECT { left: sx, top: (ht - slh) / 2, right: tx + tmax, bottom: (ht - slh) / 2 + slh },
                            sub_rgb,
                            DT_END_ELLIPSIS,
                        );
                    }
                }
            }
        }
        drop(actions);
        // Scroll indicator when not all rows fit.
        let total = self.count();
        let vis = self.visible_rows();
        if total > vis && vis > 0 {
            // SAFETY: valid list window.
            let top = unsafe { SendMessageW(self.list.get(), LB_GETTOPINDEX, 0, 0) }.max(0) as usize;
            let list_h = (vis as i32 * ht) as f32;
            let t0 = top as f32 / total as f32 * list_h;
            let t1 = (top + vis) as f32 / total as f32 * list_h;
            let row_y = ((i as i64 - top as i64) * ht as i64) as f32;
            let tw = px(3.0, dpi) as f32;
            let (a, b) = ((t0 - row_y).max(0.0), (t1 - row_y).min(ht as f32));
            if b > a {
                cv.round_rect(wd as f32 - tw - px(1.0, dpi) as f32, a, tw, b - a, 0.0, pal.field_hover, 1.0);
            }
        }
        cv.present(dis.hDC, rc.left, rc.top);
    }
}

/// Label of the Enter action for a result.
fn primary_label(it: &Item) -> &'static str {
    match &it.action {
        Action::Copy(_) => tr(M::FooterCopyValue),
        Action::Run { target, .. } if target.starts_with("http") => tr(M::FooterSearch),
        Action::Command(_) => tr(M::FooterRun),
        _ => tr(M::FooterOpen),
    }
}

/// Draws a shortcut such as "Ctrl+Enter" as key caps, right-aligned at
/// `right` and vertically centred in the band `y..y + h`. Returns the
/// left edge of the drawn caps.
#[allow(clippy::too_many_arguments)]
pub fn draw_keys(cv: &mut Canvas, t: &Text, keys: &str, right: i32, y: i32, h: i32, ink: u32, pal: &crate::theme::Palette, on_sel: bool, dpi: u32) -> i32 {
    let kp = px(5.0, dpi);
    let kh = t.line_height() + px(3.0, dpi);
    let ky = y + (h - kh) / 2;
    let mut x = right;
    let cap_bg = if on_sel { crate::theme::mix(pal.sel_bg, pal.accent, 0.12) } else { pal.key_bg };
    for k in keys.rsplit('+') {
        let kb: Vec<u16> = k.encode_utf16().collect();
        let kw = (t.width(&kb) + 2 * kp).max(kh);
        x -= kw;
        if pal.high_contrast {
            cv.round_rect_outline(x as f32, ky as f32, kw as f32, kh as f32, px(4.0, dpi) as f32, 1.0, ink, 1.0);
        } else {
            // A hairline edge keeps the cap legible on any surface.
            let edge = crate::theme::mix(cap_bg, pal.text, if pal.dark { 0.10 } else { 0.14 });
            let r = px(4.0, dpi) as f32;
            cv.round_rect(x as f32, ky as f32, kw as f32, kh as f32, r, edge, 1.0);
            cv.round_rect(x as f32 + 1.0, ky as f32 + 1.0, kw as f32 - 2.0, kh as f32 - 2.0, r - 1.0, cap_bg, 1.0);
        }
        t.draw(&kb, x + (kw - t.width(&kb)) / 2, ky + (kh - t.line_height()) / 2, ink);
        x -= px(3.0, dpi);
    }
    x + px(3.0, dpi)
}

/// Localised kind label.
pub fn kind_label(it: &Item) -> &'static str {
    match it.kind {
        ItemKind::App => tr(M::KindApp),
        ItemKind::File => tr(M::KindFile),
        ItemKind::Folder => tr(M::KindFolder),
        ItemKind::Setting => tr(M::KindSetting),
        ItemKind::Calc => tr(M::KindCalc),
        ItemKind::Web => tr(M::KindWeb),
        ItemKind::Command => tr(M::KindCommand),
        ItemKind::Info => "",
    }
}

fn accessible_name(it: &Item) -> String {
    name_with_kind(it, kind_label(it))
}

/// Title, kind and subtitle, in the order a screen reader should say them.
/// A subtitle that only repeats the kind ("Application, Application") is left
/// out.
fn name_with_kind(it: &Item, k: &str) -> String {
    let repeats = !k.is_empty() && it.subtitle.eq_ignore_ascii_case(k);
    match (k.is_empty(), it.subtitle.is_empty() || repeats) {
        (true, true) => it.title.clone(),
        (true, false) => format!("{}, {}", it.title, it.subtitle),
        (false, true) => format!("{}, {k}", it.title),
        (false, false) => format!("{}, {k}, {}", it.title, it.subtitle),
    }
}

fn view_of(tag: usize) -> Option<&'static View> {
    let app = crate::app::try_app()?;
    Some(if tag == ViewKind::Launcher as usize { &app.launcher.view } else { app.widget_view()? })
}

fn delete_prev_word(edit: HWND) {
    let mut a = 0u32;
    let mut b = 0u32;
    // SAFETY: selection out-params; text buffer sized from the length.
    unsafe {
        SendMessageW(edit, EM_GETSEL, &mut a as *mut u32 as WPARAM, &mut b as *mut u32 as LPARAM);
        if a != b {
            let empty = [0u16];
            SendMessageW(edit, EM_REPLACESEL, 1, empty.as_ptr() as LPARAM);
            return;
        }
        let n = SendMessageW(edit, WM_GETTEXTLENGTH, 0, 0).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        SendMessageW(edit, WM_GETTEXT, buf.len(), buf.as_mut_ptr() as LPARAM);
        let mut i = (a as usize).min(n);
        let is_space = |c: u16| c == b' ' as u16 || c == b'\\' as u16 || c == b'/' as u16;
        while i > 0 && is_space(buf[i - 1]) {
            i -= 1;
        }
        while i > 0 && !is_space(buf[i - 1]) {
            i -= 1;
        }
        SendMessageW(edit, EM_SETSEL, i, a as LPARAM);
        let empty = [0u16];
        SendMessageW(edit, EM_REPLACESEL, 1, empty.as_ptr() as LPARAM);
    }
}

unsafe extern "system" fn edit_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, tag: usize) -> LRESULT {
    match msg {
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if let Some(v) = view_of(tag)
                && v.key_down(loword(wp))
            {
                return 0;
            }
        }
        WM_CHAR => {
            // Enter, Esc and Tab are handled on key-down; Ctrl+Backspace
            // (0x7F) deletes the previous word instead of inserting a box.
            match wp {
                0x0D | 0x1B | 0x09 | 0x0A => return 0,
                0x7F => {
                    delete_prev_word(hwnd);
                    return 0;
                }
                _ => {}
            }
        }
        WM_SYSCHAR => {
            // Alt+1..9 quick open: swallow to avoid the system beep.
            if (0x31..=0x39).contains(&wp) {
                return 0;
            }
        }
        WM_PAINT => {
            // Default painting, then the placeholder in the theme's hint
            // colour (the system cue banner is too faint on dark themes).
            // SAFETY: default processing, then drawing on our own control.
            let r = unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
            // SAFETY: plain query on our own control.
            if unsafe { GetWindowTextLengthW(hwnd) } == 0
                && let Some(v) = view_of(tag)
            {
                v.draw_placeholder(hwnd);
            }
            return r;
        }
        WM_TIMER if wp == TIMER_ANNOUNCE => {
            // SAFETY: our own timer.
            unsafe { KillTimer(hwnd, TIMER_ANNOUNCE) };
            if let Some(v) = view_of(tag) {
                v.announce_results();
            }
            return 0;
        }
        _ => {}
    }
    // SAFETY: default processing for the subclassed control.
    let r = unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
    // The edit control also draws outside WM_PAINT (focus, selection,
    // text changes); repaint so the placeholder survives while it is empty.
    let redraws = matches!(msg, WM_SETFOCUS | WM_KILLFOCUS | WM_SETTEXT | WM_ENABLE | WM_SETFONT | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_CHAR | WM_KEYDOWN)
        || msg == EM_SETSEL
        || msg == EM_REPLACESEL;
    // SAFETY: plain query on our own control.
    if redraws && unsafe { GetWindowTextLengthW(hwnd) } == 0 {
        // SAFETY: repaint request on our own control.
        unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
    }
    r
}

unsafe extern "system" fn list_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, tag: usize) -> LRESULT {
    let Some(v) = view_of(tag) else {
        // SAFETY: default processing.
        return unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
    };
    let item_at = |lp: LPARAM| -> i32 {
        // SAFETY: valid window; LB_ITEMFROMPOINT packs the index in LOWORD and
        // an "outside" flag in HIWORD.
        let r = unsafe { SendMessageW(hwnd, LB_ITEMFROMPOINT, 0, lp) } as usize;
        if (r >> 16) & 1 != 0 { -1 } else { (r & 0xFFFF) as i32 }
    };
    match msg {
        WM_ERASEBKGND => return 1,
        WM_MOUSEMOVE => {
            let i = item_at(lp);
            if i != v.hover.get() {
                v.hover.set(i);
                // SAFETY: repaint request.
                unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
            }
            if !v.tracking.get() {
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                // SAFETY: valid struct.
                unsafe { TrackMouseEvent(&mut t) };
                v.tracking.set(true);
            }
            return 0;
        }
        WM_MOUSELEAVE => {
            v.tracking.set(false);
            v.hover.set(-1);
            // SAFETY: repaint request.
            unsafe { InvalidateRect(hwnd, std::ptr::null(), 0) };
            return 0;
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            // Select without taking focus away from the edit box.
            let i = item_at(lp);
            v.press.set(i);
            if i >= 0 {
                v.select(i as usize, false);
            }
            return 0;
        }
        WM_LBUTTONUP => {
            let i = item_at(lp);
            if i >= 0 && i == v.press.get() {
                if v.actions.borrow().is_some() {
                    v.run_action_row(Some(i as usize));
                } else {
                    v.primary(Some(i as usize));
                }
            }
            v.press.set(-1);
            return 0;
        }
        WM_RBUTTONDOWN => {
            let i = item_at(lp);
            if i >= 0 {
                v.select(i as usize, false);
            }
            return 0;
        }
        WM_RBUTTONUP => {
            let i = item_at(lp);
            if i >= 0 {
                let mut pt = POINT { x: 0, y: 0 };
                let (x, y) = lparam_xy(lp);
                pt.x = x;
                pt.y = y;
                // SAFETY: converts client to screen coordinates.
                unsafe { windows_sys::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut pt) };
                v.context_menu(i as usize, pt.x, pt.y);
            }
            return 0;
        }
        WM_CONTEXTMENU => {
            // Keyboard context menu (Shift+F10 / menu key) for the selection.
            if let Some(i) = v.selected() {
                let mut pt = POINT { x: 0, y: (i as i32 + 1) * v.row_h() };
                // SAFETY: converts client to screen coordinates.
                unsafe { windows_sys::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut pt) };
                v.context_menu(i, pt.x + v.row_h(), pt.y);
            }
            return 0;
        }
        WM_SETFOCUS => {
            // Keep keyboard focus in the edit box.
            // SAFETY: valid window.
            unsafe { SetFocus(v.edit.get()) };
            return 0;
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as i16 as i32;
            // SAFETY: valid window.
            unsafe {
                let top = SendMessageW(hwnd, LB_GETTOPINDEX, 0, 0).max(0) as i32;
                let lines = if delta > 0 { -3 } else { 3 };
                let max_top = (v.count() as i32 - v.visible_rows() as i32).max(0);
                SendMessageW(hwnd, LB_SETTOPINDEX, (top + lines).clamp(0, max_top) as usize, 0);
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            return 0;
        }
        _ => {}
    }
    let _ = ScreenToClient;
    // SAFETY: default processing.
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(title: &str, subtitle: &str) -> Item {
        Item::new(ItemKind::App, title, subtitle, "k".into(), Action::Copy(String::new()), IconKey::App(String::new()), 0)
    }

    #[test]
    fn accessible_names_do_not_repeat_the_kind() {
        assert_eq!(name_with_kind(&item("Notepad++", "Application"), "Application"), "Notepad++, Application");
        assert_eq!(name_with_kind(&item("Notepad++", "application"), "Application"), "Notepad++, Application");
        assert_eq!(name_with_kind(&item("a.txt", "C:\\Work"), "File"), "a.txt, File, C:\\Work");
        assert_eq!(name_with_kind(&item("Bluetooth", ""), "Setting"), "Bluetooth, Setting");
        assert_eq!(name_with_kind(&item("2 + 2", "4"), ""), "2 + 2, 4");
        assert_eq!(name_with_kind(&item("Seek", ""), ""), "Seek");
    }
}
