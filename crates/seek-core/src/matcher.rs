//! Text matching and scoring primitives.
//!
//! All functions operate on *folded* bytes (see [`crate::fold`]). Scores are
//! integers so that ordering is deterministic across machines.

use crate::fold::is_separator;
use memchr::memmem;

/// How a term matched a name, from weakest to strongest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MatchClass {
    Typo = 0,
    Fuzzy = 1,
    Substring = 2,
    Acronym = 3,
    WordPrefix = 4,
    Prefix = 5,
    Exact = 6,
}

impl MatchClass {
    /// Base score of the class. See `docs/ARCHITECTURE.md` §6.
    pub const fn base(self) -> i32 {
        match self {
            MatchClass::Exact => 1000,
            MatchClass::Prefix => 800,
            MatchClass::WordPrefix => 650,
            MatchClass::Acronym => 600,
            MatchClass::Substring => 450,
            MatchClass::Fuzzy => 200,
            MatchClass::Typo => 150,
        }
    }
}

/// A folded query term with precomputed search structures.
#[derive(Clone)]
pub struct Term {
    /// Folded bytes of the term.
    pub text: Vec<u8>,
    finder: memmem::Finder<'static>,
    /// True for quoted terms: no fuzzy or typo matching.
    pub exact: bool,
}

impl std::fmt::Debug for Term {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Term").field("text", &String::from_utf8_lossy(&self.text)).field("exact", &self.exact).finish()
    }
}

impl PartialEq for Term {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text && self.exact == other.exact
    }
}

impl Term {
    /// Builds a term from already-folded text.
    pub fn new(folded: &str, exact: bool) -> Self {
        let text = folded.as_bytes().to_vec();
        let finder = memmem::Finder::new(&text).into_owned();
        Term { text, finder, exact }
    }

    /// Byte length of the term.
    #[inline]
    pub fn len(&self) -> usize {
        self.text.len()
    }

    /// True if the term is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// First occurrence of the term in `hay`.
    #[inline]
    pub fn find(&self, hay: &[u8]) -> Option<usize> {
        self.finder.find(hay)
    }

    /// True if the term occurs in `hay`.
    #[inline]
    pub fn is_in(&self, hay: &[u8]) -> bool {
        self.finder.find(hay).is_some()
    }

    /// The underlying finder (for arena scans).
    #[inline]
    pub fn finder(&self) -> &memmem::Finder<'static> {
        &self.finder
    }
}

/// Result of matching one term against one name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NameMatch {
    pub class: MatchClass,
    /// Score including in-class adjustments.
    pub score: i32,
    /// Byte position in the folded name (for highlighting), if contiguous.
    pub pos: u32,
    /// Byte length of the contiguous match (0 for fuzzy/typo).
    pub len: u32,
}

/// True if folded position `pos` starts a word. `orig` is the display name;
/// when it is ASCII its byte positions equal the folded positions, which lets
/// camelCase boundaries count as word starts.
#[inline]
pub fn is_word_start(name: &[u8], orig: &[u8], pos: usize) -> bool {
    if pos == 0 {
        return true;
    }
    let prev = name[pos - 1];
    if is_separator(prev) {
        return true;
    }
    let cur = name[pos];
    if prev.is_ascii_digit() != cur.is_ascii_digit() && cur.is_ascii_alphanumeric() && prev.is_ascii_alphanumeric() {
        return true;
    }
    if orig.len() == name.len() && pos < orig.len() {
        let (p, c) = (orig[pos - 1], orig[pos]);
        if c.is_ascii_uppercase() && p.is_ascii_lowercase() {
            return true;
        }
    }
    false
}

/// Position where the extension starts (index of the last '.'), or the
/// full length if the name has no extension. A leading dot (".gitignore")
/// is not treated as an extension separator.
#[inline]
pub fn stem_end(name: &[u8]) -> usize {
    match memchr::memrchr(b'.', name) {
        Some(p) if p > 0 => p,
        _ => name.len(),
    }
}

/// In-class adjustment shared by contiguous matches: earlier positions and
/// higher coverage of the name score better.
#[inline]
fn adjust(pos: usize, term_len: usize, name_len: usize) -> i32 {
    let coverage = (term_len * 100 / name_len.max(1)) as i32; // 0..=100
    let pos_pen = pos.min(40) as i32;
    let len_pen = (name_len.min(120) / 4) as i32;
    coverage / 2 - pos_pen - len_pen
}

/// Matches a contiguous term against a folded name.
///
/// * `name` — folded name bytes.
/// * `orig` — display name bytes (only used for camelCase detection).
/// * `is_file` — if true, the name without extension also counts as exact.
pub fn match_contiguous(name: &[u8], orig: &[u8], term: &Term, is_file: bool) -> Option<NameMatch> {
    let t = &term.text;
    if t.is_empty() || t.len() > name.len() {
        return None;
    }
    let first = term.find(name)?;
    let tl = t.len();
    let nl = name.len();
    if first == 0 {
        if nl == tl {
            return Some(NameMatch { class: MatchClass::Exact, score: MatchClass::Exact.base() + 50, pos: 0, len: tl as u32 });
        }
        if is_file && stem_end(name) == tl {
            return Some(NameMatch { class: MatchClass::Exact, score: MatchClass::Exact.base(), pos: 0, len: tl as u32 });
        }
        let score = MatchClass::Prefix.base() + adjust(0, tl, nl);
        return Some(NameMatch { class: MatchClass::Prefix, score, pos: 0, len: tl as u32 });
    }
    // Look for an occurrence at a word start.
    let mut p = first;
    loop {
        if is_word_start(name, orig, p) {
            let score = MatchClass::WordPrefix.base() + adjust(p, tl, nl);
            return Some(NameMatch { class: MatchClass::WordPrefix, score, pos: p as u32, len: tl as u32 });
        }
        match term.find(&name[p + 1..]) {
            Some(q) => p = p + 1 + q,
            None => break,
        }
    }
    let score = MatchClass::Substring.base() + adjust(first, tl, nl);
    Some(NameMatch { class: MatchClass::Substring, score, pos: first as u32, len: tl as u32 })
}

/// Initials of the words in a folded name (first byte of each word).
pub fn initials(name: &[u8], orig: &[u8], out: &mut Vec<u8>) {
    out.clear();
    for i in 0..name.len() {
        let b = name[i];
        if !is_separator(b) && is_word_start(name, orig, i) {
            out.push(b);
        }
    }
}

/// Acronym match: the term equals the leading initials of the name
/// ("vsc" → "Visual Studio Code").
pub fn match_acronym(name: &[u8], orig: &[u8], term: &Term, scratch: &mut Vec<u8>) -> Option<NameMatch> {
    let t = &term.text;
    if t.len() < 2 || t.len() > 16 || term.exact {
        return None;
    }
    initials(name, orig, scratch);
    if scratch.len() < t.len() || !scratch.starts_with(t) {
        return None;
    }
    let extra = (scratch.len() - t.len()) as i32;
    Some(NameMatch { class: MatchClass::Acronym, score: MatchClass::Acronym.base() - extra * 15 - (name.len().min(120) / 4) as i32, pos: 0, len: 0 })
}

/// Fuzzy subsequence match (all term bytes appear in order). Returns a score
/// in the fuzzy class band (200..=400) or `None`.
pub fn match_fuzzy(name: &[u8], orig: &[u8], term: &Term) -> Option<NameMatch> {
    let t = &term.text;
    if t.len() < 2 || term.exact || t.len() > name.len() {
        return None;
    }
    // Forward pass: find the end of the first complete subsequence.
    let mut ti = 0;
    let mut end = 0;
    for (i, &b) in name.iter().enumerate() {
        if b == t[ti] {
            ti += 1;
            if ti == t.len() {
                end = i;
                break;
            }
        }
    }
    if ti < t.len() {
        return None;
    }
    // Backward pass: tighten the start.
    let mut ti = t.len();
    let mut start = end;
    let mut i = end as isize;
    while i >= 0 {
        if name[i as usize] == t[ti - 1] {
            ti -= 1;
            if ti == 0 {
                start = i as usize;
                break;
            }
        }
        i -= 1;
    }
    // Score the window greedily.
    let mut score = 0i32;
    let mut ti = 0;
    let mut prev_match: Option<usize> = None;
    for (i, &nb) in name.iter().enumerate().take(end + 1).skip(start) {
        if ti < t.len() && nb == t[ti] {
            score += 10;
            if is_word_start(name, orig, i) {
                score += 8;
            }
            if let Some(p) = prev_match {
                if p + 1 == i {
                    score += 6;
                } else {
                    let gap = (i - p - 1) as i32;
                    score -= 3 + gap.min(10);
                }
            }
            prev_match = Some(i);
            ti += 1;
        }
    }
    let max = t.len() as i32 * 24;
    let norm = (score.max(0) * 200 / max.max(1)).clamp(0, 200);
    // Penalise long names and late starts a little.
    let s = MatchClass::Fuzzy.base() + norm - (start.min(30) as i32) - (name.len().min(120) / 6) as i32;
    if norm < 40 {
        return None;
    }
    Some(NameMatch { class: MatchClass::Fuzzy, score: s, pos: start as u32, len: 0 })
}

/// Bit-parallel approximate substring matcher (Myers 1999, with Hyyrö's
/// 2003 extension for adjacent transpositions).
///
/// Computes the minimum *optimal string alignment* distance (insertions,
/// deletions, substitutions and swaps of two adjacent bytes, each costing 1)
/// between the pattern and any substring of a text, in O(text length) for
/// patterns of up to 64 bytes.
#[derive(Clone)]
pub struct Myers {
    peq: Box<[u64; 256]>,
    m: u32,
}

impl std::fmt::Debug for Myers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Myers").field("m", &self.m).finish()
    }
}

impl Myers {
    /// Prepares a pattern. Returns `None` for empty or over-long patterns.
    pub fn new(pattern: &[u8]) -> Option<Self> {
        if pattern.is_empty() || pattern.len() > 64 {
            return None;
        }
        let mut peq = Box::new([0u64; 256]);
        for (i, &b) in pattern.iter().enumerate() {
            peq[b as usize] |= 1u64 << i;
        }
        Some(Myers { peq, m: pattern.len() as u32 })
    }

    /// Pattern length.
    pub fn len(&self) -> u32 {
        self.m
    }

    /// True if the pattern is empty (never, by construction).
    pub fn is_empty(&self) -> bool {
        self.m == 0
    }

    /// Minimum distance of the pattern to any substring of `text`.
    pub fn distance(&self, text: &[u8]) -> u32 {
        let m = self.m;
        let sh = m - 1;
        let mut vp: u64 = if m == 64 { !0 } else { (1u64 << m) - 1 };
        let mut vn: u64 = 0;
        let mut d0_prev: u64 = 0;
        let mut pm_prev: u64 = 0;
        let mut score = m;
        let mut best = m;
        for &c in text {
            let pm = self.peq[c as usize];
            let tr = (((!d0_prev) & pm) << 1) & pm_prev;
            let d0 = (((pm & vp).wrapping_add(vp)) ^ vp) | pm | vn | tr;
            let mut hp = vn | !(d0 | vp);
            let mut hn = d0 & vp;
            // Branch-free (hp and hn are never both set): the branches of
            // a naive update mispredict on almost every byte of real names.
            score = (score + ((hp >> sh) & 1) as u32).wrapping_sub(((hn >> sh) & 1) as u32);
            hp <<= 1;
            hn <<= 1;
            vp = hn | !(d0 | hp);
            vn = d0 & hp;
            d0_prev = d0;
            pm_prev = pm;
            best = best.min(score);
        }
        best
    }
}

/// Maximum edit distance tolerated for a term of `len` bytes.
#[inline]
pub fn typo_budget(len: usize) -> u32 {
    match len {
        0..=3 => 0,
        4..=6 => 1,
        _ => 2,
    }
}

/// Typo-tolerant match using a prepared [`Myers`] matcher.
pub fn match_typo(name: &[u8], myers: &Myers, term: &Term) -> Option<NameMatch> {
    if term.exact {
        return None;
    }
    let budget = typo_budget(term.len());
    if budget == 0 || name.len() + 1 < term.len() {
        return None;
    }
    let d = myers.distance(name);
    if d == 0 || d > budget {
        // d == 0 would be a contiguous match handled elsewhere.
        return None;
    }
    let score = MatchClass::Typo.base() + 140 - (d as i32 - 1) * 90 - (name.len().min(120) / 4) as i32;
    Some(NameMatch { class: MatchClass::Typo, score, pos: 0, len: 0 })
}

/// Full name matching used for small candidate sets (applications,
/// settings, commands): contiguous, acronym, fuzzy, then typo.
pub fn match_best(name: &[u8], orig: &[u8], term: &Term, myers: Option<&Myers>, fuzzy: bool, is_file: bool, scratch: &mut Vec<u8>) -> Option<NameMatch> {
    if let Some(m) = match_contiguous(name, orig, term, is_file) {
        if m.class >= MatchClass::WordPrefix {
            return Some(m);
        }
        // A substring hit may still be beaten by an acronym hit.
        if fuzzy && let Some(a) = match_acronym(name, orig, term, scratch) {
            return Some(if a.score > m.score { a } else { m });
        }
        return Some(m);
    }
    if !fuzzy {
        return None;
    }
    if let Some(a) = match_acronym(name, orig, term, scratch) {
        return Some(a);
    }
    if let Some(f) = match_fuzzy(name, orig, term) {
        return Some(f);
    }
    myers.and_then(|my| match_typo(name, my, term))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fold::fold;

    fn t(s: &str) -> Term {
        Term::new(&fold(s), false)
    }

    fn m(name: &str, term: &str) -> Option<NameMatch> {
        let f = fold(name);
        match_contiguous(f.as_bytes(), name.as_bytes(), &t(term), true)
    }

    #[test]
    fn classes() {
        assert_eq!(m("notes.txt", "notes").unwrap().class, MatchClass::Exact);
        assert_eq!(m("Notes", "notes").unwrap().class, MatchClass::Exact);
        assert_eq!(m("notes-2024.txt", "notes").unwrap().class, MatchClass::Prefix);
        assert_eq!(m("my notes.txt", "notes").unwrap().class, MatchClass::WordPrefix);
        assert_eq!(m("MyNotes.txt", "notes").unwrap().class, MatchClass::WordPrefix);
        assert_eq!(m("footnotes.txt", "notes").unwrap().class, MatchClass::Substring);
        assert!(m("readme.md", "notes").is_none());
    }

    #[test]
    fn exact_beats_prefix_beats_substring() {
        let a = m("report", "report").unwrap().score;
        let b = m("report-final", "report").unwrap().score;
        let c = m("annual report", "report").unwrap().score;
        let d = m("unreported", "report").unwrap().score;
        assert!(a > b && b > c && c > d, "{a} {b} {c} {d}");
    }

    #[test]
    fn acronym() {
        let name = "Visual Studio Code";
        let f = fold(name);
        let mut s = Vec::new();
        let r = match_acronym(f.as_bytes(), name.as_bytes(), &t("vsc"), &mut s).unwrap();
        assert_eq!(r.class, MatchClass::Acronym);
        assert!(match_acronym(f.as_bytes(), name.as_bytes(), &t("vx"), &mut s).is_none());
    }

    #[test]
    fn fuzzy() {
        let name = "PowerShell ISE";
        let f = fold(name);
        assert!(match_fuzzy(f.as_bytes(), name.as_bytes(), &t("pwsh")).is_some());
        assert!(match_fuzzy(f.as_bytes(), name.as_bytes(), &t("zzz")).is_none());
    }

    #[test]
    fn myers_distance() {
        let my = Myers::new(b"notepad").unwrap();
        assert_eq!(my.distance(b"notepad++"), 0);
        assert_eq!(my.distance(b"my notpad file"), 1);
        assert_eq!(my.distance(b"notpead"), 1); // one adjacent swap
        assert_eq!(my.distance(b"ntoepda"), 2);
        assert!(my.distance(b"calculator") > 2);
        let my = Myers::new(b"a").unwrap();
        assert_eq!(my.distance(b"bbb"), 1);
        assert_eq!(my.distance(b""), 1);
    }

    #[test]
    fn myers_matches_naive() {
        // Cross-check against a naive semi-global DP on pseudo-random input.
        // Semi-global optimal string alignment distance: d[i][j] is the
        // distance of p[..i] to the best substring of t ending at j.
        fn naive(p: &[u8], t: &[u8]) -> u32 {
            let (m, n) = (p.len(), t.len());
            let mut d = vec![vec![0u32; n + 1]; m + 1];
            for (i, row) in d.iter_mut().enumerate() {
                row[0] = i as u32;
            }
            for i in 1..=m {
                for j in 1..=n {
                    let cost = u32::from(p[i - 1] != t[j - 1]);
                    let mut v = (d[i - 1][j - 1] + cost).min(d[i - 1][j] + 1).min(d[i][j - 1] + 1);
                    if i > 1 && j > 1 && p[i - 1] == t[j - 2] && p[i - 2] == t[j - 1] {
                        v = v.min(d[i - 2][j - 2] + 1);
                    }
                    d[i][j] = v;
                }
            }
            (0..=n).map(|j| d[m][j]).min().unwrap_or(m as u32)
        }
        let mut seed = 0x9E3779B97F4A7C15u64;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..2000 {
            let pl = 1 + (rnd() % 12) as usize;
            let tl = (rnd() % 30) as usize;
            let p: Vec<u8> = (0..pl).map(|_| b'a' + (rnd() % 4) as u8).collect();
            let tx: Vec<u8> = (0..tl).map(|_| b'a' + (rnd() % 4) as u8).collect();
            assert_eq!(Myers::new(&p).unwrap().distance(&tx), naive(&p, &tx), "{p:?} {tx:?}");
        }
        // Swapped neighbours cost one edit.
        assert_eq!(Myers::new(b"budegt").unwrap().distance(b"budget.xlsx"), 1);
        assert_eq!(Myers::new(b"teh").unwrap().distance(b"the"), 1);
    }

    #[test]
    fn stem() {
        assert_eq!(stem_end(b"a.txt"), 1);
        assert_eq!(stem_end(b".gitignore"), 10);
        assert_eq!(stem_end(b"noext"), 5);
    }
}
