//! The Seek query language.
//!
//! Plain words are searched for in names (and folder paths). Everything else
//! is optional:
//!
//! | Syntax | Meaning |
//! |---|---|
//! | `"exact phrase"` | contiguous match, no fuzzy/typo tolerance |
//! | `!word` | exclude results whose name contains *word* |
//! | `*.pdf`, `ext:pdf,docx` | extension filter |
//! | `type:folder` (`file`, `app`, `setting`, `image`, `video`, `audio`, `document`, `archive`, `code`, `executable`) | category filter |
//! | `app:chrome` | applications only |
//! | `path:projects` | a folder in the path contains *projects* |
//! | `in:"D:\Work"` | only inside this folder |
//! | `size:>100MB`, `size:<1KB`, `size:1MB..1GB`, `size:empty\|tiny\|small\|medium\|large\|huge` | size filter (1 KB = 1024 bytes, like Explorer) |
//! | `date:today` (`yesterday`, `week`, `month`, `year`, `3d`, `2w`, `2024`, `2024-05`, `2024-05-17`, `17.05.2024`, `>2024-01-01`, `2024-01..2024-03`) | modification date filter |
//! | `web:text`, `google:`, `bing:`, `ddg:`, `brave:`, `wiki:` | explicit web search (opens the browser only when chosen) |
//! | `=expression` | calculator only |
//!
//! Unknown `key:` prefixes are treated as ordinary text, so Windows paths
//! such as `C:\Users` and URLs keep working. Invalid filter values never
//! fail the whole query: they are reported in [`Query::errors`].

use crate::fold::fold;
use crate::matcher::Term;
use crate::time::{days_from_civil, days_in_month};

/// Result category filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Any,
    App,
    Folder,
    File,
    Setting,
    Image,
    Video,
    Audio,
    Document,
    Archive,
    Code,
    Executable,
}

impl Kind {
    /// Extensions that define a file-type category.
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Kind::Image => &[
                "jpg", "jpeg", "png", "gif", "bmp", "tif", "tiff", "webp", "heic", "heif", "avif", "jxl", "raw", "cr2", "cr3", "nef", "arw", "dng", "svg",
                "ico", "psd", "ai", "xcf",
            ],
            Kind::Video => &["mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "m4v", "mpg", "mpeg", "3gp", "m2ts", "mts", "vob", "ogv"],
            Kind::Audio => &["mp3", "wav", "flac", "aac", "ogg", "oga", "opus", "wma", "m4a", "aiff", "aif", "alac", "mid", "midi", "ape"],
            Kind::Document => &[
                "pdf", "doc", "docx", "docm", "xls", "xlsx", "xlsm", "ppt", "pptx", "odt", "ods", "odp", "rtf", "txt", "md", "epub", "csv", "tex", "one",
                "msg", "eml", "djvu", "xps", "pages", "numbers", "key",
            ],
            Kind::Archive => &["zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "xz", "zst", "iso", "cab", "lz", "lzma", "img", "vhd", "vhdx"],
            Kind::Code => &[
                "rs", "c", "h", "cpp", "hpp", "cc", "cxx", "cs", "java", "kt", "kts", "go", "py", "pyw", "js", "mjs", "cjs", "ts", "tsx", "jsx", "rb", "php",
                "swift", "m", "mm", "scala", "sh", "ps1", "psm1", "bat", "cmd", "lua", "r", "sql", "html", "htm", "css", "scss", "less", "json", "yaml", "yml",
                "toml", "xml", "ini", "vue", "svelte", "dart", "zig", "asm", "fs", "vb", "pl", "ex", "exs", "erl", "hs", "clj", "sln", "csproj", "vcxproj",
                "cmake", "gradle", "ipynb",
            ],
            Kind::Executable => &["exe", "msi", "bat", "cmd", "com", "ps1", "lnk", "appref-ms", "msix", "appx", "scr"],
            _ => &[],
        }
    }

    /// True if a file with folded extension `ext` belongs to this category.
    pub fn has_extension(self, ext: &[u8]) -> bool {
        self.extensions().iter().any(|e| e.as_bytes() == ext)
    }

    fn parse(v: &str) -> Option<Kind> {
        Some(match v {
            "folder" | "folders" | "dir" | "dirs" | "directory" | "directories" => Kind::Folder,
            "file" | "files" => Kind::File,
            "app" | "apps" | "application" | "applications" | "program" | "programs" => Kind::App,
            "setting" | "settings" => Kind::Setting,
            "image" | "images" | "picture" | "pictures" | "photo" | "photos" | "pic" | "pics" => Kind::Image,
            "video" | "videos" | "movie" | "movies" => Kind::Video,
            "audio" | "music" | "sound" | "sounds" | "song" | "songs" => Kind::Audio,
            "doc" | "docs" | "document" | "documents" => Kind::Document,
            "archive" | "archives" | "zip" | "compressed" => Kind::Archive,
            "code" | "source" | "src" => Kind::Code,
            "exe" | "executable" | "executables" => Kind::Executable,
            _ => return None,
        })
    }
}

/// Inclusive size range in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SizeRange {
    pub min: u64,
    pub max: u64,
}

/// Inclusive modification-time range in Unix seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateRange {
    pub min: i64,
    pub max: i64,
}

/// An explicit web search request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebQuery {
    /// Engine id (`google`, `bing`, …) or `None` for the default engine.
    pub engine: Option<&'static str>,
    pub text: String,
}

/// Problems found while parsing; shown to the user, never fatal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueryError {
    InvalidSize(String),
    InvalidDate(String),
    UnknownType(String),
    InvalidFolder(String),
    EmptyFilter(String),
}

/// A parsed query.
#[derive(Clone, Debug, Default)]
pub struct Query {
    pub raw: String,
    pub terms: Vec<Term>,
    pub excludes: Vec<Term>,
    pub exts: Vec<Vec<u8>>,
    pub kind: Kind,
    pub path_terms: Vec<Term>,
    pub in_dirs: Vec<String>,
    pub size: Option<SizeRange>,
    pub date: Option<DateRange>,
    pub content: Option<String>,
    pub web: Option<WebQuery>,
    /// Query started with `=`: calculator only.
    pub calc_only: bool,
    /// Text for the calculator (raw query minus a leading `=`).
    pub calc_text: String,
    pub errors: Vec<QueryError>,
}

impl Query {
    /// True if the query restricts files by anything other than name terms.
    pub fn has_file_filters(&self) -> bool {
        !self.exts.is_empty()
            || !self.path_terms.is_empty()
            || !self.in_dirs.is_empty()
            || self.size.is_some()
            || self.date.is_some()
            || !matches!(self.kind, Kind::Any | Kind::App | Kind::Setting)
    }

    /// True if nothing was typed (or only whitespace).
    pub fn is_empty(&self) -> bool {
        self.raw.trim().is_empty()
    }

    /// Folded name terms joined with single spaces.
    pub fn joined_terms(&self) -> String {
        let mut s = String::new();
        for (i, t) in self.terms.iter().enumerate() {
            if i > 0 {
                s.push(' ');
            }
            s.push_str(std::str::from_utf8(&t.text).unwrap_or(""));
        }
        s
    }
}

/// Clock information needed for relative dates.
#[derive(Clone, Copy, Debug)]
pub struct ParseContext {
    /// Current time, Unix seconds.
    pub now: i64,
    /// Local time zone offset from UTC in seconds (east positive).
    pub tz_offset: i64,
}

const WEB_KEYS: &[(&str, Option<&str>)] = &[
    ("web", None),
    ("google", Some("google")),
    ("bing", Some("bing")),
    ("ddg", Some("duckduckgo")),
    ("duckduckgo", Some("duckduckgo")),
    ("brave", Some("brave")),
    ("wiki", Some("wikipedia")),
    ("wikipedia", Some("wikipedia")),
];

fn is_key(k: &str) -> bool {
    matches!(k, "ext" | "type" | "kind" | "app" | "path" | "in" | "size" | "date" | "modified" | "dm" | "content") || WEB_KEYS.iter().any(|(w, _)| *w == k)
}

struct Token {
    key: Option<String>,
    text: String,
    quoted: bool,
    /// Byte offset just after `key:` (for web keys that consume the rest).
    value_start: usize,
}

fn tokenize(raw: &str) -> Vec<Token> {
    let chars: Vec<(usize, char)> = raw.char_indices().collect();
    let n = chars.len();
    let mut i = 0;
    let mut out = Vec::new();
    while i < n {
        while i < n && chars[i].1.is_whitespace() {
            i += 1;
        }
        if i >= n {
            break;
        }
        let mut buf = String::new();
        let mut quoted = false;
        let mut key = None;
        let mut value_start = chars[i].0;
        while i < n && !chars[i].1.is_whitespace() {
            let c = chars[i].1;
            if c == '"' {
                quoted = true;
                i += 1;
                while i < n && chars[i].1 != '"' {
                    buf.push(chars[i].1);
                    i += 1;
                }
                i += 1; // closing quote (or past end)
                continue;
            }
            if c == ':' && key.is_none() && !quoted && !buf.is_empty() {
                let k = buf.to_ascii_lowercase();
                if is_key(&k) {
                    key = Some(k);
                    buf.clear();
                    i += 1;
                    value_start = if i < n { chars[i].0 } else { raw.len() };
                    if WEB_KEYS.iter().any(|(w, _)| Some(*w) == key.as_deref()) {
                        // Web keys consume the rest of the query verbatim.
                        out.push(Token { key, text: raw[value_start..].trim().to_string(), quoted: false, value_start });
                        return out;
                    }
                    continue;
                }
            }
            buf.push(c);
            i += 1;
        }
        out.push(Token { key, text: buf, quoted, value_start });
    }
    out
}

/// Parses a size such as `100MB`, `1.5 GiB`, `512` (bytes).
pub fn parse_size(v: &str) -> Option<u64> {
    let v = v.trim();
    let split = v.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(v.len());
    let (num, unit) = v.split_at(split);
    if num.is_empty() || num.chars().filter(|&c| c == '.').count() > 1 {
        return None;
    }
    let n: f64 = num.parse().ok()?;
    let mult: f64 = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "b" | "byte" | "bytes" => 1.0,
        "k" | "kb" | "kib" => 1024.0,
        "m" | "mb" | "mib" => 1024.0 * 1024.0,
        "g" | "gb" | "gib" => 1024.0 * 1024.0 * 1024.0,
        "t" | "tb" | "tib" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    let bytes = n * mult;
    if !bytes.is_finite() || bytes < 0.0 || bytes > u64::MAX as f64 {
        return None;
    }
    Some(bytes.round() as u64)
}

fn parse_size_filter(v: &str) -> Option<SizeRange> {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    const GB: u64 = 1024 * MB;
    let v = v.trim().to_ascii_lowercase();
    let named = match v.as_str() {
        "empty" => Some((0, 0)),
        "tiny" => Some((0, 16 * KB - 1)),
        "small" => Some((16 * KB, MB - 1)),
        "medium" => Some((MB, 100 * MB - 1)),
        "large" => Some((100 * MB, GB - 1)),
        "huge" => Some((GB, u64::MAX)),
        _ => None,
    };
    if let Some((min, max)) = named {
        return Some(SizeRange { min, max });
    }
    if let Some((a, b)) = v.split_once("..") {
        let min = if a.is_empty() { 0 } else { parse_size(a)? };
        let max = if b.is_empty() { u64::MAX } else { parse_size(b)? };
        return (min <= max).then_some(SizeRange { min, max });
    }
    if let Some(r) = v.strip_prefix(">=") {
        return Some(SizeRange { min: parse_size(r)?, max: u64::MAX });
    }
    if let Some(r) = v.strip_prefix("<=") {
        return Some(SizeRange { min: 0, max: parse_size(r)? });
    }
    if let Some(r) = v.strip_prefix('>') {
        return Some(SizeRange { min: parse_size(r)?.saturating_add(1), max: u64::MAX });
    }
    if let Some(r) = v.strip_prefix('<') {
        let s = parse_size(r)?;
        return (s > 0).then(|| SizeRange { min: 0, max: s - 1 });
    }
    let s = parse_size(&v)?;
    Some(SizeRange { min: s, max: s })
}

/// A calendar period [start, end] in local-day numbers.
fn parse_period(v: &str) -> Option<(i64, i64)> {
    let v = v.trim();
    let nums = |s: &str, sep: char| -> Option<Vec<i64>> {
        s.split(sep).map(|p| if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) { None } else { p.parse().ok() }).collect()
    };
    let (y, m, d) = if v.contains('.') {
        // DD.MM.YYYY or MM.YYYY
        let p = nums(v, '.')?;
        match p.as_slice() {
            [d, m, y] => (*y, Some(*m), Some(*d)),
            [m, y] => (*y, Some(*m), None),
            _ => return None,
        }
    } else {
        let sep = if v.contains('/') { '/' } else { '-' };
        let p = nums(v, sep)?;
        match p.as_slice() {
            [y] => (*y, None, None),
            [y, m] => (*y, Some(*m), None),
            [y, m, d] => (*y, Some(*m), Some(*d)),
            _ => return None,
        }
    };
    if !(1601..=9999).contains(&y) {
        return None;
    }
    match (m, d) {
        (None, _) => Some((days_from_civil(y, 1, 1), days_from_civil(y, 12, 31))),
        (Some(m), None) => {
            if !(1..=12).contains(&m) {
                return None;
            }
            let m = m as u32;
            Some((days_from_civil(y, m, 1), days_from_civil(y, m, days_in_month(y, m))))
        }
        (Some(m), Some(d)) => {
            if !(1..=12).contains(&m) || d < 1 || d > days_in_month(y, m as u32) as i64 {
                return None;
            }
            let day = days_from_civil(y, m as u32, d as u32);
            Some((day, day))
        }
    }
}

fn parse_date_filter(v: &str, ctx: &ParseContext) -> Option<DateRange> {
    let v = v.trim().to_ascii_lowercase();
    let local_now = ctx.now + ctx.tz_offset;
    let today = local_now.div_euclid(86400);
    // Converts a local day number to the UTC Unix second at its start.
    let start = |day: i64| day * 86400 - ctx.tz_offset;
    let end = |day: i64| (day + 1) * 86400 - 1 - ctx.tz_offset;
    let relative = |days: i64| Some(DateRange { min: start(today - days + 1), max: i64::MAX });
    match v.as_str() {
        "today" => return Some(DateRange { min: start(today), max: i64::MAX }),
        "yesterday" => return Some(DateRange { min: start(today - 1), max: end(today - 1) }),
        "week" | "thisweek" | "lastweek" => return relative(7),
        "month" | "thismonth" | "lastmonth" => return relative(30),
        "year" | "thisyear" | "lastyear" => return relative(365),
        _ => {}
    }
    // Nd / Nw / Nm / Ny: within the last N days/weeks/months/years.
    // With a comparator it compares the age: `<30d` newer than 30 days,
    // `>1y` older than a year.
    let age_days = |s: &str| -> Option<Option<i64>> {
        if s.len() < 2 {
            return Some(None);
        }
        // The unit is the last character, which may be more than one byte.
        let cut = s.char_indices().last().map_or(0, |(i, _)| i);
        let (num, unit) = s.split_at(cut);
        if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
            return Some(None);
        }
        let n = num.parse::<i64>().ok()?;
        let d = match unit {
            "d" => Some(n),
            "w" => n.checked_mul(7),
            "m" => n.checked_mul(30),
            "y" => n.checked_mul(365),
            _ => return Some(None),
        }?;
        if d <= 0 || d > 365 * 200 {
            return None; // recognised but out of range: invalid
        }
        Some(Some(d))
    };
    if let Some(d) = age_days(&v)? {
        return relative(d);
    }
    for (op, older) in [("<=", false), (">=", true), ("<", false), (">", true)] {
        if let Some(r) = v.strip_prefix(op)
            && let Some(d) = age_days(r)?
        {
            return Some(if older {
                DateRange { min: i64::MIN, max: start(today - d + 1) - 1 }
            } else {
                DateRange { min: start(today - d + 1), max: i64::MAX }
            });
        }
    }
    if let Some((a, b)) = v.split_once("..") {
        let min = if a.is_empty() { i64::MIN } else { start(parse_period(a)?.0) };
        let max = if b.is_empty() { i64::MAX } else { end(parse_period(b)?.1) };
        return (min <= max).then_some(DateRange { min, max });
    }
    for (op, f) in [(">=", 0u8), ("<=", 1), (">", 2), ("<", 3)] {
        if let Some(r) = v.strip_prefix(op) {
            let (a, b) = parse_period(r)?;
            return Some(match f {
                0 => DateRange { min: start(a), max: i64::MAX },
                1 => DateRange { min: i64::MIN, max: end(b) },
                2 => DateRange { min: end(b) + 1, max: i64::MAX },
                _ => DateRange { min: i64::MIN, max: start(a) - 1 },
            });
        }
    }
    let (a, b) = parse_period(&v)?;
    Some(DateRange { min: start(a), max: end(b) })
}

fn is_absolute_path(p: &str) -> bool {
    let b = p.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
        || (b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
        || p.starts_with("\\\\")
}

fn push_ext(exts: &mut Vec<Vec<u8>>, v: &str) {
    for e in v.split([',', ';', '|']) {
        let e = e.trim().trim_start_matches("*.").trim_start_matches('.');
        if !e.is_empty() {
            let f = fold(e).into_bytes();
            if !exts.contains(&f) {
                exts.push(f);
            }
        }
    }
}

/// Parses a raw query string.
pub fn parse(raw: &str, ctx: &ParseContext) -> Query {
    // Bound the work done on pathological input.
    let raw = if raw.len() > 1024 {
        let mut cut = 1024;
        while !raw.is_char_boundary(cut) {
            cut -= 1;
        }
        &raw[..cut]
    } else {
        raw
    };
    let mut q = Query { raw: raw.to_string(), ..Default::default() };
    let trimmed = raw.trim_start();
    if let Some(rest) = trimmed.strip_prefix('=') {
        q.calc_only = true;
        q.calc_text = rest.trim().to_string();
        return q;
    }
    q.calc_text = raw.trim().to_string();

    for tok in tokenize(raw) {
        if q.terms.len() + q.path_terms.len() + q.excludes.len() >= 16 {
            break;
        }
        match tok.key.as_deref() {
            None => {
                let text = tok.text;
                if text.is_empty() {
                    continue;
                }
                if !tok.quoted && text.len() > 1 && text.starts_with('!') {
                    let f = fold(&text[1..]);
                    if !f.is_empty() {
                        q.excludes.push(Term::new(&f, true));
                    }
                    continue;
                }
                if !tok.quoted
                    && let Some(e) = text.strip_prefix("*.")
                    && !e.is_empty()
                    && !e.contains(['*', '?'])
                {
                    push_ext(&mut q.exts, e);
                    continue;
                }
                let f = fold(&text);
                if !f.is_empty() {
                    q.terms.push(Term::new(&f, tok.quoted));
                }
            }
            Some(key) => {
                let v = tok.text.trim().to_string();
                if v.is_empty() && !matches!(key, "app") {
                    q.errors.push(QueryError::EmptyFilter(format!("{key}:")));
                    continue;
                }
                match key {
                    "ext" => push_ext(&mut q.exts, &v),
                    "type" | "kind" => match Kind::parse(&v.to_ascii_lowercase()) {
                        Some(k) => q.kind = k,
                        None => q.errors.push(QueryError::UnknownType(v)),
                    },
                    "app" => {
                        q.kind = Kind::App;
                        let f = fold(&v);
                        if !f.is_empty() {
                            q.terms.push(Term::new(&f, tok.quoted));
                        }
                    }
                    "path" => {
                        let f = fold(&v);
                        q.path_terms.push(Term::new(&f, true));
                    }
                    "in" => {
                        if is_absolute_path(&v) {
                            let mut p = v.replace('/', "\\");
                            while p.len() > 3 && p.ends_with('\\') {
                                p.pop();
                            }
                            if p.len() == 2 {
                                p.push('\\');
                            }
                            q.in_dirs.push(p);
                        } else {
                            q.errors.push(QueryError::InvalidFolder(v));
                        }
                    }
                    "size" => match parse_size_filter(&v) {
                        Some(r) => q.size = Some(r),
                        None => q.errors.push(QueryError::InvalidSize(v)),
                    },
                    "date" | "modified" | "dm" => match parse_date_filter(&v, ctx) {
                        Some(r) => q.date = Some(r),
                        None => q.errors.push(QueryError::InvalidDate(v)),
                    },
                    "content" => q.content = Some(v),
                    _ => {
                        if let Some((_, engine)) = WEB_KEYS.iter().find(|(w, _)| *w == key) {
                            let _ = tok.value_start;
                            q.web = Some(WebQuery { engine: *engine, text: v });
                        }
                    }
                }
            }
        }
    }
    q
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTX: ParseContext = ParseContext { now: 1_766_000_000, tz_offset: 4 * 3600 };

    fn p(s: &str) -> Query {
        parse(s, &CTX)
    }

    fn terms(q: &Query) -> Vec<String> {
        q.terms.iter().map(|t| String::from_utf8(t.text.clone()).unwrap()).collect()
    }

    #[test]
    fn plain_terms() {
        let q = p("  Rust  Book ");
        assert_eq!(terms(&q), ["rust", "book"]);
        assert!(q.errors.is_empty());
        assert!(!q.has_file_filters());
    }

    #[test]
    fn quoted_and_exclude() {
        let q = p("\"annual report\" !draft");
        assert_eq!(terms(&q), ["annual report"]);
        assert!(q.terms[0].exact);
        assert_eq!(q.excludes.len(), 1);
    }

    #[test]
    fn filters() {
        let q = p("invoice ext:pdf,DOCX type:document size:>1MB date:2024");
        assert_eq!(terms(&q), ["invoice"]);
        assert_eq!(q.exts, vec![b"pdf".to_vec(), b"docx".to_vec()]);
        assert_eq!(q.kind, Kind::Document);
        assert_eq!(q.size, Some(SizeRange { min: 1024 * 1024 + 1, max: u64::MAX }));
        let d = q.date.unwrap();
        assert!(d.min < d.max);
        assert!(q.has_file_filters());
    }

    #[test]
    fn glob_ext() {
        let q = p("*.png holiday");
        assert_eq!(q.exts, vec![b"png".to_vec()]);
        assert_eq!(terms(&q), ["holiday"]);
    }

    #[test]
    fn windows_paths_are_text() {
        let q = p("C:\\Users\\me");
        assert_eq!(terms(&q), ["c:\\users\\me"]);
        let q = p("https://example.com");
        assert_eq!(q.terms.len(), 1);
    }

    #[test]
    fn in_folder() {
        let q = p("in:\"D:\\My Projects\\\" readme");
        assert_eq!(q.in_dirs, vec!["D:\\My Projects".to_string()]);
        let q = p("in:C:");
        assert_eq!(q.in_dirs, vec!["C:\\".to_string()]);
        let q = p("in:relative");
        assert_eq!(q.errors.len(), 1);
    }

    #[test]
    fn web() {
        let q = p("web:rust programming language");
        assert_eq!(q.web, Some(WebQuery { engine: None, text: "rust programming language".into() }));
        let q = p("wiki: Baku");
        assert_eq!(q.web.unwrap().engine, Some("wikipedia"));
    }

    #[test]
    fn calc_prefix() {
        let q = p("= 2+2");
        assert!(q.calc_only);
        assert_eq!(q.calc_text, "2+2");
    }

    #[test]
    fn app_key() {
        let q = p("app:chrome");
        assert_eq!(q.kind, Kind::App);
        assert_eq!(terms(&q), ["chrome"]);
    }

    #[test]
    fn invalid_filters_are_reported() {
        let q = p("x size:>abc date:2024-13 type:banana ext:");
        assert_eq!(q.errors.len(), 4);
        assert_eq!(terms(&q), ["x"]);
    }

    #[test]
    fn sizes() {
        assert_eq!(parse_size("1.5KB"), Some(1536));
        assert_eq!(parse_size("10"), Some(10));
        assert_eq!(parse_size("2 GiB"), Some(2 * 1024 * 1024 * 1024));
        assert_eq!(parse_size("1..2"), None);
        assert_eq!(parse_size_filter("1MB..2MB"), Some(SizeRange { min: 1 << 20, max: 2 << 20 }));
        assert_eq!(parse_size_filter("<1"), Some(SizeRange { min: 0, max: 0 }));
        assert_eq!(parse_size_filter("<0"), None);
        assert_eq!(parse_size_filter("empty"), Some(SizeRange { min: 0, max: 0 }));
    }

    #[test]
    fn dates() {
        let today = parse_date_filter("today", &CTX).unwrap();
        assert!(today.min <= CTX.now && CTX.now - today.min < 86400);
        let y = parse_date_filter("yesterday", &CTX).unwrap();
        assert_eq!(y.max + 1, today.min);
        let d = parse_date_filter("17.05.2024", &CTX).unwrap();
        assert_eq!(d.max - d.min, 86399);
        let r = parse_date_filter("2024-01..2024-03", &CTX).unwrap();
        assert!(r.max > r.min);
        assert!(parse_date_filter("2024-02-30", &CTX).is_none());
        assert!(parse_date_filter("3d", &CTX).is_some());
        assert!(parse_date_filter(">2024-01-01", &CTX).is_some());
        assert!(parse_date_filter("banana", &CTX).is_none());
        // Relative ages with comparators.
        let newer = parse_date_filter("<30d", &CTX).unwrap();
        assert_eq!(newer, parse_date_filter("30d", &CTX).unwrap());
        let older = parse_date_filter(">30d", &CTX).unwrap();
        assert_eq!(older.max + 1, newer.min);
        assert_eq!(older.min, i64::MIN);
        assert!(parse_date_filter("<0d", &CTX).is_none());
        assert!(parse_date_filter(">99999y", &CTX).is_none());
        // A value ending in a multi-byte character is not an age (this
        // panicked: the unit was cut at a byte offset).
        for v in ["həftə", "3ə", "<5ü", "ǅ", ">я"] {
            let _ = parse_date_filter(v, &CTX);
        }
        // Ages whose day count does not fit in 64 bits are invalid, not a panic
        // (debug builds) or a wrapped, arbitrary range (release builds).
        for v in ["99999999999999999y", "9223372036854775807w", ">9223372036854775807m", "<=25269512460274240y", "99999999999999999999d"] {
            assert!(parse_date_filter(v, &CTX).is_none(), "{v}");
        }
    }

    /// Randomised robustness: any mix of words, filters, quotes and
    /// operators parses without panicking, and stays within the limits.
    #[test]
    fn random_queries_never_panic() {
        const PARTS: &[&str] = &[
            "report",
            "Şəkil",
            "İstanbul",
            "ПРИВЕТ",
            "ext:",
            "ext:pdf,docx",
            "type:",
            "type:folder",
            "size:",
            "size:>1mb",
            "size:10kb..",
            "date:",
            "date:2024-02-30",
            "date:<30d",
            "date:>99999999999999999999y",
            "date:2024..",
            "in:",
            "in:\"C:\\Users\"",
            "content:",
            "content:\"x",
            "!",
            "!tmp",
            "\"",
            "\" \"",
            ":",
            "::",
            "=",
            "=2+",
            "g:",
            "google: rust",
            "..",
            "-",
            "*",
            "?",
            "\\\\server\\share",
            "C:\\",
            "\u{0}",
            "\u{feff}",
            "\u{1F600}",
            "a",
            " ",
            "  ",
            "\t",
            "ǅ",
            "ß",
            "ﬁ",
            "9999999999999999999999",
        ];
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for _ in 0..20_000 {
            let n = (next() % 12) as usize;
            let mut text = String::new();
            for _ in 0..n {
                text.push_str(PARTS[(next() % PARTS.len() as u64) as usize]);
                if next() % 3 != 0 {
                    text.push(' ');
                }
            }
            let q = p(&text);
            assert!(q.terms.len() + q.path_terms.len() + q.excludes.len() <= 16, "{text:?}");
            assert!(q.raw.len() <= 1024);
            let _ = q.joined_terms();
        }
    }

    #[test]
    fn long_and_weird_input_is_bounded() {
        let long = "ä".repeat(5000);
        let q = p(&long);
        assert!(q.raw.len() <= 1024);
        let q = p(&"a ".repeat(100));
        assert!(q.terms.len() <= 16);
        let _ = p("\"unterminated");
        let _ = p(":::");
        let _ = p("ext:\"\"");
    }
}
