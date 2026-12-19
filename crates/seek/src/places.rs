//! Friendly folder paths for result subtitles: `C:\Users\ana\Documents\Tax`
//! reads as `Documents › Tax`, and long paths lose their middle rather than
//! their end. Screen readers and "Copy path" still get the real path.

use std::sync::OnceLock;

use windows_sys::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Videos, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath,
};

use crate::gfx::Text;

/// Separator between path segments.
pub const SEP: &str = " › ";

/// (folder path without trailing backslash, display name)
fn places() -> &'static [(String, String)] {
    static P: OnceLock<Vec<(String, String)>> = OnceLock::new();
    P.get_or_init(|| {
        let mut v = Vec::new();
        for id in [&FOLDERID_Desktop, &FOLDERID_Documents, &FOLDERID_Downloads, &FOLDERID_Music, &FOLDERID_Pictures, &FOLDERID_Videos] {
            let mut p = std::ptr::null_mut();
            // SAFETY: documented call; the returned string is freed with
            // CoTaskMemFree.
            unsafe {
                if SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY as u32, std::ptr::null_mut(), &mut p) >= 0 && !p.is_null() {
                    let s = crate::util::from_wide(std::slice::from_raw_parts(p, (0..).take_while(|&i| *p.add(i) != 0).count()));
                    windows_sys::Win32::System::Com::CoTaskMemFree(p as *const _);
                    if let Some(name) = s.rsplit('\\').next().filter(|n| !n.is_empty()) {
                        v.push((s.trim_end_matches('\\').to_string(), name.to_string()));
                    }
                }
            }
        }
        if let Some(home) = crate::util::profile_dir() {
            let h = home.to_string_lossy().trim_end_matches('\\').to_string();
            if let Some(name) = h.rsplit('\\').next().filter(|n| !n.is_empty()) {
                let name = name.to_string();
                v.push((h, name));
            }
        }
        // Longest prefix first.
        v.sort_by_key(|(p, _)| std::cmp::Reverse(p.len()));
        v
    })
}

/// Splits a folder path into display segments.
pub fn segments(path: &str) -> Vec<String> {
    for (prefix, name) in places() {
        if inside(path, prefix) {
            let mut v = vec![name.clone()];
            v.extend(path[prefix.len()..].split('\\').filter(|s| !s.is_empty()).map(str::to_string));
            return v;
        }
    }
    let rest = path.strip_prefix("\\\\").unwrap_or(path);
    rest.split('\\').filter(|s| !s.is_empty()).map(str::to_string).collect()
}

/// True if `path` is `folder` or inside it (case-insensitive). Slices only
/// at `path`'s own character boundaries, whatever the case mapping does.
fn inside(path: &str, folder: &str) -> bool {
    let n = folder.len();
    path.len() >= n && path.is_char_boundary(n) && path[..n].to_lowercase() == folder.to_lowercase() && (path.len() == n || path.as_bytes()[n] == b'\\')
}

/// The friendliest form of `path` that fits in `max` pixels: all segments,
/// else the first and the last few around an ellipsis. Returns the text
/// and whether it still needs end-ellipsis.
pub fn fit(path: &str, t: &Text, max: i32) -> String {
    let segs = segments(path);
    if segs.is_empty() {
        return path.to_string();
    }
    let join = |v: &[&str]| v.join(SEP);
    let width = |s: &str| t.width(&s.encode_utf16().collect::<Vec<u16>>());
    let all: Vec<&str> = segs.iter().map(String::as_str).collect();
    let full = join(&all);
    if segs.len() <= 2 || width(&full) <= max {
        return full;
    }
    for keep in (1..segs.len() - 1).rev() {
        let mut v = vec![all[0], "…"];
        v.extend_from_slice(&all[segs.len() - keep..]);
        let s = join(&v);
        if width(&s) <= max {
            return s;
        }
    }
    join(&[all[0], "…", all[segs.len() - 1]])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_paths_split_into_segments() {
        assert_eq!(segments("Z:\\Projects\\Seek"), vec!["Z:", "Projects", "Seek"]);
        assert_eq!(segments("\\\\server\\share\\x"), vec!["server", "share", "x"]);
    }

    #[test]
    fn known_folders_use_their_name() {
        if let Some(home) = crate::util::profile_dir() {
            let h = home.to_string_lossy().to_string();
            let leaf = h.rsplit('\\').next().unwrap().to_string();
            assert_eq!(segments(&format!("{h}\\AppData\\Roaming")), vec![leaf.clone(), "AppData".into(), "Roaming".into()]);
            // A folder that merely starts with the profile path is not inside it.
            assert_ne!(segments(&format!("{h}x\\y"))[0], leaf);
        }
    }

    #[test]
    fn case_and_unicode_are_safe() {
        assert!(inside("C:\\USERS\\Ana\\Docs", "C:\\Users\\ana"));
        assert!(!inside("C:\\Users\\anabel", "C:\\Users\\ana"));
        // 'İ' lower-cases to two characters; this must not panic.
        assert!(!inside("C:\\İİ\\x", "C:\\i"));
        assert!(!inside("C:\\İ", "C:\\ii"));
    }
}
