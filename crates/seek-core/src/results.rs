//! Result items shown in the launcher and widget.

use crate::fold::{fold, fold_with_map, map_range, sanitize_display};
use crate::matcher::{Term, is_word_start};

/// What a result is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ItemKind {
    Info,
    Calc,
    App,
    Setting,
    Command,
    Folder,
    File,
    Web,
}

impl ItemKind {
    /// Order used to break score ties.
    pub fn rank(self) -> u8 {
        self as u8
    }
}

/// Seek commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    Settings,
    Rebuild,
    Pause,
    Resume,
    ClearHistory,
    Quit,
    ToggleWidget,
}

/// What the default action does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Open a file or folder with its default handler.
    Open(String),
    /// Launch an application by AppsFolder parsing name.
    Launch { parsing: String, path: Option<String> },
    /// Open a fixed URI (`ms-settings:`, `https:`) or program with fixed
    /// arguments.
    Run { target: String, args: String },
    /// Copy text to the clipboard.
    Copy(String),
    /// Run a Seek command.
    Command(Command),
    /// Nothing (informational rows).
    None,
}

/// Icon source.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum IconKey {
    /// Shell icon for a path; `bool` = directory.
    Path(String, bool),
    /// Application icon by AppsFolder parsing name.
    App(String),
    /// A glyph drawn by Seek.
    Glyph(Glyph),
}

/// Built-in glyphs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Glyph {
    Calculator,
    Web,
    Settings,
    Seek,
    Info,
    Warning,
}

/// A result row.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub kind: ItemKind,
    pub title: String,
    pub subtitle: String,
    /// Stable identity (path, `app:<parsing>`, `setting:<id>`, …).
    pub key: String,
    pub action: Action,
    pub icon: IconKey,
    pub score: i32,
    /// Byte ranges in `title` to emphasise.
    pub highlight: Vec<(u32, u32)>,
    pub pinned: bool,
    /// File size and modification time for files (for display).
    pub size: Option<u64>,
    pub mtime: Option<i64>,
}

impl Item {
    /// A plain item with sanitised text.
    pub fn new(kind: ItemKind, title: &str, subtitle: &str, key: String, action: Action, icon: IconKey, score: i32) -> Item {
        Item {
            kind,
            title: sanitize_display(title).unwrap_or_else(|| title.to_string()),
            subtitle: sanitize_display(subtitle).unwrap_or_else(|| subtitle.to_string()),
            key,
            action,
            icon,
            score,
            highlight: Vec::new(),
            pinned: false,
            size: None,
            mtime: None,
        }
    }

    /// The path for file/folder items.
    pub fn path(&self) -> Option<&str> {
        match &self.action {
            Action::Open(p) => Some(p),
            Action::Launch { path: Some(p), .. } => Some(p),
            _ => None,
        }
    }
}

/// Computes highlight ranges of `terms` in `title`: contiguous occurrences
/// first; otherwise, for a single fuzzy term, the greedy subsequence.
pub fn highlight(title: &str, terms: &[Term]) -> Vec<(u32, u32)> {
    if terms.is_empty() || title.is_empty() {
        return Vec::new();
    }
    let (f, map) = fold_with_map(title);
    let fb = f.as_bytes();
    let mut out: Vec<(u32, u32)> = Vec::new();
    for t in terms {
        if t.is_empty() {
            continue;
        }
        if let Some(p) = t.find(fb) {
            if let Some((a, b)) = map_range(title, &map, p, p + t.len()) {
                out.push((a as u32, b as u32));
            }
        } else if terms.len() == 1 {
            // Acronym (word starts) first, then a greedy subsequence.
            let tb = &t.text;
            for word_starts in [true, false] {
                out.clear();
                let mut ti = 0;
                for (i, &c) in fb.iter().enumerate() {
                    if ti < tb.len() && c == tb[ti] && (!word_starts || is_word_start(fb, title.as_bytes(), i)) {
                        if let Some((a, b)) = map_range(title, &map, i, i + 1) {
                            out.push((a as u32, b as u32));
                        }
                        ti += 1;
                    }
                }
                if ti == tb.len() {
                    break;
                }
                out.clear();
            }
        }
    }
    out.sort_unstable();
    // Merge overlaps.
    let mut merged: Vec<(u32, u32)> = Vec::with_capacity(out.len());
    for (a, b) in out {
        if let Some(last) = merged.last_mut()
            && a <= last.1
        {
            last.1 = last.1.max(b);
            continue;
        }
        merged.push((a, b));
    }
    merged
}

/// An installed application.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub name: String,
    /// AppsFolder parsing name (AUMID or known-folder path).
    pub parsing: String,
    /// Resolved file-system path of the executable or shortcut, if any.
    pub path: Option<String>,
    /// Extra search words (e.g. the executable name).
    pub keywords: Vec<String>,
}

/// An application prepared for matching.
#[derive(Clone, Debug)]
pub struct AppEntry {
    pub app: App,
    pub folded: Vec<u8>,
    pub keywords: Vec<Vec<u8>>,
}

impl AppEntry {
    /// Prepares an app.
    pub fn new(app: App) -> AppEntry {
        let folded = fold(&app.name).into_bytes();
        let keywords = app.keywords.iter().map(|k| fold(k).into_bytes()).filter(|k| !k.is_empty()).collect();
        AppEntry { app, folded, keywords }
    }
}

/// Serialises an app list (cache file).
pub fn serialize_apps(apps: &[App]) -> String {
    let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
    let mut o = String::from("seek-apps\t1\n");
    for a in apps {
        o.push_str(&format!(
            "{}\t{}\t{}\t{}\n",
            clean(&a.name),
            clean(&a.parsing),
            a.path.as_deref().map(clean).unwrap_or_default(),
            a.keywords.iter().map(|k| clean(k)).collect::<Vec<_>>().join("|")
        ));
    }
    o
}

/// Parses an app cache; malformed lines are skipped.
pub fn parse_apps(s: &str) -> Vec<App> {
    let mut lines = s.lines();
    if !lines.next().is_some_and(|h| h.starts_with("seek-apps\t")) {
        return Vec::new();
    }
    lines
        .take(20_000)
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            if f.len() != 4 || f[0].is_empty() || f[1].is_empty() {
                return None;
            }
            Some(App {
                name: f[0].to_string(),
                parsing: f[1].to_string(),
                path: (!f[2].is_empty()).then(|| f[2].to_string()),
                keywords: f[3].split('|').filter(|k| !k.is_empty()).map(str::to_string).collect(),
            })
        })
        .collect()
}

/// Case-insensitive natural order: runs of digits compare by value, so
/// `file2` sorts before `file10`. Strings that differ only in case or
/// leading zeros fall back to plain comparison, so the order is total.
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering::Equal;
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    while i < ab.len() && j < bb.len() {
        if ab[i].is_ascii_digit() && bb[j].is_ascii_digit() {
            let (si, sj) = (i, j);
            while i < ab.len() && ab[i].is_ascii_digit() {
                i += 1;
            }
            while j < bb.len() && bb[j].is_ascii_digit() {
                j += 1;
            }
            let (x, y) = (a[si..i].trim_start_matches('0'), b[sj..j].trim_start_matches('0'));
            let o = x.len().cmp(&y.len()).then_with(|| x.cmp(y));
            if o != Equal {
                return o;
            }
        } else {
            // `i` and `j` are always on character boundaries.
            let (Some(c), Some(d)) = (a[i..].chars().next(), b[j..].chars().next()) else { break };
            let o = c.to_lowercase().cmp(d.to_lowercase());
            if o != Equal {
                return o;
            }
            i += c.len_utf8();
            j += d.len_utf8();
        }
    }
    (ab.len() - i).cmp(&(bb.len() - j)).then_with(|| a.cmp(b))
}

#[cfg(test)]
mod tests {
    #[test]
    fn natural_order() {
        let mut v = vec!["file10.txt", "file2.txt", "File1.txt", "file1b.txt", "file01.txt", "a", "Şəkil 10", "şəkil 9", "10", "9"];
        v.sort_by(|a, b| super::natural_cmp(a, b));
        // `File1` and `file01` tie naturally; the plain tiebreak puts `F` first.
        assert_eq!(v, vec!["9", "10", "a", "File1.txt", "file01.txt", "file1b.txt", "file2.txt", "file10.txt", "şəkil 9", "Şəkil 10"]);
        assert_eq!(super::natural_cmp("x", "x"), std::cmp::Ordering::Equal);
    }

    use super::*;

    #[test]
    fn highlights() {
        let t = vec![Term::new("rep", false)];
        assert_eq!(highlight("Annual Report.pdf", &t), vec![(7, 10)]);
        let t = vec![Term::new("vsc", false)];
        assert_eq!(highlight("Visual Studio Code", &t), vec![(0, 1), (7, 8), (14, 15)]);
        let t = vec![Term::new("sekil", false)];
        assert_eq!(highlight("Şəkil.png", &t), vec![(0, 7)]);
        let t = vec![Term::new("a", false), Term::new("ab", false)];
        assert_eq!(highlight("abc", &t), vec![(0, 2)]);
    }

    /// Randomised: highlight ranges always fall on character boundaries of
    /// the title, whatever the folding does (the UI slices the title there).
    #[test]
    fn random_highlights_are_char_aligned() {
        const CH: &[&str] = &[
            "a",
            "A",
            "e",
            "İ",
            "ı",
            "I",
            "i",
            "Ş",
            "ş",
            "ə",
            "Ə",
            "ö",
            "ü",
            "ğ",
            "ç",
            "ß",
            "ẞ",
            "ﬁ",
            "ǅ",
            "Ж",
            "ж",
            "ё",
            "é",
            "e\u{301}",
            "\u{200B}",
            "\u{1F600}",
            " ",
            ".",
            "_",
            "-",
            "1",
            "\u{FEFF}",
            "Ω",
            "ω",
            "K",
            "\u{212A}",
        ];
        let mut x: u64 = 0x2545_F491_4F6C_DD1D;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let ctx = crate::query::ParseContext { now: 0, tz_offset: 0 };
        for _ in 0..20_000 {
            let mut title = String::new();
            for _ in 0..(next() % 16) {
                title.push_str(CH[(next() % CH.len() as u64) as usize]);
            }
            let mut query = String::new();
            for _ in 0..(1 + next() % 6) {
                query.push_str(CH[(next() % CH.len() as u64) as usize]);
            }
            let q = crate::query::parse(&query, &ctx);
            for (a, b) in highlight(&title, &q.terms) {
                let (a, b) = (a as usize, b as usize);
                assert!(a <= b && b <= title.len() && title.is_char_boundary(a) && title.is_char_boundary(b), "{title:?} / {query:?}");
            }
        }
    }

    #[test]
    fn sanitised_titles() {
        let i = Item::new(ItemKind::File, "x\u{202E}gpj.exe", "C:\\", "k".into(), Action::None, IconKey::Glyph(Glyph::Info), 0);
        assert!(!i.title.contains('\u{202E}'));
    }

    #[test]
    fn app_cache_round_trip() {
        let apps = vec![
            App { name: "Visual Studio Code".into(), parsing: "{6D80}\\Code.exe".into(), path: Some("C:\\x\\Code.exe".into()), keywords: vec!["code".into()] },
            App { name: "Calculator".into(), parsing: "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".into(), path: None, keywords: vec![] },
        ];
        assert_eq!(parse_apps(&serialize_apps(&apps)), apps);
        assert!(parse_apps("bad").is_empty());
    }
}
