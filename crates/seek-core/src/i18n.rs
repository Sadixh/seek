//! Localisation.
//!
//! Every user-visible string has an id in [`M`]. English text is compiled in;
//! other languages are `id = text` files (UTF-8), either built in
//! ([`BUILTIN`]) or placed in a `locales` folder beside the executable.
//! Missing entries fall back to English. `{0}`, `{1}` are positional
//! arguments for [`fmt`].

use std::sync::RwLock;

macro_rules! messages {
    ($($id:ident = $en:expr;)*) => {
        /// Message ids.
        #[allow(non_camel_case_types)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum M { $($id),* }

        const IDS: &[&str] = &[$(stringify!($id)),*];
        const EN: &[&str] = &[$($en),*];
    };
}

messages! {
    AppName = "Seek";
    Tagline = "Find anything. Instantly.";
    SearchPlaceholder = "Search apps, files, settings…";
    WidgetPlaceholder = "Search";
    // Result kinds
    KindApp = "Application";
    KindFile = "File";
    KindFolder = "Folder";
    KindSetting = "Settings";
    KindCalc = "Calculator";
    KindWeb = "Web";
    KindCommand = "Seek";
    KindInfo = "Info";
    KindPinned = "Pinned";
    KindRecent = "Recent";
    // Result texts
    WebSearchFor = "Search {0} for “{1}”";
    CalcCopyHint = "Press Enter to copy the result";
    InvalidExpression = "Not a valid expression";
    InvalidSize = "Invalid size filter “{0}”. Examples: size:>100MB, size:1KB..2MB, size:large";
    InvalidDate = "Invalid date filter “{0}”. Examples: date:today, date:2024-05, date:>2024-01-01";
    UnknownType = "Unknown type “{0}”. Try folder, file, app, image, video, audio, document, archive, code";
    InvalidFolder = "“{0}” is not a full folder path";
    EmptyFilter = "Filter “{0}” needs a value";
    ContentSearchOff = "Content search is turned off. Turn it on in Settings › Indexing.";
    ContentSearching = "Searching file contents…";
    ContentLimited = "Read {0} files. Add ext: or in: to search more precisely.";
    NoResults = "No results";
    NoResultsHint = "Try fewer words, or check Settings › Indexing";
    IndexingProgress = "Indexing… {0} items";
    IndexingPaused = "Indexing paused";
    IndexEmptyHint = "No folders are indexed. Add folders in Settings › Indexing.";
    // Commands
    CmdSettings = "Seek settings";
    CmdRebuild = "Rebuild file index";
    CmdPause = "Pause indexing";
    CmdResume = "Resume indexing";
    CmdClearHistory = "Clear search history";
    CmdQuit = "Quit Seek";
    CmdToggleWidget = "Show or hide the desktop widget";
    // Actions
    ActOpen = "Open";
    ActRunAsAdmin = "Run as administrator";
    ActOpenFolder = "Open containing folder";
    ActCopyPath = "Copy path";
    ActCopyName = "Copy name";
    ActCopyValue = "Copy result";
    ActProperties = "Properties";
    ActPin = "Pin to top";
    ActUnpin = "Unpin";
    ActForget = "Remove from history";
    ActSearchInFolder = "Search in this folder";
    ActOpenInBrowser = "Open in browser";
    ActRun = "Run";
    ActionsFor = "Actions for {0}";
    // Feedback
    Copied = "Copied";
    OpenFailed = "Could not open “{0}”: {1}";
    HotkeyInUse = "The shortcut {0} is used by another app. Choose another one in Settings › Launcher.";
    HotkeyInvalid = "The shortcut “{0}” is not valid.";
    HotkeyFallback = "{0} is used by another app, so Seek is using {1}. You can change it in Settings › Launcher.";
    HotkeyNone = "No shortcut is active.";
    HotkeyActive = "Active: {0}";
    // Accessibility announcements
    A11yResult = "{0}, {1}, {2} of {3}";
    A11yNoResults = "No results";
    A11ySearchBox = "Search";
    A11yResultsList = "Results";
    A11ySections = "Settings sections";
    A11yResultCount = "{0} results";
    A11yAction = "{0}, {1} of {2}";
    // Footer
    FooterOpen = "Open";
    FooterActions = "Actions";
    FooterFolder = "Open folder";
    FooterCopy = "Copy path";
    FooterCopyValue = "Copy";
    FooterSearch = "Search";
    FooterRun = "Run";
    Back = "Back";
    // Launcher before typing
    HeaderPinnedRecent = "Pinned and recent";
    TipsTitle = "Type to search your PC";
    TipApps = "Open an app";
    TipAppsExample = "notepad";
    TipFiles = "Find files and folders";
    TipFilesExample = "invoice 2024";
    TipCalc = "Calculate and convert";
    TipCalcExample = "15% of 80";
    TipSettings = "Change a Windows setting";
    TipSettingsExample = "bluetooth";
    TipWeb = "Search the web";
    TipWebExample = "web: weather";
    // Tray
    TrayOpen = "Open Seek";
    TrayWidget = "Desktop widget";
    TraySettings = "Settings";
    TrayPause = "Pause indexing";
    TrayQuit = "Quit";
    TrayTooltip = "Seek — {0} to search";
    TrayTooltipNoHotkey = "Seek";
    // Settings window
    SettingsTitle = "Seek Settings";
    SecGeneral = "General";
    SecAppearance = "Appearance";
    SecLauncher = "Launcher";
    SecWidget = "Desktop widget";
    SecSearch = "Search";
    SecIndexing = "Indexing";
    SecPrivacy = "Privacy";
    SecAbout = "About";
    SetStartWithWindows = "Start Seek when I sign in to Windows";
    SetMode = "Open Seek with";
    ModeLauncher = "Launcher (shortcut)";
    ModeWidget = "Desktop widget";
    ModeBoth = "Launcher and desktop widget";
    SetLanguage = "Language";
    SetTray = "Show icon in the notification area";
    SetShowOnStartup = "Open the launcher when Seek starts";
    SetTheme = "Theme";
    ThemeSystem = "Use Windows setting";
    ThemeLight = "Light";
    ThemeDark = "Dark";
    SetAccent = "Accent colour";
    AccentSeek = "Seek blue";
    AccentSystem = "Windows accent colour";
    AccentCustom = "Custom colour";
    SetCustomColor = "Custom colour (#RRGGBB)";
    On = "On";
    Off = "Off";
    ListEmpty = "Nothing added yet";
    FolderNameHint = "Folder name";
    SetMatching = "Matching and web search";
    SetFontScale = "Text size";
    SetDensity = "Density";
    DensityComfortable = "Comfortable";
    DensityCompact = "Compact";
    SetWidth = "Launcher width";
    SetMaxResults = "Visible results";
    SetAnimations = "Animations";
    AnimSystem = "Use Windows setting";
    AnimOn = "On";
    AnimOff = "Off";
    SetHotkey = "Shortcut";
    SetHotkeyHint = "Click the box and press a key combination.";
    SetMonitor = "Open on";
    MonCursor = "The monitor with the mouse pointer";
    MonFocused = "The monitor with the active window";
    MonPrimary = "The primary monitor";
    SetTop = "Vertical position (% from top)";
    SetIgnoreFullscreen = "Ignore the shortcut while a full-screen game is running";
    SetQueryOnOpen = "When opened";
    QueryClear = "Start with an empty search";
    QueryKeep = "Keep the last search, selected";
    SetHideOnFocusLoss = "Hide when another window is activated";
    SetShowWidget = "Show the desktop widget";
    SetWidgetWidth = "Width";
    SetWidgetSize = "Size";
    SizeSmall = "Small";
    SizeMedium = "Medium";
    SizeLarge = "Large";
    SetOpacity = "Opacity";
    SetTopmost = "Keep on top of other windows";
    SetAutoHide = "Collapse to a button when not in use";
    SetLocked = "Lock position";
    SetHideFullscreen = "Hide while a full-screen app is in front";
    ResetPosition = "Reset position";
    SetProviders = "Show results from";
    ProvApps = "Applications";
    ProvFiles = "Files and folders";
    ProvSettings = "Windows settings";
    ProvCalc = "Calculator and conversions";
    ProvWeb = "Web search suggestions";
    ProvCommands = "Seek commands";
    SetFuzzy = "Tolerate typos and abbreviations";
    SetHistory = "Learn from what I open (stored only on this PC)";
    SetEngine = "Web search engine";
    SetCustomName = "Custom engine name";
    SetCustomUrl = "Custom engine URL (https, use {query})";
    SetWebFallback = "Offer a web search at the end of the results";
    SetShowHidden = "Show hidden and system files in results";
    SetIncluded = "Indexed folders";
    SetExcluded = "Excluded folders";
    SetExcludedNames = "Excluded folder names";
    Add = "Add…";
    AddName = "Add";
    Remove = "Remove";
    SetIndexHidden = "Index hidden files and folders";
    SetIndexSystem = "Index system files";
    SetFollowLinks = "Follow junctions and symbolic links";
    SetRescan = "Check for changes made while Seek was closed";
    SetContent = "Search inside text files (content:word)";
    SetContentMax = "Largest file to read";
    SetContentHeader = "Search inside files";
    SetContentNote = "Files are read only when you search with content:, within size and time limits. Nothing from inside your files is stored.";
    Pause = "Pause";
    Resume = "Resume";
    Rebuild = "Rebuild index";
    IndexStatus = "Status";
    StatusReady = "Ready — {0} items, {1} on disk, updated {2}";
    StatusBuilding = "Indexing — {0} items so far";
    StatusPaused = "Paused — {0} items";
    StatusEmpty = "No index yet";
    StatusDenied = "{0} folders could not be read (no permission)";
    StatusMissing = "Not available: {0}";
    SetHistoryEnable = "Keep search history";
    ClearHistory = "Clear history";
    ClearCache = "Clear index and caches";
    HistoryCleared = "History cleared.";
    CacheCleared = "Index and caches cleared. Rebuilding…";
    PrivacyNote = "Seek works offline. It never sends your files, searches or history anywhere. Web results open in your browser only when you choose them.";
    AboutVersion = "Version {0}";
    AboutLicense = "License: MIT OR Apache-2.0";
    AboutThirdParty = "Third-party licenses";
    AboutBuild = "Build: {0}";
    AboutDataFolder = "Data folder";
    OpenDataFolder = "Open data folder";
    Ok = "OK";
    Cancel = "Cancel";
    Apply = "Apply";
    Close = "Close";
    ChooseFolder = "Choose a folder to index";
    ChooseExcluded = "Choose a folder to exclude";
    Restore = "Restore defaults";
    RestoreConfirm = "Restore all settings to their defaults?";
    Saved = "Settings saved";
    InvalidUrl = "Enter an https:// address that contains {query} once.";
    InvalidColor = "Use the form #RRGGBB, for example #2F5BEA.";
    InvalidName = "Enter a folder name without \\ or /.";
    ClearHistoryConfirm = "Clear your search history? Seek forgets what you opened for each search. Pinned items are kept.";
    ClearCacheConfirm = "Delete the file index and cached data? Seek will index your folders again.";
    StatusScanning = "Checking for changes…";
    NoThirdParty = "No third-party notices file was found next to Seek.";
    SetHotkeyKeys = "Press keys…";
}

/// Built-in translations: (language code, display name, file contents).
pub const BUILTIN: &[(&str, &str, &str)] = &[("en", "English", "")];

struct Table {
    code: String,
    strings: Vec<&'static str>,
}

static CURRENT: RwLock<Option<Table>> = RwLock::new(None);

fn parse(text: &str) -> Vec<&'static str> {
    let mut v: Vec<&'static str> = EN.to_vec();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, val)) = line.split_once('=')
            && let Some(i) = IDS.iter().position(|id| *id == k.trim())
        {
            let val = val.trim().replace("\\n", "\n");
            if !val.is_empty() && val.len() < 1000 {
                // Leaked once per language switch; bounded by message count.
                v[i] = Box::leak(val.into_boxed_str());
            }
        }
    }
    v
}

/// Sets the language from a built-in table or `dir/<code>.txt`.
/// Falls back to English.
pub fn set_language(code: &str, dir: Option<&std::path::Path>) {
    let text = BUILTIN
        .iter()
        .find(|(c, _, _)| *c == code)
        .map(|(_, _, t)| t.to_string())
        .or_else(|| {
            let ok = !code.is_empty() && code.len() <= 16 && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
            if !ok {
                return None;
            }
            dir.and_then(|d| std::fs::read(d.join(format!("{code}.txt"))).ok()).filter(|b| b.len() < 256 * 1024).and_then(|b| String::from_utf8(b).ok())
        })
        .unwrap_or_default();
    let t = Table { code: code.to_string(), strings: parse(&text) };
    if let Ok(mut g) = CURRENT.write() {
        *g = Some(t);
    }
}

/// Current language code.
pub fn language() -> String {
    CURRENT.read().ok().and_then(|g| g.as_ref().map(|t| t.code.clone())).unwrap_or_else(|| "en".into())
}

/// Translated text.
pub fn tr(m: M) -> &'static str {
    let i = m as usize;
    CURRENT.read().ok().and_then(|g| g.as_ref().and_then(|t| t.strings.get(i).copied())).unwrap_or(EN[i])
}

/// Translated text with `{0}`, `{1}`, … replaced.
pub fn fmt(m: M, args: &[&str]) -> String {
    let mut s = tr(m).to_string();
    for (i, a) in args.iter().enumerate() {
        s = s.replace(&format!("{{{i}}}"), a);
    }
    s
}

/// A translation template: every message id with its English text.
/// Translators copy it to `locales/<code>.txt` and replace the texts.
pub fn template() -> String {
    let mut o = String::from(
        "# name: English\n\
         # Seek translation template. Copy to locales/<code>.txt (for example az.txt),\n\
         # set the name above to the language's own name, and translate the text\n\
         # after each '='. Keep {0}, {1} placeholders. Missing lines fall back to English.\n\n",
    );
    for (id, en) in IDS.iter().zip(EN) {
        o.push_str(id);
        o.push_str(" = ");
        o.push_str(&en.replace('\n', "\\n"));
        o.push('\n');
    }
    o
}

/// Checks a translation file: unknown ids and placeholders that differ
/// from the English text. Returns one line per problem.
pub fn check(text: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let placeholders = |s: &str| (0..10).filter(|i| s.contains(&format!("{{{i}}}"))).collect::<Vec<_>>();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            problems.push(format!("line {}: expected `Id = text`", n + 1));
            continue;
        };
        match IDS.iter().position(|id| *id == k.trim()) {
            None => problems.push(format!("line {}: unknown id `{}`", n + 1, k.trim())),
            Some(i) if placeholders(v) != placeholders(EN[i]) => problems.push(format!("line {}: placeholders differ from English in `{}`", n + 1, k.trim())),
            Some(_) => {}
        }
    }
    problems
}

/// Available languages: built-ins plus `*.txt` files in `dir`.
pub fn available(dir: Option<&std::path::Path>) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = BUILTIN.iter().map(|(c, n, _)| (c.to_string(), n.to_string())).collect();
    if let Some(d) = dir
        && let Ok(rd) = std::fs::read_dir(d)
    {
        for e in rd.flatten().take(100) {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "txt")
                && let Some(code) = p.file_stem().and_then(|s| s.to_str())
                && !v.iter().any(|(c, _)| c == code)
            {
                let name = std::fs::read_to_string(&p)
                    .ok()
                    .and_then(|t| t.lines().find_map(|l| l.strip_prefix("# name:").map(|n| n.trim().to_string())))
                    .unwrap_or_else(|| code.to_string());
                v.push((code.to_string(), name));
            }
        }
    }
    v
}

#[cfg(test)]
mod tests {
    #[test]
    fn template_is_current_and_valid() {
        let t = super::template();
        assert!(super::check(&t).is_empty());
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../locales/en.template");
        if std::env::var_os("SEEK_BLESS").is_some() {
            std::fs::write(&path, &t).expect("write locales/en.template");
        }
        let on_disk = std::fs::read_to_string(&path).unwrap_or_default().replace("\r\n", "\n");
        assert_eq!(on_disk, t, "locales/en.template is out of date: run `SEEK_BLESS=1 cargo test -p seek-core i18n` to regenerate it");
        let bad = "AppName = Seek\nWebSearchFor = Search {0}\nNope = x\n";
        assert_eq!(super::check(bad).len(), 2);
    }

    use super::*;

    #[test]
    fn english_defaults_and_format() {
        assert_eq!(EN.len(), IDS.len());
        assert_eq!(fmt(M::WebSearchFor, &["Google", "rust"]), "Search Google for “rust”");
    }

    #[test]
    fn overrides_and_fallback() {
        let v = parse("# comment\nKindApp = Proqram\nUnknown = x\nKindFile =\n");
        assert_eq!(v[M::KindApp as usize], "Proqram");
        assert_eq!(v[M::KindFile as usize], "File");
    }
}
