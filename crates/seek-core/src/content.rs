//! Opt-in search inside text files (`content:word`).
//!
//! Nothing is indexed or stored: when the user asks, candidate files from
//! the name index (filtered by extension, folder, size and date) are read
//! one by one, within strict limits on file size, total bytes and time,
//! and the search stops as soon as a newer query arrives.

use std::io::Read;
use std::path::Path;

use memchr::memmem;

use crate::fold::fold;

/// What to look for.
#[derive(Clone, Debug)]
pub struct Needle {
    ascii_lower: Option<Vec<u8>>,
    folded: String,
}

impl Needle {
    pub fn new(word: &str) -> Option<Needle> {
        let w = word.trim();
        if w.is_empty() {
            return None;
        }
        let ascii_lower = w.is_ascii().then(|| w.to_ascii_lowercase().into_bytes());
        Some(Needle { ascii_lower, folded: fold(w) })
    }
}

/// Limits for one query.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_file_bytes: u64,
    pub max_total_bytes: u64,
    pub max_files: usize,
    pub max_millis: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_file_bytes: 1 << 20, max_total_bytes: 256 << 20, max_files: 5000, max_millis: 1500 }
    }
}

/// Result of checking one file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    Match,
    NoMatch,
    /// Binary, too large, or unreadable (e.g. access denied).
    Skipped,
}

fn decode_utf16(b: &[u8], be: bool) -> String {
    let units: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| if be { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) }).collect();
    String::from_utf16_lossy(&units)
}

/// Checks text `bytes` for the needle (UTF-8, or UTF-16 with a BOM).
pub fn bytes_contain(bytes: &[u8], n: &Needle) -> Check {
    let text_owned;
    let text: &[u8] = if bytes.starts_with(&[0xFF, 0xFE]) {
        text_owned = decode_utf16(&bytes[2..], false).into_bytes();
        &text_owned
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        text_owned = decode_utf16(&bytes[2..], true).into_bytes();
        &text_owned
    } else {
        let head = &bytes[..bytes.len().min(4096)];
        if memchr::memchr(0, head).is_some() {
            return Check::Skipped; // binary
        }
        bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes)
    };
    let found = match &n.ascii_lower {
        Some(lower) => {
            // ASCII needle: compare case-insensitively without decoding.
            let hay: Vec<u8> = text.iter().map(|b| b.to_ascii_lowercase()).collect();
            memmem::find(&hay, lower).is_some()
        }
        None => fold(&String::from_utf8_lossy(text)).contains(&n.folded),
    };
    if found { Check::Match } else { Check::NoMatch }
}

/// Reads `path` (up to `max` bytes) and checks it. Returns the check and
/// the number of bytes read.
pub fn file_contains(path: &Path, n: &Needle, max: u64) -> (Check, u64) {
    if is_placeholder(path) {
        return (Check::Skipped, 0);
    }
    let Ok(f) = std::fs::File::open(path) else { return (Check::Skipped, 0) };
    match f.metadata() {
        Ok(m) if m.is_file() && m.len() <= max => {}
        _ => return (Check::Skipped, 0),
    }
    let mut buf = Vec::new();
    if f.take(max).read_to_end(&mut buf).is_err() {
        return (Check::Skipped, 0);
    }
    let len = buf.len() as u64;
    (bytes_contain(&buf, n), len)
}

/// True for a cloud placeholder (OneDrive and other sync providers) or an
/// offline file, whose content is not on this computer: reading it would
/// download it. Checked from the directory entry, without opening the file.
/// A file whose attributes cannot be read is treated the same way.
#[cfg(windows)]
pub fn is_placeholder(path: &Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_OFFLINE, GetFileAttributesW, INVALID_FILE_ATTRIBUTES};
    const RECALL_ON_OPEN: u32 = 0x0004_0000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
    let w = crate::scan::long_wide(&path.to_string_lossy());
    // SAFETY: `w` is a NUL-terminated UTF-16 path.
    let a = unsafe { GetFileAttributesW(w.as_ptr()) };
    a == INVALID_FILE_ATTRIBUTES || a & (FILE_ATTRIBUTE_OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0
}

#[cfg(not(windows))]
pub fn is_placeholder(_path: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_case_insensitive() {
        let n = Needle::new("Budget").unwrap();
        assert_eq!(bytes_contain(b"the BUDGET for 2025", &n), Check::Match);
        assert_eq!(bytes_contain(b"nothing here", &n), Check::NoMatch);
    }

    #[test]
    fn unicode_and_boms() {
        let n = Needle::new("İstanbul").unwrap();
        assert_eq!(bytes_contain("Trip to istanbul".as_bytes(), &n), Check::Match);
        let n = Needle::new("привет").unwrap();
        assert_eq!(bytes_contain("Он сказал: ПРИВЕТ".as_bytes(), &n), Check::Match);
        let mut utf16 = vec![0xFF, 0xFE];
        for u in "hello World".encode_utf16() {
            utf16.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(bytes_contain(&utf16, &Needle::new("world").unwrap()), Check::Match);
        let bom8 = [&[0xEF, 0xBB, 0xBF][..], b"abc"].concat();
        assert_eq!(bytes_contain(&bom8, &Needle::new("ABC").unwrap()), Check::Match);
    }

    #[test]
    fn binary_is_skipped() {
        let n = Needle::new("abc").unwrap();
        assert_eq!(bytes_contain(b"abc\0\0\0", &n), Check::Skipped);
        assert!(Needle::new("  ").is_none());
    }

    #[test]
    fn file_limits() {
        let dir = std::env::temp_dir().join(format!("seek-content-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.txt");
        std::fs::write(&p, "alpha beta gamma").unwrap();
        let n = Needle::new("beta").unwrap();
        assert_eq!(file_contains(&p, &n, 1024).0, Check::Match);
        assert_eq!(file_contains(&p, &n, 4).0, Check::Skipped);
        assert_eq!(file_contains(&dir.join("missing.txt"), &n, 1024).0, Check::Skipped);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Placeholders (here: a synthetic file marked offline) are never opened.
    #[cfg(windows)]
    #[test]
    fn offline_files_are_not_read() {
        use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_OFFLINE, SetFileAttributesW};
        let dir = std::env::temp_dir().join(format!("seek-offline-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("cloud.txt");
        std::fs::write(&p, "quarterly budget").unwrap();
        let n = Needle::new("budget").unwrap();
        assert_eq!(file_contains(&p, &n, 1024).0, Check::Match);
        let w = crate::scan::wide(&p.to_string_lossy());
        // SAFETY: NUL-terminated path of a file this test created.
        assert_ne!(unsafe { SetFileAttributesW(w.as_ptr(), FILE_ATTRIBUTE_OFFLINE) }, 0);
        assert!(is_placeholder(&p));
        assert_eq!(file_contains(&p, &n, 1024), (Check::Skipped, 0));
        // SAFETY: as above.
        unsafe { SetFileAttributesW(w.as_ptr(), FILE_ATTRIBUTE_NORMAL) };
        assert!(!is_placeholder(&p));
        assert!(is_placeholder(&dir.join("missing.txt")), "unreadable attributes count as not local");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
