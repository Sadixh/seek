//! Carrying out result actions: opening files and folders, launching apps,
//! revealing items in Explorer, property sheets, "run as administrator",
//! and the clipboard. Anything that may block (the shell can be slow with
//! network paths or handlers) runs on a short-lived worker thread.

use std::sync::{Arc, Mutex};

use seek_core::i18n::{M, fmt};
use windows_sys::Win32::Foundation::{GetLastError, GlobalFree, HWND};
use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows_sys::Win32::System::Diagnostics::Debug::{FORMAT_MESSAGE_FROM_SYSTEM, FORMAT_MESSAGE_IGNORE_INSERTS, FormatMessageW};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::com::ComInit;
use crate::util::{SendHwnd, w};

/// Something to start.
#[derive(Clone, Debug)]
pub enum Exec {
    /// Open a file or folder with its default handler.
    Open(String),
    /// Start an application from the Applications folder.
    Launch(String),
    /// Run a fixed target (settings URI, system tool, web URL) with arguments.
    Run(String, String),
    /// Run elevated (Windows asks for consent).
    RunAs(String),
    /// Open the containing folder with the item selected.
    Reveal(String),
    /// Show the Properties dialog.
    Properties(String),
}

fn system_message(code: u32) -> String {
    let mut buf = [0u16; 512];
    // SAFETY: buffer and length are valid; no inserts are used.
    let n = unsafe {
        FormatMessageW(
            FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS,
            std::ptr::null(),
            code,
            0,
            buf.as_mut_ptr(),
            buf.len() as u32,
            std::ptr::null(),
        )
    };
    let s = String::from_utf16_lossy(&buf[..n as usize]);
    let s = s.trim().trim_end_matches('.').to_string();
    if s.is_empty() { format!("error {code}") } else { s }
}

fn shell_execute(verb: Option<&str>, file: &str, args: &str, dir: Option<&str>) -> Result<(), u32> {
    let verb_w = verb.map(w);
    let file_w = w(file);
    let args_w = w(args);
    let dir_w = dir.map(w);
    // SAFETY: SHELLEXECUTEINFOW is plain data; all strings outlive the call.
    unsafe {
        let mut sei: SHELLEXECUTEINFOW = std::mem::zeroed();
        sei.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        sei.fMask = SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
        sei.lpVerb = verb_w.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());
        sei.lpFile = file_w.as_ptr();
        sei.lpParameters = if args.is_empty() { std::ptr::null() } else { args_w.as_ptr() };
        sei.lpDirectory = dir_w.as_ref().map_or(std::ptr::null(), |d| d.as_ptr());
        sei.nShow = SW_SHOWNORMAL;
        if ShellExecuteExW(&mut sei) != 0 { Ok(()) } else { Err(GetLastError()) }
    }
}

/// What to run elevated, and in which folder. Only an absolute path is a
/// file: an application's parsing name such as `{GUID}\\App.exe` (a known
/// folder plus a relative path) also contains a backslash but must go
/// through the Applications folder, with no working folder.
fn runas_target(p: &str) -> (String, Option<String>) {
    let b = p.as_bytes();
    let absolute = (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\') || p.starts_with("\\\\");
    if absolute {
        (p.to_string(), parent_dir(p))
    } else if p.starts_with("shell:") {
        (p.to_string(), None)
    } else {
        (format!("shell:AppsFolder\\{p}"), None)
    }
}

fn parent_dir(path: &str) -> Option<String> {
    let p = std::path::Path::new(path).parent()?;
    let s = p.to_string_lossy().to_string();
    (!s.is_empty()).then_some(s)
}

fn reveal(path: &str) -> Result<(), u32> {
    let p = w(path);
    // SAFETY: the ID list is created from a valid string and freed below.
    unsafe {
        let pidl = ILCreateFromPathW(p.as_ptr());
        if pidl.is_null() {
            return Err(GetLastError().max(2));
        }
        let hr = SHOpenFolderAndSelectItems(pidl, 0, std::ptr::null(), 0);
        ILFree(pidl);
        if hr >= 0 { Ok(()) } else { Err((hr & 0xFFFF) as u32) }
    }
}

fn run(e: &Exec) -> Result<(), (String, u32)> {
    let name_of = |p: &str| p.rsplit('\\').find(|s| !s.is_empty()).unwrap_or(p).to_string();
    let missing = |p: &str| !std::path::Path::new(p).exists();
    match e {
        Exec::Open(p) => {
            if missing(p) {
                return Err((name_of(p), 2));
            }
            shell_execute(None, p, "", parent_dir(p).as_deref()).map_err(|c| (name_of(p), c))
        }
        Exec::Launch(parsing) => shell_execute(None, &format!("shell:AppsFolder\\{parsing}"), "", None).map_err(|c| (parsing.clone(), c)),
        Exec::Run(target, args) => {
            // Only fixed targets reach here: Seek's settings table and
            // validated http(s) search URLs.
            shell_execute(None, target, args, None).map_err(|c| (target.clone(), c))
        }
        Exec::RunAs(p) => {
            let (target, dir) = runas_target(p);
            if dir.is_some() && missing(p) {
                return Err((name_of(p), 2));
            }
            shell_execute(Some("runas"), &target, "", dir.as_deref()).map_err(|c| (name_of(p), c))
        }
        Exec::Reveal(p) => {
            if missing(p) {
                return Err((name_of(p), 2));
            }
            reveal(p).map_err(|c| (name_of(p), c))
        }
        Exec::Properties(p) => {
            let pw = w(p);
            // SAFETY: valid path string; the dialog is modeless and owned by
            // the shell.
            let ok = unsafe { SHObjectProperties(std::ptr::null_mut(), SHOP_FILEPATH as u32, pw.as_ptr(), std::ptr::null()) };
            if ok != 0 { Ok(()) } else { Err((name_of(p), 2)) }
        }
    }
}

/// Runs `e` on a worker thread. Failures (other than the user cancelling
/// an elevation prompt) are pushed to `errors` and `notify` gets `msg`.
pub fn execute(e: Exec, errors: Arc<Mutex<Vec<String>>>, notify: SendHwnd, msg: u32) {
    let _ = std::thread::Builder::new().name("seek-exec".into()).stack_size(1 << 20).spawn(move || {
        let _com = ComInit::sta();
        if let Err((name, code)) = run(&e) {
            const ERROR_CANCELLED: u32 = 1223;
            if code == ERROR_CANCELLED {
                return;
            }
            let text = fmt(M::OpenFailed, &[&name, &system_message(code)]);
            if let Ok(mut v) = errors.lock() {
                v.push(text);
            }
            notify.post(msg, 0, 0);
        }
    });
}

/// Puts text on the clipboard.
pub fn copy_text(owner: HWND, text: &str) -> bool {
    let data: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = data.len() * 2;
    const CF_UNICODETEXT: u32 = 13;
    // SAFETY: standard clipboard protocol; the global block is handed to the
    // clipboard on success and freed by us on failure.
    unsafe {
        if OpenClipboard(owner) == 0 {
            return false;
        }
        EmptyClipboard();
        let h = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if h.is_null() {
            CloseClipboard();
            return false;
        }
        let p = GlobalLock(h) as *mut u16;
        if p.is_null() {
            GlobalFree(h);
            CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
        GlobalUnlock(h);
        let ok = !SetClipboardData(CF_UNICODETEXT, h).is_null();
        if !ok {
            GlobalFree(h);
        }
        CloseClipboard();
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::runas_target;

    #[test]
    fn runas_targets() {
        assert_eq!(runas_target("C:\\Tools\\app.exe"), ("C:\\Tools\\app.exe".into(), Some("C:\\Tools".into())));
        assert_eq!(runas_target("\\\\srv\\share\\tool.exe").1.as_deref(), Some("\\\\srv\\share\\"));
        // Known-folder parsing names are not file paths.
        assert_eq!(
            runas_target("{6D809377-6AF0-444B-8957-A3773F02200E}\\Vendor\\app.exe"),
            ("shell:AppsFolder\\{6D809377-6AF0-444B-8957-A3773F02200E}\\Vendor\\app.exe".into(), None)
        );
        assert_eq!(runas_target("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"), ("shell:AppsFolder\\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into(), None));
    }
}
