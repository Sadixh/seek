//! What Seek never indexes, lists or reads, whatever the settings say:
//!
//! * folders: Windows credential stores and key material, the profiles of
//!   installed browsers and the usual folders of command-line credentials;
//! * files, by name, wherever they are: the password, cookie and key
//!   databases of Chromium- and Firefox-based browsers (also those embedded
//!   in other apps), SSH private keys and similar credential files.
//!
//! Both are applied to the scanner and the watcher, to index roots, to
//! typed-path browsing and to history.

use crate::index::segment::names_equal;

/// Bump when the lists change. It is part of the index configuration hash,
/// so an index built with an older list is discarded and rebuilt.
pub const VERSION: u32 = 2;

/// Under `%APPDATA%` (Roaming).
const ROAMING: &[&str] = &[
    "Microsoft\\Credentials",
    "Microsoft\\Crypto",
    "Microsoft\\Protect",
    "Microsoft\\SystemCertificates",
    "Microsoft\\Vault",
    "Mozilla\\Firefox\\Profiles",
    "Thunderbird\\Profiles",
    "Opera Software",
    "gcloud",
];

/// Under `%LOCALAPPDATA%`.
const LOCAL: &[&str] = &[
    "Microsoft\\Credentials",
    "Microsoft\\Vault",
    "Microsoft\\IdentityCache",
    "Microsoft\\TokenBroker",
    "Microsoft\\Windows\\WebCache",
    "Microsoft\\Edge\\User Data",
    "Google\\Chrome\\User Data",
    "Google\\Chrome Beta\\User Data",
    "Google\\Chrome SxS\\User Data",
    "Chromium\\User Data",
    "BraveSoftware\\Brave-Browser\\User Data",
    "Vivaldi\\User Data",
    "Yandex\\YandexBrowser\\User Data",
    "Mozilla\\Firefox\\Profiles",
];

/// Under `%USERPROFILE%`.
const PROFILE: &[&str] = &[".ssh", ".gnupg", ".aws", ".azure", ".kube", ".docker"];

/// Under `%PROGRAMDATA%`.
const MACHINE: &[&str] = &["Microsoft\\Crypto", "Microsoft\\Vault"];

/// Credential files, compared case-insensitively after removing a SQLite
/// side-file suffix (`-journal`, `-wal`, `-shm`).
const SECRET_FILES: &[&str] = &[
    // Chromium: saved passwords, autofill and cards, cookies, and the key
    // that encrypts them.
    "login data",
    "login data for account",
    "web data",
    "account web data",
    "cookies",
    "extension cookies",
    "safe browsing cookies",
    "trust tokens",
    "local state",
    // Firefox and Thunderbird.
    "key3.db",
    "key4.db",
    "logins.json",
    "logins-backup.json",
    "signons.sqlite",
    "cookies.sqlite",
    "cert8.db",
    "cert9.db",
    "formhistory.sqlite",
    // Private keys and stored credentials of common tools.
    "id_rsa",
    "id_dsa",
    "id_ecdsa",
    "id_ecdsa_sk",
    "id_ed25519",
    "id_ed25519_sk",
    ".git-credentials",
    ".netrc",
    "_netrc",
    ".pgpass",
    ".pypirc",
];

/// True if a file called `name` is a credential store (see [`SECRET_FILES`]).
pub fn is_secret_file(name: &str) -> bool {
    if name.len() > 32 || !name.is_ascii() {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    let base = ["-journal", "-wal", "-shm"].iter().find_map(|s| lower.strip_suffix(s)).unwrap_or(&lower);
    SECRET_FILES.contains(&base)
}

/// True if `path` must not be shown: inside a protected folder, or a
/// credential file (`is_dir` false) by name.
pub fn hides(path: &str, is_dir: bool, list: &[String]) -> bool {
    (!is_dir && is_secret_file(path.rsplit('\\').next().unwrap_or(path))) || is_protected(path, list)
}

/// The protected folders for the current user.
pub fn paths() -> Vec<String> {
    let var = |k: &str| std::env::var(k).ok();
    paths_from(var("APPDATA").as_deref(), var("LOCALAPPDATA").as_deref(), var("USERPROFILE").as_deref(), var("PROGRAMDATA").as_deref())
}

fn paths_from(roaming: Option<&str>, local: Option<&str>, profile: Option<&str>, machine: Option<&str>) -> Vec<String> {
    let mut v = Vec::new();
    for (base, subs) in [(roaming, ROAMING), (local, LOCAL), (profile, PROFILE), (machine, MACHINE)] {
        // Only absolute drive paths: a missing or odd variable adds nothing.
        let Some(base) = base.map(|b| b.trim_end_matches('\\')).filter(|b| b.len() >= 3 && b.as_bytes()[1] == b':') else { continue };
        for s in subs {
            v.push(format!("{base}\\{s}"));
        }
    }
    v
}

/// True if `path` is one of `list` or inside one (case-insensitive).
pub fn is_protected(path: &str, list: &[String]) -> bool {
    let path = path.trim_end_matches('\\');
    list.iter().any(|p| path.get(..p.len()).is_some_and(|head| names_equal(head, p)) && (path.len() == p.len() || path.as_bytes()[p.len()] == b'\\'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_and_matches() {
        let l = paths_from(Some("C:\\Users\\me\\AppData\\Roaming"), Some("C:\\Users\\me\\AppData\\Local\\"), Some("C:\\Users\\me"), None);
        assert_eq!(l.len(), ROAMING.len() + LOCAL.len() + PROFILE.len());
        assert!(is_protected("C:\\Users\\me\\AppData\\Roaming\\Microsoft\\Credentials", &l));
        assert!(is_protected("c:\\users\\ME\\appdata\\local\\google\\chrome\\user data\\Default\\Login Data", &l));
        assert!(is_protected("C:\\Users\\me\\.ssh\\", &l));
        assert!(!is_protected("C:\\Users\\me\\.sshx", &l));
        assert!(!is_protected("C:\\Users\\me\\AppData\\Local\\Google\\Chrome", &l));
        assert!(!is_protected("C:\\Users\\me\\Documents\\Credentials", &l));
        // Missing or relative variables add nothing.
        assert!(paths_from(None, Some("relative"), Some(""), None).is_empty());
        // Non-ASCII prefixes must not split a character.
        assert!(!is_protected("C:\\Users\\mé", &l));
    }

    #[test]
    fn secret_files_by_name() {
        for n in ["Login Data", "login data-journal", "Cookies", "Web Data-wal", "Local State", "key4.db", "logins.json", "id_ed25519", ".git-credentials"] {
            assert!(is_secret_file(n), "{n}");
        }
        for n in ["Login Data.txt", "cookies recipe.docx", "id_rsa.pub", "state", "Local", "Lоgin Data"] {
            assert!(!is_secret_file(n), "{n}");
        }
        let l = vec!["C:\\P".to_string()];
        assert!(hides("C:\\Apps\\EBWebView\\Default\\Login Data", false, &l));
        assert!(!hides("C:\\Apps\\Cookies", true, &l)); // a folder may be called Cookies
        assert!(hides("C:\\P\\x", true, &l));
    }
}
