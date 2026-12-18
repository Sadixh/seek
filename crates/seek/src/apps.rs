//! Installed applications, enumerated from the shell's Applications folder
//! (`shell:AppsFolder`): the same list the Start menu shows, covering
//! desktop programs, Store apps and shortcuts, already de-duplicated by the
//! shell. Launching goes through `shell:AppsFolder\<id>`, which is how the
//! Start menu itself starts them.

use std::collections::HashSet;

use seek_core::results::App;

use crate::com::*;
use crate::util::log;

fn display_name(item: &Com, sigdn: i32) -> Option<String> {
    let mut p = std::ptr::null_mut();
    // SAFETY: `item` is an IShellItem; the string is freed by take_co_string.
    unsafe {
        let hr = (item.vt::<IShellItemVtbl>().get_display_name)(item.0, sigdn, &mut p);
        if hr < 0 {
            return None;
        }
        take_co_string(p)
    }
}

fn link_target(item: &Com) -> Option<String> {
    let i2 = item.cast(&IID_ISHELLITEM2)?;
    let key = PropKey { fmtid: PKEY_LINK_TARGET.0, pid: PKEY_LINK_TARGET.1 };
    let mut p = std::ptr::null_mut();
    // SAFETY: `i2` is an IShellItem2.
    unsafe {
        let hr = (i2.vt::<IShellItem2Vtbl>().get_string)(i2.0, &key, &mut p);
        if hr < 0 {
            return None;
        }
        take_co_string(p)
    }
}

/// Enumerates applications. Must run on a thread with COM initialised.
pub fn enumerate() -> Vec<App> {
    let Some(folder) = item_from_parsing("shell:AppsFolder", &IID_ISHELLITEM) else {
        log("apps: cannot open the Applications folder");
        return Vec::new();
    };
    let mut e = std::ptr::null_mut();
    // SAFETY: `folder` is an IShellItem; BHID_EnumItems yields IEnumShellItems.
    let hr = unsafe { (folder.vt::<IShellItemVtbl>().bind_to_handler)(folder.0, std::ptr::null_mut(), &BHID_ENUMITEMS, &IID_IENUMSHELLITEMS, &mut e) };
    if hr < 0 || e.is_null() {
        log("apps: enumeration unavailable");
        return Vec::new();
    }
    let e = Com(e);
    let mut apps = Vec::new();
    let mut seen = HashSet::new();
    loop {
        let mut item = std::ptr::null_mut();
        let mut fetched = 0u32;
        // SAFETY: `e` is an IEnumShellItems; one item is requested.
        let hr = unsafe { (e.vt::<IEnumShellItemsVtbl>().next)(e.0, 1, &mut item, &mut fetched) };
        if hr != 0 || fetched == 0 || item.is_null() {
            break;
        }
        let item = Com(item);
        let (Some(name), Some(parsing)) = (display_name(&item, SIGDN_NORMALDISPLAY), display_name(&item, SIGDN_PARENTRELATIVEPARSING)) else {
            continue;
        };
        let name = name.trim().to_string();
        if name.is_empty() || parsing.is_empty() || name.len() > 260 || parsing.len() > 2048 {
            continue;
        }
        let path = link_target(&item).or_else(|| display_name(&item, SIGDN_FILESYSPATH)).filter(|p| p.len() > 3 && p.as_bytes()[1] == b':');
        if !seen.insert((name.to_lowercase(), parsing.to_lowercase())) {
            continue;
        }
        let mut keywords = Vec::new();
        if let Some(p) = &path
            && let Some(stem) = std::path::Path::new(p).file_stem().and_then(|s| s.to_str())
        {
            let stem = stem.to_string();
            if !name.to_lowercase().contains(&stem.to_lowercase()) {
                keywords.push(stem);
            }
        }
        apps.push(App { name, parsing, path, keywords });
        if apps.len() >= 10_000 {
            break;
        }
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}
