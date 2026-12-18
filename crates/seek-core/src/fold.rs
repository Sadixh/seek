//! Search normalisation ("folding").
//!
//! Every name in the index and every query term is folded with the same
//! function so that matching is case-, accent- and width-insensitive:
//!
//! * ASCII is lower-cased.
//! * Latin letters with diacritics map to their base letters
//!   (`é → e`, `ş → s`, `ç → c`, `ğ → g`, `ö → o`, `ü → u`, `ə → e`).
//! * Turkish/Azerbaijani `İ` and `ı` both fold to `i`.
//! * Cyrillic `ё` folds to `е`; Greek tonos/dialytika are removed and final
//!   sigma becomes `σ`.
//! * Full-width ASCII forms (U+FF01–U+FF5E) are narrowed.
//! * Combining marks are dropped.
//! * Everything else is lower-cased with Unicode's default case mapping.
//!
//! Folding never inserts a NUL byte, so NUL can be used as a separator in
//! the index arena.

/// Returns true for combining marks that folding drops.
#[inline]
fn is_combining(c: char) -> bool {
    matches!(c as u32,
        0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

/// Maps a single (already lower- or upper-case) character with a diacritic
/// to its folded base form. Returns `None` when the character has no special
/// mapping.
fn special(c: char) -> Option<&'static str> {
    let s = match c as u32 {
        // Latin-1 Supplement
        0xC0..=0xC5 | 0xE0..=0xE5 => "a",
        0xC6 | 0xE6 => "ae",
        0xC7 | 0xE7 => "c",
        0xC8..=0xCB | 0xE8..=0xEB => "e",
        0xCC..=0xCF | 0xEC..=0xEF => "i",
        0xD0 | 0xF0 => "d",
        0xD1 | 0xF1 => "n",
        0xD2..=0xD6 | 0xD8 | 0xF2..=0xF6 | 0xF8 => "o",
        0xD9..=0xDC | 0xF9..=0xFC => "u",
        0xDD | 0xFD | 0xFF => "y",
        0xDE | 0xFE => "th",
        0xDF => "ss",
        // Latin Extended-A
        0x100..=0x105 => "a",
        0x106..=0x10D => "c",
        0x10E..=0x111 => "d",
        0x112..=0x11B => "e",
        0x11C..=0x123 => "g",
        0x124..=0x127 => "h",
        0x128..=0x131 => "i",
        0x132 | 0x133 => "ij",
        0x134 | 0x135 => "j",
        0x136..=0x138 => "k",
        0x139..=0x142 => "l",
        0x143..=0x14B => "n",
        0x14C..=0x151 => "o",
        0x152 | 0x153 => "oe",
        0x154..=0x159 => "r",
        0x15A..=0x161 => "s",
        0x162..=0x167 => "t",
        0x168..=0x173 => "u",
        0x174 | 0x175 => "w",
        0x176..=0x178 => "y",
        0x179..=0x17E => "z",
        0x17F => "s",
        // Latin Extended-B (selected)
        0x180..=0x183 => "b",
        0x187 | 0x188 => "c",
        0x189..=0x18C => "d",
        0x18E | 0x18F | 0x190 | 0x1DD | 0x259 | 0x25B => "e",
        0x191 | 0x192 => "f",
        0x193 => "g",
        0x197 | 0x1CF | 0x1D0 => "i",
        0x198 | 0x199 => "k",
        0x19A => "l",
        0x19D | 0x19E => "n",
        0x19F..=0x1A1 | 0x1D1 | 0x1D2 | 0x1EA..=0x1ED => "o",
        0x1AF | 0x1B0 | 0x1D3..=0x1DC => "u",
        0x1B5 | 0x1B6 => "z",
        0x1CD | 0x1CE | 0x1DE..=0x1E1 => "a",
        0x1E6 | 0x1E7 | 0x1F4 | 0x1F5 => "g",
        0x1E8 | 0x1E9 => "k",
        0x1F8 | 0x1F9 => "n",
        0x200..=0x203 => "a",
        0x204..=0x207 => "e",
        0x208..=0x20B => "i",
        0x20C..=0x20F | 0x22A..=0x231 => "o",
        0x210..=0x213 => "r",
        0x214..=0x217 => "u",
        0x218 | 0x219 => "s",
        0x21A | 0x21B => "t",
        0x21E | 0x21F => "h",
        0x226 | 0x227 => "a",
        0x228 | 0x229 => "e",
        0x232 | 0x233 => "y",
        // Latin Extended Additional: Vietnamese block
        0x1EA0..=0x1EB7 => "a",
        0x1EB8..=0x1EC7 => "e",
        0x1EC8..=0x1ECB => "i",
        0x1ECC..=0x1EE3 => "o",
        0x1EE4..=0x1EF1 => "u",
        0x1EF2..=0x1EF9 => "y",
        0x1E9E => "ss",
        // Greek with tonos / dialytika
        0x386 | 0x3AC => "α",
        0x388 | 0x3AD => "ε",
        0x389 | 0x3AE => "η",
        0x38A | 0x3AA | 0x3AF | 0x3CA | 0x390 => "ι",
        0x38C | 0x3CC => "ο",
        0x38E | 0x3AB | 0x3CD | 0x3CB | 0x3B0 => "υ",
        0x38F | 0x3CE => "ω",
        0x3C2 => "σ",
        // Cyrillic
        0x401 | 0x451 => "е",
        _ => return None,
    };
    Some(s)
}

/// Appends the folded form of `c` to `out`.
#[inline]
pub fn fold_char_into(c: char, out: &mut String) {
    if c.is_ascii() {
        out.push(c.to_ascii_lowercase());
        return;
    }
    let cp = c as u32;
    if (0xFF01..=0xFF5E).contains(&cp) {
        // Full-width ASCII.
        if let Some(n) = char::from_u32(cp - 0xFEE0) {
            out.push(n.to_ascii_lowercase());
        }
        return;
    }
    if cp == 0x3000 {
        out.push(' ');
        return;
    }
    if is_combining(c) {
        return;
    }
    if let Some(s) = special(c) {
        out.push_str(s);
        return;
    }
    for l in c.to_lowercase() {
        if is_combining(l) {
            continue;
        }
        if let Some(s) = special(l) {
            out.push_str(s);
        } else if l != '\0' {
            out.push(l);
        }
    }
}

/// Folds `s` into `out` (which is cleared first).
pub fn fold_into(s: &str, out: &mut String) {
    out.clear();
    if s.is_ascii() {
        out.reserve(s.len());
        for b in s.bytes() {
            if b != 0 {
                out.push(b.to_ascii_lowercase() as char);
            }
        }
        return;
    }
    out.reserve(s.len() + 4);
    for c in s.chars() {
        if c != '\0' {
            fold_char_into(c, out);
        }
    }
}

/// Returns the folded form of `s`.
pub fn fold(s: &str) -> String {
    let mut out = String::new();
    fold_into(s, &mut out);
    out
}

/// Folds `s` and also returns, for every byte of the folded output, the byte
/// offset in `s` of the character it came from. Used to map match positions
/// back onto display text for highlighting.
pub fn fold_with_map(s: &str) -> (String, Vec<u32>) {
    let mut out = String::with_capacity(s.len());
    let mut map = Vec::with_capacity(s.len());
    let mut tmp = String::new();
    for (i, c) in s.char_indices() {
        if c == '\0' {
            continue;
        }
        tmp.clear();
        fold_char_into(c, &mut tmp);
        out.push_str(&tmp);
        map.extend(std::iter::repeat_n(i as u32, tmp.len()));
    }
    (out, map)
}

/// Converts a highlight range over folded bytes into a range over the
/// original string, using a map from [`fold_with_map`].
pub fn map_range(original: &str, map: &[u32], start: usize, end: usize) -> Option<(usize, usize)> {
    if start >= end || end > map.len() {
        return None;
    }
    let s = map[start] as usize;
    let last = map[end - 1] as usize;
    let e = last + original[last..].chars().next().map_or(1, char::len_utf8);
    Some((s, e))
}

/// True if `b` separates words in a folded name.
#[inline]
pub fn is_separator(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'_'
            | b'-'
            | b'.'
            | b'('
            | b')'
            | b'['
            | b']'
            | b'{'
            | b'}'
            | b'+'
            | b','
            | b';'
            | b'\''
            | b'!'
            | b'@'
            | b'#'
            | b'$'
            | b'%'
            | b'^'
            | b'&'
            | b'~'
            | b'='
            | b'\\'
            | b'/'
            | b':'
    )
}

/// Replaces characters that can disguise a file name when displayed
/// (bidirectional overrides, isolates, zero-width joiners and C0/C1 control
/// characters) with visible placeholders. Returns `None` if `s` is clean.
pub fn sanitize_display(s: &str) -> Option<String> {
    let bad = |c: char| {
        let cp = c as u32;
        cp < 0x20
            || (0x7F..=0x9F).contains(&cp)
            || (0x200B..=0x200F).contains(&cp)
            || (0x202A..=0x202E).contains(&cp)
            || (0x2066..=0x2069).contains(&cp)
            || cp == 0xFEFF
    };
    if !s.chars().any(bad) {
        return None;
    }
    Some(s.chars().map(|c| if bad(c) { '\u{FFFD}' } else { c }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii() {
        assert_eq!(fold("Hello World.TXT"), "hello world.txt");
        assert_eq!(fold(""), "");
    }

    #[test]
    fn azerbaijani_and_turkish() {
        assert_eq!(fold("Şəkil"), "sekil");
        assert_eq!(fold("İSTANBUL"), "istanbul");
        assert_eq!(fold("ılık"), "ilik");
        assert_eq!(fold("Ağaç Çiçək Göl Üzüm Öyrən"), "agac cicek gol uzum oyren");
        assert_eq!(fold("Bakı"), "baki");
    }

    #[test]
    fn cyrillic_and_greek() {
        assert_eq!(fold("Ёлка ПРИВЕТ"), "елка привет");
        assert_eq!(fold("Άλφα Ωμέγα"), "αλφα ωμεγα");
        assert_eq!(fold("ΟΔΟΣ"), "οδοσ");
        assert_eq!(fold("οδος"), "οδοσ");
    }

    #[test]
    fn combining_and_width() {
        assert_eq!(fold("Cafe\u{301}"), "cafe");
        assert_eq!(fold("Ｒｅａｄｍｅ"), "readme");
        assert_eq!(fold("Straße"), "strasse");
    }

    #[test]
    fn never_emits_nul() {
        assert!(!fold("a\0b").contains('\0'));
    }

    #[test]
    fn map_back() {
        let s = "Şəkil-ÇOX.png";
        let (f, map) = fold_with_map(s);
        assert_eq!(f, "sekil-cox.png");
        let p = f.find("cox").unwrap();
        let (a, b) = map_range(s, &map, p, p + 3).unwrap();
        assert_eq!(&s[a..b], "ÇOX");
    }

    #[test]
    fn sanitize() {
        assert_eq!(sanitize_display("plain.txt"), None);
        assert_eq!(sanitize_display("invoice\u{202E}fdp.exe").as_deref(), Some("invoice\u{FFFD}fdp.exe"));
    }
}
