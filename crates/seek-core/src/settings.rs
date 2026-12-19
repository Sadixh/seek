//! Settings model, validation and a strict INI-style file format.
//!
//! The format is line based: `[section]` headers, `key = value` pairs,
//! `#`/`;` comments. List settings repeat the key once per item. Parsing
//! never fails: unknown keys are ignored, invalid values keep the default and
//! produce a warning, and values are bounded in length and count.

use crate::hotkey::Hotkey;
use crate::websearch;

/// Which interfaces are enabled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Launcher,
    Widget,
    Both,
}

/// Colour theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    System,
    Light,
    Dark,
}

/// Accent colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accent {
    /// Seek blue, from the logo (default).
    Seek,
    /// The Windows accent colour.
    System,
    /// A custom colour, 0xRRGGBB.
    Custom(u32),
}

/// Row density.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Density {
    Comfortable,
    Compact,
}

/// Animation preference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Animations {
    System,
    On,
    Off,
}

/// Monitor used when the launcher opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonitorChoice {
    Cursor,
    Focused,
    Primary,
}

/// Desktop widget height preset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WidgetSize {
    Small,
    Medium,
    Large,
}

/// What happens to the launcher when it loses focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryMemory {
    /// Clear the query each time the launcher opens.
    Clear,
    /// Keep the last query, selected, so typing replaces it.
    KeepSelected,
}

/// All user settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    // General
    pub mode: Mode,
    pub start_with_windows: bool,
    pub language: String,
    pub tray_icon: bool,
    pub show_on_startup: bool,
    // Appearance
    pub theme: Theme,
    pub accent: Accent,
    pub font_scale: u32,
    pub density: Density,
    pub launcher_width: u32,
    pub max_results: u32,
    pub animations: Animations,
    // Launcher
    pub hotkey: String,
    pub launcher_monitor: MonitorChoice,
    pub launcher_top: u32,
    pub ignore_hotkey_fullscreen: bool,
    pub query_memory: QueryMemory,
    pub hide_on_focus_loss: bool,
    // Widget
    pub widget_x: i32,
    pub widget_y: i32,
    pub widget_placed: bool,
    pub widget_width: u32,
    pub widget_size: WidgetSize,
    pub widget_opacity: u32,
    pub widget_topmost: bool,
    pub widget_autohide: bool,
    pub widget_locked: bool,
    pub widget_hide_fullscreen: bool,
    // Search
    pub provider_apps: bool,
    pub provider_files: bool,
    pub provider_settings: bool,
    pub provider_calc: bool,
    pub provider_web: bool,
    pub provider_commands: bool,
    pub fuzzy: bool,
    pub history: bool,
    pub web_engine: String,
    pub custom_engine_name: String,
    pub custom_engine_url: String,
    pub web_fallback: bool,
    pub show_hidden_results: bool,
    // Indexing
    pub index_roots: Vec<String>,
    pub exclude_paths: Vec<String>,
    pub exclude_names: Vec<String>,
    pub index_hidden: bool,
    pub index_system: bool,
    pub follow_links: bool,
    pub rescan_on_startup: bool,
    pub index_paused: bool,
    pub content_search: bool,
    pub content_max_kb: u32,
    pub content_exts: Vec<String>,
}

/// Default directory names that are never indexed.
pub const DEFAULT_EXCLUDE_NAMES: &[&str] =
    &["node_modules", ".git", ".svn", ".hg", "__pycache__", "$Recycle.Bin", "System Volume Information", "$WinREAgent", "$SysReset", ".vs"];

/// Default extensions for opt-in content search.
pub const DEFAULT_CONTENT_EXTS: &[&str] = &[
    "txt", "md", "markdown", "log", "csv", "json", "xml", "yaml", "yml", "toml", "ini", "cfg", "conf", "rs", "c", "h", "cpp", "hpp", "cs", "java", "kt", "go",
    "py", "js", "ts", "tsx", "jsx", "html", "css", "scss", "sql", "sh", "ps1", "bat", "cmd", "rb", "php", "swift", "lua", "r", "tex",
];

impl Default for Settings {
    fn default() -> Self {
        Settings {
            mode: Mode::Launcher,
            start_with_windows: true,
            language: "en".into(),
            tray_icon: true,
            show_on_startup: false,
            theme: Theme::System,
            accent: Accent::Seek,
            font_scale: 100,
            density: Density::Comfortable,
            launcher_width: 680,
            max_results: 8,
            animations: Animations::System,
            hotkey: "Alt+Space".into(),
            launcher_monitor: MonitorChoice::Cursor,
            launcher_top: 22,
            ignore_hotkey_fullscreen: true,
            query_memory: QueryMemory::Clear,
            hide_on_focus_loss: true,
            widget_x: 0,
            widget_y: 0,
            widget_placed: false,
            widget_width: 420,
            widget_size: WidgetSize::Medium,
            widget_opacity: 100,
            widget_topmost: false,
            widget_autohide: false,
            widget_locked: false,
            widget_hide_fullscreen: true,
            provider_apps: true,
            provider_files: true,
            provider_settings: true,
            provider_calc: true,
            provider_web: true,
            provider_commands: true,
            fuzzy: true,
            history: true,
            web_engine: "google".into(),
            custom_engine_name: String::new(),
            custom_engine_url: String::new(),
            web_fallback: true,
            show_hidden_results: false,
            index_roots: Vec::new(),
            exclude_paths: Vec::new(),
            exclude_names: DEFAULT_EXCLUDE_NAMES.iter().map(|s| s.to_string()).collect(),
            index_hidden: false,
            index_system: false,
            follow_links: false,
            rescan_on_startup: true,
            index_paused: false,
            content_search: false,
            content_max_kb: 1024,
            content_exts: DEFAULT_CONTENT_EXTS.iter().map(|s| s.to_string()).collect(),
        }
    }
}

const MAX_VALUE: usize = 2048;
const MAX_LIST: usize = 256;

fn enum_str<T: Copy + PartialEq>(v: T, table: &[(&'static str, T)]) -> &'static str {
    table.iter().find(|(_, t)| *t == v).map_or("", |(s, _)| s)
}

const MODES: &[(&str, Mode)] = &[("launcher", Mode::Launcher), ("widget", Mode::Widget), ("both", Mode::Both)];
const THEMES: &[(&str, Theme)] = &[("system", Theme::System), ("light", Theme::Light), ("dark", Theme::Dark)];
const DENSITIES: &[(&str, Density)] = &[("comfortable", Density::Comfortable), ("compact", Density::Compact)];
const ANIMS: &[(&str, Animations)] = &[("system", Animations::System), ("on", Animations::On), ("off", Animations::Off)];
const MONITORS: &[(&str, MonitorChoice)] = &[("cursor", MonitorChoice::Cursor), ("focused", MonitorChoice::Focused), ("primary", MonitorChoice::Primary)];
const WSIZES: &[(&str, WidgetSize)] = &[("small", WidgetSize::Small), ("medium", WidgetSize::Medium), ("large", WidgetSize::Large)];
const QMEM: &[(&str, QueryMemory)] = &[("clear", QueryMemory::Clear), ("keep", QueryMemory::KeepSelected)];

fn is_valid_path(p: &str) -> bool {
    let b = p.as_bytes();
    let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    let unc = p.starts_with("\\\\") && p.len() > 4 && !p.starts_with("\\\\?\\") && !p.starts_with("\\\\.\\");
    (drive || unc) && !p.contains(['*', '?', '"', '<', '>', '|', '\0']) && !p.split('\\').any(|c| c == "..") && p.len() < 32_000
}

/// Normalises a folder path: backslashes, no trailing separator (except a
/// drive root), validated. Returns `None` if invalid.
pub fn normalize_folder(p: &str) -> Option<String> {
    let mut s = p.trim().replace('/', "\\");
    if s.len() == 2 && s.as_bytes()[1] == b':' {
        s.push('\\');
    }
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    if s.len() >= 2 && s.as_bytes()[1] == b':' {
        let first = s[..1].to_ascii_uppercase();
        s.replace_range(..1, &first);
    }
    is_valid_path(&s).then_some(s)
}

impl Settings {
    /// Parsed hotkey, if valid.
    pub fn hotkey(&self) -> Option<Hotkey> {
        Hotkey::parse(&self.hotkey)
    }

    /// The web engine selected in settings.
    pub fn engine(&self) -> websearch::Engine {
        if self.web_engine == "custom" && websearch::validate_template(&self.custom_engine_url) {
            let name = if self.custom_engine_name.trim().is_empty() { "Web" } else { self.custom_engine_name.trim() };
            return websearch::Engine { id: "custom".into(), name: name.into(), template: self.custom_engine_url.clone() };
        }
        websearch::builtin(&self.web_engine).unwrap_or_else(|| websearch::builtin("google").expect("builtin"))
    }

    /// Widget height in logical pixels.
    pub fn widget_height(&self) -> u32 {
        match self.widget_size {
            WidgetSize::Small => 38,
            WidgetSize::Medium => 46,
            WidgetSize::Large => 56,
        }
    }

    /// True if the launcher is enabled.
    pub fn launcher_enabled(&self) -> bool {
        matches!(self.mode, Mode::Launcher | Mode::Both)
    }

    /// True if the desktop widget is enabled.
    pub fn widget_enabled(&self) -> bool {
        matches!(self.mode, Mode::Widget | Mode::Both)
    }

    /// Hash of everything that changes *what* is indexed. A stored index
    /// built with a different hash is rebuilt.
    pub fn index_config_hash(&self) -> u64 {
        let mut s = String::new();
        for r in &self.index_roots {
            s.push_str(&r.to_lowercase());
            s.push('\u{1}');
        }
        s.push('\u{2}');
        for r in &self.exclude_paths {
            s.push_str(&r.to_lowercase());
            s.push('\u{1}');
        }
        s.push('\u{2}');
        for r in &self.exclude_names {
            s.push_str(&r.to_lowercase());
            s.push('\u{1}');
        }
        s.push(if self.index_hidden { 'h' } else { '-' });
        s.push(if self.index_system { 's' } else { '-' });
        s.push(if self.follow_links { 'l' } else { '-' });
        s.push_str(&format!("p{}", crate::protect::VERSION));
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in s.bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h
    }

    /// Serialises to the settings file format.
    pub fn serialize(&self) -> String {
        let mut o = String::with_capacity(4096);
        let b = |v: bool| if v { "true" } else { "false" };
        o.push_str("# Seek settings. Edit with care: invalid values fall back to defaults.\n\n");
        o.push_str("[general]\n");
        o.push_str(&format!("mode = {}\n", enum_str(self.mode, MODES)));
        o.push_str(&format!("start_with_windows = {}\n", b(self.start_with_windows)));
        o.push_str(&format!("language = {}\n", self.language));
        o.push_str(&format!("tray_icon = {}\n", b(self.tray_icon)));
        o.push_str(&format!("show_on_startup = {}\n\n", b(self.show_on_startup)));
        o.push_str("[appearance]\n");
        o.push_str(&format!("theme = {}\n", enum_str(self.theme, THEMES)));
        match self.accent {
            Accent::Seek => o.push_str("accent = seek\n"),
            Accent::System => o.push_str("accent = system\n"),
            Accent::Custom(c) => o.push_str(&format!("accent = #{c:06X}\n")),
        }
        o.push_str(&format!("font_scale = {}\n", self.font_scale));
        o.push_str(&format!("density = {}\n", enum_str(self.density, DENSITIES)));
        o.push_str(&format!("launcher_width = {}\n", self.launcher_width));
        o.push_str(&format!("max_results = {}\n", self.max_results));
        o.push_str(&format!("animations = {}\n\n", enum_str(self.animations, ANIMS)));
        o.push_str("[launcher]\n");
        o.push_str(&format!("hotkey = {}\n", self.hotkey));
        o.push_str(&format!("monitor = {}\n", enum_str(self.launcher_monitor, MONITORS)));
        o.push_str(&format!("top_percent = {}\n", self.launcher_top));
        o.push_str(&format!("ignore_hotkey_in_fullscreen = {}\n", b(self.ignore_hotkey_fullscreen)));
        o.push_str(&format!("query_on_open = {}\n", enum_str(self.query_memory, QMEM)));
        o.push_str(&format!("hide_on_focus_loss = {}\n\n", b(self.hide_on_focus_loss)));
        o.push_str("[widget]\n");
        o.push_str(&format!("placed = {}\n", b(self.widget_placed)));
        o.push_str(&format!("x = {}\n", self.widget_x));
        o.push_str(&format!("y = {}\n", self.widget_y));
        o.push_str(&format!("width = {}\n", self.widget_width));
        o.push_str(&format!("size = {}\n", enum_str(self.widget_size, WSIZES)));
        o.push_str(&format!("opacity = {}\n", self.widget_opacity));
        o.push_str(&format!("always_on_top = {}\n", b(self.widget_topmost)));
        o.push_str(&format!("auto_hide = {}\n", b(self.widget_autohide)));
        o.push_str(&format!("locked = {}\n", b(self.widget_locked)));
        o.push_str(&format!("hide_in_fullscreen = {}\n\n", b(self.widget_hide_fullscreen)));
        o.push_str("[search]\n");
        o.push_str(&format!("apps = {}\n", b(self.provider_apps)));
        o.push_str(&format!("files = {}\n", b(self.provider_files)));
        o.push_str(&format!("settings = {}\n", b(self.provider_settings)));
        o.push_str(&format!("calculator = {}\n", b(self.provider_calc)));
        o.push_str(&format!("web = {}\n", b(self.provider_web)));
        o.push_str(&format!("commands = {}\n", b(self.provider_commands)));
        o.push_str(&format!("fuzzy = {}\n", b(self.fuzzy)));
        o.push_str(&format!("history = {}\n", b(self.history)));
        o.push_str(&format!("web_engine = {}\n", self.web_engine));
        o.push_str(&format!("custom_engine_name = {}\n", self.custom_engine_name));
        o.push_str(&format!("custom_engine_url = {}\n", self.custom_engine_url));
        o.push_str(&format!("web_fallback = {}\n", b(self.web_fallback)));
        o.push_str(&format!("show_hidden_results = {}\n\n", b(self.show_hidden_results)));
        o.push_str("[indexing]\n");
        for r in &self.index_roots {
            o.push_str(&format!("include = {r}\n"));
        }
        for r in &self.exclude_paths {
            o.push_str(&format!("exclude = {r}\n"));
        }
        for r in &self.exclude_names {
            o.push_str(&format!("exclude_name = {r}\n"));
        }
        o.push_str(&format!("index_hidden = {}\n", b(self.index_hidden)));
        o.push_str(&format!("index_system = {}\n", b(self.index_system)));
        o.push_str(&format!("follow_links = {}\n", b(self.follow_links)));
        o.push_str(&format!("rescan_on_startup = {}\n", b(self.rescan_on_startup)));
        o.push_str(&format!("paused = {}\n", b(self.index_paused)));
        o.push_str(&format!("content_search = {}\n", b(self.content_search)));
        o.push_str(&format!("content_max_kb = {}\n", self.content_max_kb));
        o.push_str(&format!("content_extensions = {}\n", self.content_exts.join(",")));
        o
    }

    /// Parses a settings file on top of `defaults`. Returns the settings and
    /// human-readable warnings for every rejected line.
    pub fn parse(text: &str, defaults: &Settings) -> (Settings, Vec<String>) {
        let mut s = defaults.clone();
        let mut warn = Vec::new();
        let mut section = String::new();
        let mut roots: Option<Vec<String>> = None;
        let mut excl: Option<Vec<String>> = None;
        let mut names: Option<Vec<String>> = None;
        let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
        for (ln, line) in text.lines().enumerate().take(10_000) {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section = line[1..line.len() - 1].trim().to_ascii_lowercase();
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                warn.push(format!("line {}: expected key = value", ln + 1));
                continue;
            };
            let key = k.trim().to_ascii_lowercase();
            let v = v.trim();
            if v.len() > MAX_VALUE {
                warn.push(format!("line {}: value too long", ln + 1));
                continue;
            }
            let mut bad = false;
            macro_rules! boolean {
                ($f:expr) => {
                    match v.to_ascii_lowercase().as_str() {
                        "true" | "yes" | "on" | "1" => $f = true,
                        "false" | "no" | "off" | "0" => $f = false,
                        _ => bad = true,
                    }
                };
            }
            macro_rules! num {
                ($f:expr, $lo:expr, $hi:expr) => {
                    match v.parse::<i64>() {
                        Ok(n) if ($lo..=$hi).contains(&n) => $f = n as _,
                        _ => bad = true,
                    }
                };
            }
            macro_rules! en {
                ($f:expr, $t:expr) => {
                    match $t.iter().find(|(n, _)| n.eq_ignore_ascii_case(v)) {
                        Some((_, e)) => $f = *e,
                        None => bad = true,
                    }
                };
            }
            match (section.as_str(), key.as_str()) {
                ("general", "mode") => en!(s.mode, MODES),
                ("general", "start_with_windows") => boolean!(s.start_with_windows),
                ("general", "language") => {
                    if !v.is_empty() && v.len() <= 16 && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                        s.language = v.to_ascii_lowercase();
                    } else {
                        bad = true;
                    }
                }
                ("general", "tray_icon") => boolean!(s.tray_icon),
                ("general", "show_on_startup") => boolean!(s.show_on_startup),
                ("appearance", "theme") => en!(s.theme, THEMES),
                ("appearance", "accent") => {
                    if v.eq_ignore_ascii_case("seek") {
                        s.accent = Accent::Seek;
                    } else if v.eq_ignore_ascii_case("system") {
                        s.accent = Accent::System;
                    } else if let Some(h) = v.strip_prefix('#')
                        && h.len() == 6
                        && let Ok(c) = u32::from_str_radix(h, 16)
                    {
                        s.accent = Accent::Custom(c);
                    } else {
                        bad = true;
                    }
                }
                ("appearance", "font_scale") => num!(s.font_scale, 80, 160),
                ("appearance", "density") => en!(s.density, DENSITIES),
                ("appearance", "launcher_width") => num!(s.launcher_width, 480, 1400),
                ("appearance", "max_results") => num!(s.max_results, 3, 15),
                ("appearance", "animations") => en!(s.animations, ANIMS),
                ("launcher", "hotkey") => {
                    if Hotkey::parse(v).is_some() {
                        s.hotkey = Hotkey::parse(v).map(|h| h.to_string()).unwrap_or_default();
                    } else {
                        bad = true;
                    }
                }
                ("launcher", "monitor") => en!(s.launcher_monitor, MONITORS),
                ("launcher", "top_percent") => num!(s.launcher_top, 0, 60),
                ("launcher", "ignore_hotkey_in_fullscreen") => boolean!(s.ignore_hotkey_fullscreen),
                ("launcher", "query_on_open") => en!(s.query_memory, QMEM),
                ("launcher", "hide_on_focus_loss") => boolean!(s.hide_on_focus_loss),
                ("widget", "placed") => boolean!(s.widget_placed),
                ("widget", "x") => num!(s.widget_x, -100_000, 100_000),
                ("widget", "y") => num!(s.widget_y, -100_000, 100_000),
                ("widget", "width") => num!(s.widget_width, 200, 1200),
                ("widget", "size") => en!(s.widget_size, WSIZES),
                ("widget", "opacity") => num!(s.widget_opacity, 30, 100),
                ("widget", "always_on_top") => boolean!(s.widget_topmost),
                ("widget", "auto_hide") => boolean!(s.widget_autohide),
                ("widget", "locked") => boolean!(s.widget_locked),
                ("widget", "hide_in_fullscreen") => boolean!(s.widget_hide_fullscreen),
                ("search", "apps") => boolean!(s.provider_apps),
                ("search", "files") => boolean!(s.provider_files),
                ("search", "settings") => boolean!(s.provider_settings),
                ("search", "calculator") => boolean!(s.provider_calc),
                ("search", "web") => boolean!(s.provider_web),
                ("search", "commands") => boolean!(s.provider_commands),
                ("search", "fuzzy") => boolean!(s.fuzzy),
                ("search", "history") => boolean!(s.history),
                ("search", "web_engine") => {
                    let l = v.to_ascii_lowercase();
                    if l == "custom" || websearch::builtin(&l).is_some() {
                        s.web_engine = l;
                    } else {
                        bad = true;
                    }
                }
                ("search", "custom_engine_name") => {
                    s.custom_engine_name = v.chars().filter(|c| !c.is_control()).take(64).collect();
                }
                ("search", "custom_engine_url") => {
                    if v.is_empty() || websearch::validate_template(v) {
                        s.custom_engine_url = v.to_string();
                    } else {
                        bad = true;
                    }
                }
                ("search", "web_fallback") => boolean!(s.web_fallback),
                ("search", "show_hidden_results") => boolean!(s.show_hidden_results),
                ("indexing", "include") => match normalize_folder(v) {
                    Some(p) => {
                        let l = roots.get_or_insert_with(Vec::new);
                        if l.len() < MAX_LIST && !l.iter().any(|x| x.eq_ignore_ascii_case(&p)) {
                            l.push(p);
                        }
                    }
                    None => bad = true,
                },
                ("indexing", "exclude") => match normalize_folder(v) {
                    Some(p) => {
                        let l = excl.get_or_insert_with(Vec::new);
                        if l.len() < MAX_LIST && !l.iter().any(|x| x.eq_ignore_ascii_case(&p)) {
                            l.push(p);
                        }
                    }
                    None => bad = true,
                },
                ("indexing", "exclude_name") => {
                    if !v.is_empty() && v.len() <= 255 && !v.contains(['\\', '/', '\0']) {
                        let l = names.get_or_insert_with(Vec::new);
                        if l.len() < MAX_LIST && !l.iter().any(|x| x.eq_ignore_ascii_case(v)) {
                            l.push(v.to_string());
                        }
                    } else {
                        bad = true;
                    }
                }
                ("indexing", "index_hidden") => boolean!(s.index_hidden),
                ("indexing", "index_system") => boolean!(s.index_system),
                ("indexing", "follow_links") => boolean!(s.follow_links),
                ("indexing", "rescan_on_startup") => boolean!(s.rescan_on_startup),
                ("indexing", "paused") => boolean!(s.index_paused),
                ("indexing", "content_search") => boolean!(s.content_search),
                ("indexing", "content_max_kb") => num!(s.content_max_kb, 1, 65_536),
                ("indexing", "content_extensions") => {
                    let list: Vec<String> = v
                        .split(',')
                        .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
                        .filter(|e| !e.is_empty() && e.len() <= 16 && e.bytes().all(|b| b.is_ascii_alphanumeric()))
                        .take(MAX_LIST)
                        .collect();
                    s.content_exts = list;
                }
                _ => {} // Unknown keys are ignored for forward compatibility.
            }
            if bad {
                warn.push(format!("line {}: invalid value for {section}.{key}", ln + 1));
            }
        }
        if let Some(r) = roots {
            s.index_roots = r;
        }
        if let Some(e) = excl {
            s.exclude_paths = e;
        }
        if let Some(n) = names {
            s.exclude_names = n;
        }
        (s, warn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn round_trip() {
        let mut s = Settings::default();
        s.index_roots = vec!["C:\\Users\\me".into(), "D:\\".into()];
        s.exclude_paths = vec!["C:\\Users\\me\\AppData".into()];
        s.accent = Accent::Custom(0x2F5BEA);
        s.mode = Mode::Both;
        s.hotkey = "Ctrl+Shift+K".into();
        s.widget_x = -1200;
        s.custom_engine_url = "https://example.com/?q={query}".into();
        let text = s.serialize();
        let (p, w) = Settings::parse(&text, &Settings::default());
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(p, s);
    }

    #[test]
    fn invalid_values_fall_back() {
        let text = "[general]\nmode = banana\n[appearance]\nfont_scale = 9999\nmax_results = -1\n\
                    [launcher]\nhotkey = Space\n[search]\ncustom_engine_url = file:///c:/x?{query}\n\
                    [indexing]\ninclude = relative\\path\ninclude = C:\\..\\Windows\nexclude_name = a\\b\n\
                    garbage line\n[unknown]\nfoo = bar\n";
        let d = Settings::default();
        let (p, w) = Settings::parse(text, &d);
        assert_eq!(p.mode, d.mode);
        assert_eq!(p.font_scale, d.font_scale);
        assert_eq!(p.hotkey, d.hotkey);
        assert!(p.custom_engine_url.is_empty());
        assert!(p.index_roots.is_empty());
        assert_eq!(w.len(), 9, "{w:?}");
    }

    #[test]
    fn hostile_input_is_bounded() {
        let mut text = String::from("[indexing]\n");
        for i in 0..1000 {
            text.push_str(&format!("include = C:\\dir{i}\n"));
        }
        text.push_str(&format!("exclude_name = {}\n", "x".repeat(100_000)));
        let (p, _) = Settings::parse(&text, &Settings::default());
        assert_eq!(p.index_roots.len(), MAX_LIST);
        let _ = Settings::parse("\u{FEFF}[general]\nmode=both", &Settings::default());
        let _ = Settings::parse("\0\0\0=\n[[[", &Settings::default());
    }

    #[test]
    fn folders() {
        assert_eq!(normalize_folder("c:/users/me/").as_deref(), Some("C:\\users\\me"));
        assert_eq!(normalize_folder("d:").as_deref(), Some("D:\\"));
        assert_eq!(normalize_folder("\\\\server\\share").as_deref(), Some("\\\\server\\share"));
        assert!(normalize_folder("\\\\?\\C:\\x").is_none());
        assert!(normalize_folder("C:\\a\\..\\b").is_none());
        assert!(normalize_folder("C:\\a*").is_none());
    }

    #[test]
    fn config_hash_changes() {
        let a = Settings::default();
        let mut b = a.clone();
        b.index_roots.push("C:\\x".into());
        assert_ne!(a.index_config_hash(), b.index_config_hash());
        let mut c = a.clone();
        c.theme = Theme::Dark;
        assert_eq!(a.index_config_hash(), c.index_config_hash());
    }
}
