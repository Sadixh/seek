//! Minimal COM plumbing for the few shell interfaces Seek uses
//! (`windows-sys` declares functions and GUID types but not vtables).

use std::ffi::c_void;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree, CoUninitialize};
use windows_sys::core::{GUID, HRESULT};

use crate::util::from_wide_ptr;

pub const fn guid(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> GUID {
    GUID { data1: d1, data2: d2, data3: d3, data4: d4 }
}

pub const IID_ISHELLITEM: GUID = guid(0x43826d1e, 0xe718, 0x42ee, [0xbc, 0x55, 0xa1, 0xe2, 0x61, 0xc3, 0x7b, 0xfe]);
pub const IID_ISHELLITEM2: GUID = guid(0x7e9fb0d3, 0x919f, 0x4307, [0xab, 0x2e, 0x9b, 0x18, 0x60, 0x31, 0x0c, 0x93]);
pub const IID_IENUMSHELLITEMS: GUID = guid(0x70629033, 0xe363, 0x4a28, [0xa5, 0x67, 0x0d, 0xb7, 0x80, 0x06, 0xe6, 0xd7]);
pub const IID_ISHELLITEMIMAGEFACTORY: GUID = guid(0xbcc18b79, 0xba16, 0x442f, [0x80, 0xc4, 0x8a, 0x59, 0xc3, 0x0c, 0x46, 0x3b]);
pub const BHID_ENUMITEMS: GUID = guid(0x94f60519, 0x2850, 0x4924, [0xaa, 0x5a, 0xd1, 0x5e, 0x84, 0x86, 0x80, 0x39]);

/// `PROPERTYKEY` for `System.Link.TargetParsingPath`.
pub const PKEY_LINK_TARGET: (GUID, u32) = (guid(0xb9b4b3fc, 0x2b51, 0x4a42, [0xb5, 0xd8, 0x32, 0x41, 0x46, 0xaf, 0xcf, 0x25]), 2);

pub const SIGDN_NORMALDISPLAY: i32 = 0;
pub const SIGDN_PARENTRELATIVEPARSING: i32 = 0x8001_8001u32 as i32;
pub const SIGDN_FILESYSPATH: i32 = 0x8005_8000u32 as i32;

type Qi = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT;
type Ref = unsafe extern "system" fn(*mut c_void) -> u32;

#[repr(C)]
pub struct IUnknownVtbl {
    pub query_interface: Qi,
    pub add_ref: Ref,
    pub release: Ref,
}

#[repr(C)]
pub struct IShellItemVtbl {
    pub base: IUnknownVtbl,
    pub bind_to_handler: unsafe extern "system" fn(*mut c_void, *mut c_void, *const GUID, *const GUID, *mut *mut c_void) -> HRESULT,
    pub get_parent: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    pub get_display_name: unsafe extern "system" fn(*mut c_void, i32, *mut *mut u16) -> HRESULT,
    pub get_attributes: unsafe extern "system" fn(*mut c_void, u32, *mut u32) -> HRESULT,
    pub compare: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, *mut i32) -> HRESULT,
}

#[repr(C)]
pub struct IShellItem2Vtbl {
    pub item: IShellItemVtbl,
    pub get_property_store: usize,
    pub get_property_store_with_create_object: usize,
    pub get_property_store_for_keys: usize,
    pub get_property_description_list: usize,
    pub update: usize,
    pub get_property: usize,
    pub get_clsid: usize,
    pub get_file_time: usize,
    pub get_int32: usize,
    pub get_string: unsafe extern "system" fn(*mut c_void, *const PropKey, *mut *mut u16) -> HRESULT,
}

#[repr(C)]
pub struct PropKey {
    pub fmtid: GUID,
    pub pid: u32,
}

#[repr(C)]
pub struct IEnumShellItemsVtbl {
    pub base: IUnknownVtbl,
    pub next: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut u32) -> HRESULT,
}

#[repr(C)]
pub struct IShellItemImageFactoryVtbl {
    pub base: IUnknownVtbl,
    pub get_image:
        unsafe extern "system" fn(*mut c_void, windows_sys::Win32::Foundation::SIZE, i32, *mut windows_sys::Win32::Graphics::Gdi::HBITMAP) -> HRESULT,
}

/// An owned COM interface pointer, released on drop.
pub struct Com(pub *mut c_void);

impl Com {
    /// The object's vtable, typed as `T`.
    ///
    /// # Safety
    /// The object must implement the interface whose vtable layout is `T`.
    pub unsafe fn vt<T>(&self) -> &T {
        // SAFETY: a COM object starts with a pointer to its vtable.
        unsafe { &**(self.0 as *const *const T) }
    }

    /// QueryInterface for `iid`.
    pub fn cast(&self, iid: &GUID) -> Option<Com> {
        let mut out = std::ptr::null_mut();
        // SAFETY: every COM interface starts with IUnknown.
        let hr = unsafe { (self.vt::<IUnknownVtbl>().query_interface)(self.0, iid, &mut out) };
        (hr >= 0 && !out.is_null()).then_some(Com(out))
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: we own one reference.
            unsafe {
                (self.vt::<IUnknownVtbl>().release)(self.0);
            }
        }
    }
}

/// Takes ownership of a CoTaskMem string.
///
/// # Safety
/// `p` must be null or a CoTaskMemAlloc'd NUL-terminated string.
pub unsafe fn take_co_string(p: *mut u16) -> Option<String> {
    if p.is_null() {
        return None;
    }
    // SAFETY: per the contract above.
    let s = unsafe { from_wide_ptr(p) };
    // SAFETY: allocated by the callee with CoTaskMemAlloc.
    unsafe { CoTaskMemFree(p as *const c_void) };
    Some(s)
}

/// Initialises COM (single-threaded apartment) for the current thread for
/// the guard's lifetime.
pub struct ComInit(bool);

impl ComInit {
    pub fn sta() -> ComInit {
        // SAFETY: standard initialisation; balanced in Drop when it succeeded.
        let hr = unsafe { CoInitializeEx(std::ptr::null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32) };
        ComInit(hr >= 0)
    }
}

impl Drop for ComInit {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful CoInitializeEx.
            unsafe { CoUninitialize() };
        }
    }
}

/// Creates a shell item from a parsing name, as interface `iid`.
pub fn item_from_parsing(name: &str, iid: &GUID) -> Option<Com> {
    let n = crate::util::w(name);
    let mut out = std::ptr::null_mut();
    // SAFETY: valid string and out pointer.
    let hr = unsafe { windows_sys::Win32::UI::Shell::SHCreateItemFromParsingName(n.as_ptr(), std::ptr::null_mut(), iid, &mut out) };
    (hr >= 0 && !out.is_null()).then_some(Com(out))
}

pub const CLSID_ACCPROPSERVICES: GUID = guid(0xb5f8350b, 0x0548, 0x48b1, [0xa6, 0xee, 0x88, 0xbd, 0x00, 0xb4, 0xa5, 0xe7]);
pub const IID_IACCPROPSERVICES: GUID = guid(0x6e26e776, 0x04f0, 0x495d, [0x80, 0xe4, 0x33, 0x30, 0x35, 0x2e, 0x31, 0x69]);
pub const PROPID_ACC_NAME: GUID = guid(0x608d3df8, 0x8128, 0x4aa7, [0xa4, 0x28, 0xf5, 0x5e, 0x49, 0x26, 0x72, 0x91]);

/// IAccPropServices (oleacc dynamic annotation), the entries Seek uses.
#[repr(C)]
pub struct IAccPropServicesVtbl {
    pub base: IUnknownVtbl,
    pub set_prop_value: usize,
    pub set_prop_server: usize,
    pub clear_props: usize,
    pub set_hwnd_prop: usize,
    pub set_hwnd_prop_str: unsafe extern "system" fn(*mut c_void, HWND, u32, u32, GUID, *const u16) -> HRESULT,
}

/// Gives a control an accessible name (read by screen readers), using the
/// documented Dynamic Annotation API. COM must be initialised.
pub fn set_accessible_name(hwnd: HWND, name: &str) -> bool {
    let mut p = std::ptr::null_mut();
    // SAFETY: standard in-process COM creation; the vtable layout matches
    // IAccPropServices; the string outlives the call.
    unsafe {
        let hr = windows_sys::Win32::System::Com::CoCreateInstance(
            &CLSID_ACCPROPSERVICES,
            std::ptr::null_mut(),
            windows_sys::Win32::System::Com::CLSCTX_INPROC_SERVER,
            &IID_IACCPROPSERVICES,
            &mut p,
        );
        if hr < 0 || p.is_null() {
            return false;
        }
        let svc = Com(p);
        let n = crate::util::w(name);
        const OBJID_CLIENT: u32 = 0xFFFF_FFFC;
        (svc.vt::<IAccPropServicesVtbl>().set_hwnd_prop_str)(svc.0, hwnd, OBJID_CLIENT, 0, PROPID_ACC_NAME, n.as_ptr()) >= 0
    }
}
