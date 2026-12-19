//! Result icons. Shell icons are extracted on a background thread (COM,
//! single-threaded apartment) and cached; built-in glyphs are rendered from
//! Seek's own vector artwork. Only icons are requested from the shell,
//! never thumbnails, so file contents are not read for previews.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use seek_core::art::{GlyphKind, Symbol, glyph, symbol};
use seek_core::results::{Glyph, IconKey};
use windows_sys::Win32::Foundation::SIZE;
use windows_sys::Win32::Graphics::Gdi::*;

use crate::com::*;
use crate::util::SendHwnd;

/// A premultiplied BGRA image, top-down.
pub struct Img {
    pub w: i32,
    pub h: i32,
    pub bgra: Vec<u8>,
}

enum Slot {
    Pending,
    Ready(Rc<Img>),
    Failed,
}

struct Job {
    key: String,
    target: String,
    size: i32,
}

/// Icon cache owned by the UI thread.
pub struct Icons {
    map: RefCell<HashMap<String, Slot>>,
    order: RefCell<VecDeque<String>>,
    glyphs: GlyphCache,
    symbols: SymbolCache,
    brand: RefCell<HashMap<i32, Option<Rc<Img>>>>,
    tx: Sender<Job>,
    done: Done,
    /// A folder without a custom icon (Seek's data folder).
    plain_dir: String,
}

const CAPACITY: usize = 600;

/// Finished extractions waiting for the UI thread.
type Done = Arc<Mutex<Vec<(String, Option<Img>)>>>;
/// Rendered glyphs by (kind, size, tile colour, ink colour).
type GlyphCache = RefCell<HashMap<(GlyphKind, i32, u32, u32), Rc<Img>>>;
/// Rendered symbols by (symbol, size, colour).
type SymbolCache = RefCell<HashMap<(Symbol, i32, u32), Rc<Img>>>;

/// Extensions whose icon depends on the individual file.
const PER_FILE: &[&str] = &["exe", "lnk", "ico", "url", "appref-ms", "msc", "cpl", "scr", "website"];

/// The cache key for an icon and the shell item to extract it from.
///
/// Folders other than drive roots share one icon. It is always extracted
/// from `plain_dir`, a folder without customisation, never from the folder
/// being shown: a folder with its own icon (Documents, or any `desktop.ini`
/// icon) would otherwise set the icon of every folder for the session.
fn cache_key(key: &IconKey, size: i32, plain_dir: &str) -> Option<(String, String)> {
    match key {
        IconKey::App(parsing) => Some((format!("a:{parsing}@{size}"), format!("shell:AppsFolder\\{parsing}"))),
        IconKey::Path(path, is_dir) => {
            let k = if *is_dir {
                if path.len() <= 3 { format!("p:{}", path.to_lowercase()) } else { "dir".to_string() }
            } else {
                let name = path.rsplit('\\').next().unwrap_or(path);
                match name.rfind('.') {
                    Some(i) if i > 0 => {
                        let ext = name[i + 1..].to_lowercase();
                        if PER_FILE.contains(&ext.as_str()) { format!("p:{}", path.to_lowercase()) } else { format!("e:{ext}") }
                    }
                    _ => format!("p:{}", path.to_lowercase()),
                }
            };
            let target = if k == "dir" { plain_dir.to_string() } else { path.clone() };
            Some((format!("{k}@{size}"), target))
        }
        IconKey::Glyph(_) => None,
    }
}

fn read_bitmap(hbmp: HBITMAP) -> Option<Img> {
    // SAFETY: plain GDI queries on a bitmap we own; buffers are sized from
    // the bitmap's reported dimensions.
    unsafe {
        let mut bm: BITMAP = std::mem::zeroed();
        if GetObjectW(hbmp, size_of::<BITMAP>() as i32, (&mut bm as *mut BITMAP).cast()) == 0 {
            return None;
        }
        let (w, h) = (bm.bmWidth, bm.bmHeight.abs());
        if w <= 0 || h <= 0 || w > 512 || h > 512 {
            return None;
        }
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w;
        bi.bmiHeader.biHeight = -h;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        let n = GetDIBits(dc, hbmp, 0, h as u32, buf.as_mut_ptr().cast(), &mut bi, DIB_RGB_COLORS);
        DeleteDC(dc);
        if n == 0 {
            return None;
        }
        // Normalise to premultiplied alpha. Bitmaps without any alpha are
        // opaque; straight-alpha bitmaps (a channel above alpha) are
        // premultiplied here.
        let any_alpha = buf.chunks(4).any(|p| p[3] != 0);
        if !any_alpha {
            for p in buf.chunks_mut(4) {
                p[3] = 255;
            }
        } else if buf.chunks(4).any(|p| p[0] > p[3] || p[1] > p[3] || p[2] > p[3]) {
            for p in buf.chunks_mut(4) {
                let a = p[3] as u32;
                for c in &mut p[..3] {
                    *c = ((*c as u32 * a + 127) / 255) as u8;
                }
            }
        }
        Some(Img { w, h, bgra: buf })
    }
}

fn load_brand(size: i32) -> Option<Img> {
    use windows_sys::Win32::UI::Controls::LoadIconWithScaleDown;
    use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, ICONINFO};
    let mut h = std::ptr::null_mut();
    // SAFETY: icon resource 1 of this module; the icon and its bitmaps are
    // released below.
    unsafe {
        if LoadIconWithScaleDown(crate::app::hinstance(), crate::util::res_id(1), size, size, &mut h) < 0 || h.is_null() {
            return None;
        }
        let mut ii: ICONINFO = std::mem::zeroed();
        let ok = GetIconInfo(h, &mut ii) != 0;
        let img = if ok { read_bitmap(ii.hbmColor) } else { None };
        if ok {
            DeleteObject(ii.hbmColor);
            DeleteObject(ii.hbmMask);
        }
        DestroyIcon(h);
        img
    }
}

fn extract(target: &str, size: i32) -> Option<Img> {
    let f = item_from_parsing(target, &IID_ISHELLITEMIMAGEFACTORY)?;
    let mut hbmp: HBITMAP = std::ptr::null_mut();
    const SIIGBF_ICONONLY: i32 = 0x4;
    // SAFETY: `f` is an IShellItemImageFactory; the bitmap is deleted below.
    let hr = unsafe { (f.vt::<IShellItemImageFactoryVtbl>().get_image)(f.0, SIZE { cx: size, cy: size }, SIIGBF_ICONONLY, &mut hbmp) };
    if hr < 0 || hbmp.is_null() {
        return None;
    }
    let img = read_bitmap(hbmp);
    // SAFETY: we own the returned bitmap.
    unsafe { DeleteObject(hbmp) };
    img
}

fn worker(rx: Receiver<Job>, done: Done, notify: SendHwnd, msg: u32) {
    let _com = ComInit::sta();
    while let Ok(job) = rx.recv() {
        let img = extract(&job.target, job.size);
        if let Ok(mut d) = done.lock() {
            d.push((job.key, img));
        }
        notify.post(msg, 0, 0);
    }
}

impl Icons {
    /// Starts the icon thread; it posts `msg` to `notify` when icons arrive.
    pub fn new(notify: SendHwnd, msg: u32, plain_dir: String) -> Icons {
        let (tx, rx) = channel::<Job>();
        let done = Arc::new(Mutex::new(Vec::new()));
        let d2 = done.clone();
        let _ = std::thread::Builder::new().name("seek-icons".into()).stack_size(512 * 1024).spawn(move || worker(rx, d2, notify, msg));
        Icons {
            map: RefCell::new(HashMap::new()),
            order: RefCell::new(VecDeque::new()),
            glyphs: RefCell::new(HashMap::new()),
            symbols: RefCell::new(HashMap::new()),
            brand: RefCell::new(HashMap::new()),
            tx,
            done,
            plain_dir,
        }
    }

    /// Returns the icon if cached; otherwise queues it and returns None.
    pub fn get(&self, key: &IconKey, size: i32) -> Option<Rc<Img>> {
        let (k, target) = cache_key(key, size, &self.plain_dir)?;
        if let Some(s) = self.map.borrow().get(&k) {
            return match s {
                Slot::Ready(i) => Some(i.clone()),
                _ => None,
            };
        }
        self.map.borrow_mut().insert(k.clone(), Slot::Pending);
        self.order.borrow_mut().push_back(k.clone());
        let _ = self.tx.send(Job { key: k, target, size });
        self.evict();
        None
    }

    fn evict(&self) {
        let mut order = self.order.borrow_mut();
        let mut map = self.map.borrow_mut();
        while order.len() > CAPACITY {
            if let Some(k) = order.pop_front()
                && !matches!(map.get(&k), Some(Slot::Pending))
            {
                map.remove(&k);
            } else if let Some(k) = order.pop_front() {
                order.push_back(k);
                break;
            }
        }
    }

    /// Moves finished icons into the cache. Returns true if any arrived.
    pub fn drain(&self) -> bool {
        let items: Vec<(String, Option<Img>)> = match self.done.lock() {
            Ok(mut d) => std::mem::take(&mut *d),
            Err(_) => return false,
        };
        let any = !items.is_empty();
        let mut map = self.map.borrow_mut();
        for (k, img) in items {
            map.insert(k, img.map_or(Slot::Failed, |i| Slot::Ready(Rc::new(i))));
        }
        any
    }

    /// Forgets all cached icons (e.g. after a DPI or theme change).
    pub fn clear(&self) {
        self.map.borrow_mut().retain(|_, v| matches!(v, Slot::Pending));
        self.order.borrow_mut().clear();
        self.glyphs.borrow_mut().clear();
        self.symbols.borrow_mut().clear();
    }

    /// A rendered UI symbol.
    pub fn symbol(&self, sym: Symbol, size: i32, color: u32) -> Rc<Img> {
        let k = (sym, size, color);
        if let Some(i) = self.symbols.borrow().get(&k) {
            return i.clone();
        }
        let c = symbol(sym, size.max(1) as usize, color);
        let img = Rc::new(Img { w: size, h: size, bgra: c.to_bgra_premul() });
        self.symbols.borrow_mut().insert(k, img.clone());
        img
    }

    /// The Seek logo at `size` pixels, from the executable's icon (the
    /// shell scales it down from the nearest larger image).
    pub fn brand(&self, size: i32) -> Option<Rc<Img>> {
        if let Some(i) = self.brand.borrow().get(&size) {
            return i.clone();
        }
        let img = load_brand(size).map(Rc::new);
        self.brand.borrow_mut().insert(size, img.clone());
        img
    }

    /// A rendered built-in glyph.
    pub fn glyph(&self, kind: GlyphKind, size: i32, tile: u32, ink: u32) -> Rc<Img> {
        let k = (kind, size, tile, ink);
        if let Some(i) = self.glyphs.borrow().get(&k) {
            return i.clone();
        }
        let c = glyph(kind, size.max(1) as usize, tile, ink);
        let img = Rc::new(Img { w: size, h: size, bgra: c.to_bgra_premul() });
        self.glyphs.borrow_mut().insert(k, img.clone());
        img
    }
}

/// Glyph for a result's icon key (fallbacks for shell icons included).
pub fn glyph_for(key: &IconKey) -> GlyphKind {
    match key {
        IconKey::Glyph(g) => match g {
            Glyph::Calculator => GlyphKind::Calculator,
            Glyph::Web => GlyphKind::Web,
            Glyph::Settings => GlyphKind::Settings,
            Glyph::Seek => GlyphKind::Seek,
            Glyph::Info => GlyphKind::Info,
            Glyph::Warning => GlyphKind::Warning,
        },
        IconKey::Path(_, true) => GlyphKind::Folder,
        IconKey::Path(_, false) => GlyphKind::File,
        IconKey::App(_) => GlyphKind::App,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_icons_come_from_a_plain_folder() {
        let k = |p: &str, dir: bool| cache_key(&IconKey::Path(p.into(), dir), 32, "C:\\Data\\Seek");
        // Any folder, customised or not, maps to the shared key, extracted from the plain folder.
        assert_eq!(k("C:\\Users\\sam\\Documents", true), Some(("dir@32".into(), "C:\\Data\\Seek".into())));
        assert_eq!(k("D:\\Work\\Project", true), Some(("dir@32".into(), "C:\\Data\\Seek".into())));
        // Drive roots and per-file types keep their own icon.
        assert_eq!(k("D:\\", true), Some(("p:d:\\@32".into(), "D:\\".into())));
        assert_eq!(k("C:\\Tools\\App.exe", false), Some(("p:c:\\tools\\app.exe@32".into(), "C:\\Tools\\App.exe".into())));
        assert_eq!(k("C:\\Docs\\a.PDF", false), Some(("e:pdf@32".into(), "C:\\Docs\\a.PDF".into())));
    }
}
