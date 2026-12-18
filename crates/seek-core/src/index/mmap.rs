//! Read-only memory mapping of an index file.

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_READ, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ, GetFileSizeEx, OPEN_EXISTING};
use windows_sys::Win32::System::Memory::{CreateFileMappingW, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READONLY, UnmapViewOfFile};

/// A read-only view of a whole file.
///
/// The file is opened without `FILE_SHARE_WRITE`, so no other handle can
/// modify it while it is mapped.
pub struct Mmap {
    file: HANDLE,
    mapping: HANDLE,
    ptr: *const u8,
    len: usize,
}

// SAFETY: the mapping is read-only and owned exclusively by this struct; the
// raw handles and pointer are valid for the struct's lifetime and may be used
// from any thread.
unsafe impl Send for Mmap {}
// SAFETY: see above; shared access only reads immutable memory.
unsafe impl Sync for Mmap {}

impl std::fmt::Debug for Mmap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mmap").field("len", &self.len).finish()
    }
}

impl Mmap {
    /// Maps `path` read-only.
    pub fn open(path: &Path) -> io::Result<Mmap> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the call.
        let file = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            )
        };
        if file == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let mut size: i64 = 0;
        // SAFETY: `file` is a valid handle; `size` is a valid out pointer.
        if unsafe { GetFileSizeEx(file, &mut size) } == 0 {
            let e = io::Error::last_os_error();
            // SAFETY: closing the handle we opened.
            unsafe { CloseHandle(file) };
            return Err(e);
        }
        if size <= 0 || size as u64 > (isize::MAX as u64) {
            // SAFETY: closing the handle we opened.
            unsafe { CloseHandle(file) };
            return Err(io::Error::new(io::ErrorKind::InvalidData, "empty or oversized index file"));
        }
        // SAFETY: valid file handle; read-only mapping of the full file.
        let mapping = unsafe { CreateFileMappingW(file, std::ptr::null(), PAGE_READONLY, 0, 0, std::ptr::null()) };
        if mapping.is_null() {
            let e = io::Error::last_os_error();
            // SAFETY: closing the handle we opened.
            unsafe { CloseHandle(file) };
            return Err(e);
        }
        // SAFETY: valid mapping handle; maps the whole file for reading.
        let view: MEMORY_MAPPED_VIEW_ADDRESS = unsafe { MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0) };
        if view.Value.is_null() {
            let e = io::Error::last_os_error();
            // SAFETY: closing handles we opened.
            unsafe {
                CloseHandle(mapping);
                CloseHandle(file);
            }
            return Err(e);
        }
        Ok(Mmap { file, mapping, ptr: view.Value as *const u8, len: size as usize })
    }

    /// The mapped bytes.
    pub fn bytes(&self) -> &[u8] {
        // SAFETY: `ptr` points to a live read-only view of exactly `len`
        // bytes that stays mapped until `self` is dropped, and the file
        // cannot be written by anyone while our handle denies write sharing.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl Drop for Mmap {
    fn drop(&mut self) {
        // SAFETY: releasing exactly the view and handles created in `open`.
        unsafe {
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.ptr as *mut _ });
            CloseHandle(self.mapping);
            CloseHandle(self.file);
        }
    }
}
