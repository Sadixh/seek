//! Embeds Windows resources (icons, manifest, version information) without
//! external tools: the resource tree is built here and written as a COFF
//! object (GNU toolchain) or a `.res` file (MSVC toolchain), which the
//! linker merges into the executable.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
const RT_MANIFEST: u16 = 24;
const LANG: u16 = 0x0409;

struct Res {
    kind: u16,
    id: u16,
    data: Vec<u8>,
}

fn u16le(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_le_bytes());
}
fn u32le(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}
fn pad4(v: &mut Vec<u8>) {
    while !v.len().is_multiple_of(4) {
        v.push(0);
    }
}
fn wide(v: &mut Vec<u8>, s: &str) {
    for c in s.encode_utf16() {
        u16le(v, c);
    }
    u16le(v, 0);
}

/// Splits an .ico file into RT_ICON resources plus its RT_GROUP_ICON.
fn add_icon(res: &mut Vec<Res>, path: &Path, group_id: u16, next_icon_id: &mut u16) {
    let b = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert!(b.len() >= 6 && b[0..4] == [0, 0, 1, 0], "{} is not an icon", path.display());
    let count = u16::from_le_bytes([b[4], b[5]]) as usize;
    let mut group = Vec::new();
    u16le(&mut group, 0);
    u16le(&mut group, 1);
    u16le(&mut group, count as u16);
    for i in 0..count {
        let e = &b[6 + i * 16..6 + i * 16 + 16];
        let size = u32::from_le_bytes(e[8..12].try_into().unwrap()) as usize;
        let off = u32::from_le_bytes(e[12..16].try_into().unwrap()) as usize;
        let id = *next_icon_id;
        *next_icon_id += 1;
        res.push(Res { kind: RT_ICON, id, data: b[off..off + size].to_vec() });
        group.extend_from_slice(&e[0..8]); // w, h, colours, reserved, planes, bit count
        u32le(&mut group, size as u32);
        u16le(&mut group, id);
    }
    res.push(Res { kind: RT_GROUP_ICON, id: group_id, data: group });
}

/// A version-info block: header, key, padding, value, padding, children.
fn ver_block(key: &str, value: &[u8], value_len: u16, text: bool, children: &[Vec<u8>]) -> Vec<u8> {
    let mut v = Vec::new();
    u16le(&mut v, 0); // length, patched below
    u16le(&mut v, value_len);
    u16le(&mut v, u16::from(text));
    wide(&mut v, key);
    pad4(&mut v);
    v.extend_from_slice(value);
    for c in children {
        pad4(&mut v);
        v.extend_from_slice(c);
    }
    let len = v.len() as u16;
    v[0..2].copy_from_slice(&len.to_le_bytes());
    v
}

fn version_resource(version: &str) -> Vec<u8> {
    let mut parts = version.split(['.', '-']).map(|p| p.parse::<u16>().unwrap_or(0));
    let (a, b, c) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    let ms = ((a as u32) << 16) | b as u32;
    let ls = (c as u32) << 16;
    let mut fixed = Vec::new();
    for x in [0xFEEF_04BDu32, 0x0001_0000, ms, ls, ms, ls, 0x3F, 0, 0x0004_0004, 1, 0, 0, 0] {
        u32le(&mut fixed, x);
    }
    let file_version = format!("{a}.{b}.{c}.0");
    let strings = [
        ("CompanyName", "Seek contributors"),
        ("FileDescription", "Seek"),
        ("FileVersion", file_version.as_str()),
        ("InternalName", "seek"),
        ("LegalCopyright", "Copyright (c) 2026 Seek contributors. MIT OR Apache-2.0."),
        ("OriginalFilename", "seek.exe"),
        ("ProductName", "Seek"),
        ("ProductVersion", version),
    ];
    let mut kids = Vec::new();
    for (k, val) in strings {
        let mut value = Vec::new();
        wide(&mut value, val);
        kids.push(ver_block(k, &value, (val.encode_utf16().count() + 1) as u16, true, &[]));
    }
    let table = ver_block("040904B0", &[], 0, true, &kids);
    let sfi = ver_block("StringFileInfo", &[], 0, true, &[table]);
    let mut tr = Vec::new();
    u16le(&mut tr, LANG);
    u16le(&mut tr, 0x04B0);
    let var = ver_block("Translation", &tr, 4, false, &[]);
    let vfi = ver_block("VarFileInfo", &[], 0, true, &[var]);
    ver_block("VS_VERSION_INFO", &fixed, fixed.len() as u16, false, &[sfi, vfi])
}

fn manifest(version: &str) -> String {
    let mut parts = version.split(['.', '-']).map(|p| p.parse::<u16>().unwrap_or(0));
    let v = format!("{}.{}.{}.0", parts.next().unwrap_or(0), parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    let mut m = String::new();
    let _ = write!(
        m,
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0" xmlns:asmv3="urn:schemas-microsoft-com:asm.v3">
  <assemblyIdentity type="win32" name="Seek" version="{v}" processorArchitecture="amd64"/>
  <description>Seek</description>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}"/>
    </application>
  </compatibility>
  <asmv3:application>
    <asmv3:windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
      <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
      <heapType xmlns="http://schemas.microsoft.com/SMI/2020/WindowsSettings">SegmentHeap</heapType>
    </asmv3:windowsSettings>
  </asmv3:application>
</assembly>
"#
    );
    m
}

/// Builds the .rsrc section contents. Returns the bytes and the offsets of
/// every data-entry `OffsetToData` field (which need RVA relocations).
fn rsrc(res: &[Res]) -> (Vec<u8>, Vec<u32>) {
    let mut types: Vec<u16> = res.iter().map(|r| r.kind).collect();
    types.sort_unstable();
    types.dedup();
    // Layout: root dir, type dirs, name dirs, data entries, then data.
    let dir_size = |n: usize| 16 + 8 * n;
    let mut off = dir_size(types.len());
    let mut type_dir_off = Vec::new();
    for t in &types {
        type_dir_off.push(off);
        off += dir_size(res.iter().filter(|r| r.kind == *t).count());
    }
    let mut order: Vec<usize> = (0..res.len()).collect();
    order.sort_by_key(|&i| (res[i].kind, res[i].id));
    let mut lang_dir_off = vec![0usize; res.len()];
    for &i in &order {
        lang_dir_off[i] = off;
        off += dir_size(1);
    }
    let mut entry_off = vec![0usize; res.len()];
    for &i in &order {
        entry_off[i] = off;
        off += 16;
    }
    let mut data_off = vec![0usize; res.len()];
    for &i in &order {
        off = off.div_ceil(8) * 8;
        data_off[i] = off;
        off += res[i].data.len();
    }
    let mut out = vec![0u8; off];
    let mut relocs = Vec::new();
    let put16 = |o: &mut Vec<u8>, at: usize, v: u16| o[at..at + 2].copy_from_slice(&v.to_le_bytes());
    let put32 = |o: &mut Vec<u8>, at: usize, v: u32| o[at..at + 4].copy_from_slice(&v.to_le_bytes());
    let dir = |o: &mut Vec<u8>, at: usize, ids: usize| put16(o, at + 14, ids as u16);
    dir(&mut out, 0, types.len());
    for (k, t) in types.iter().enumerate() {
        put32(&mut out, 16 + 8 * k, *t as u32);
        put32(&mut out, 16 + 8 * k + 4, 0x8000_0000 | type_dir_off[k] as u32);
        let items: Vec<usize> = order.iter().copied().filter(|&i| res[i].kind == *t).collect();
        dir(&mut out, type_dir_off[k], items.len());
        for (j, &i) in items.iter().enumerate() {
            let e = type_dir_off[k] + 16 + 8 * j;
            put32(&mut out, e, res[i].id as u32);
            put32(&mut out, e + 4, 0x8000_0000 | lang_dir_off[i] as u32);
            dir(&mut out, lang_dir_off[i], 1);
            put32(&mut out, lang_dir_off[i] + 16, LANG as u32);
            put32(&mut out, lang_dir_off[i] + 20, entry_off[i] as u32);
            put32(&mut out, entry_off[i], data_off[i] as u32);
            put32(&mut out, entry_off[i] + 4, res[i].data.len() as u32);
            relocs.push(entry_off[i] as u32);
            out[data_off[i]..data_off[i] + res[i].data.len()].copy_from_slice(&res[i].data);
        }
    }
    (out, relocs)
}

/// COFF object with a single `.rsrc` section (what `windres` produces).
fn coff(res: &[Res]) -> Vec<u8> {
    let (data, relocs) = rsrc(res);
    let raw_ptr = 20 + 40;
    let reloc_ptr = raw_ptr + data.len();
    let sym_ptr = reloc_ptr + relocs.len() * 10;
    let mut o = Vec::new();
    u16le(&mut o, 0x8664); // AMD64
    u16le(&mut o, 1);
    u32le(&mut o, 0);
    u32le(&mut o, sym_ptr as u32);
    u32le(&mut o, 1);
    u16le(&mut o, 0);
    u16le(&mut o, 0);
    o.extend_from_slice(b".rsrc\0\0\0");
    u32le(&mut o, 0);
    u32le(&mut o, 0);
    u32le(&mut o, data.len() as u32);
    u32le(&mut o, raw_ptr as u32);
    u32le(&mut o, reloc_ptr as u32);
    u32le(&mut o, 0);
    u16le(&mut o, relocs.len() as u16);
    u16le(&mut o, 0);
    u32le(&mut o, 0x4030_0040); // initialised data, 4-byte aligned, readable
    o.extend_from_slice(&data);
    for r in relocs {
        u32le(&mut o, r);
        u32le(&mut o, 0); // symbol 0: the section
        u16le(&mut o, 3); // IMAGE_REL_AMD64_ADDR32NB
    }
    o.extend_from_slice(b".rsrc\0\0\0");
    u32le(&mut o, 0);
    u16le(&mut o, 1);
    u16le(&mut o, 0);
    o.push(3); // IMAGE_SYM_CLASS_STATIC
    o.push(0);
    u32le(&mut o, 4); // empty string table
    o
}

/// `.res` file (input format of the MSVC linker).
fn res_file(res: &[Res]) -> Vec<u8> {
    let mut o = Vec::new();
    let entry = |o: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]| {
        let mut h = Vec::new();
        u32le(&mut h, data.len() as u32);
        u32le(&mut h, 0); // header size, patched
        u16le(&mut h, 0xFFFF);
        u16le(&mut h, kind);
        u16le(&mut h, 0xFFFF);
        u16le(&mut h, id);
        pad4(&mut h);
        u32le(&mut h, 0); // data version
        u16le(&mut h, if kind == 0 { 0 } else { 0x1030 }); // moveable, pure, discardable
        u16le(&mut h, if kind == 0 { 0 } else { LANG });
        u32le(&mut h, 0);
        u32le(&mut h, 0);
        let hl = h.len() as u32;
        h[4..8].copy_from_slice(&hl.to_le_bytes());
        o.extend_from_slice(&h);
        o.extend_from_slice(data);
        pad4(o);
    };
    entry(&mut o, 0, 0, &[]);
    for r in res {
        entry(&mut o, r.kind, r.id, &r.data);
    }
    o
}

fn main() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../assets");
    for f in ["seek.ico", "tray-light.ico", "tray-dark.ico"] {
        println!("cargo:rerun-if-changed={}", root.join(f).display());
    }
    println!("cargo:rerun-if-changed=build.rs");
    let target = std::env::var("TARGET").unwrap_or_default();
    let profile = std::env::var("PROFILE").unwrap_or_default();
    println!("cargo:rustc-env=SEEK_BUILD={target}, {profile}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let mut res = Vec::new();
    let mut next = 1u16;
    add_icon(&mut res, &root.join("seek.ico"), 1, &mut next);
    add_icon(&mut res, &root.join("tray-light.ico"), 2, &mut next);
    add_icon(&mut res, &root.join("tray-dark.ico"), 3, &mut next);
    res.push(Res { kind: RT_MANIFEST, id: 1, data: manifest(&version).into_bytes() });
    res.push(Res { kind: RT_VERSION, id: 1, data: version_resource(&version) });
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let p = out.join("seek.res");
        std::fs::write(&p, res_file(&res)).unwrap();
        println!("cargo:rustc-link-arg-bins={}", p.display());
        println!("cargo:rustc-link-arg-bins=/MANIFEST:NO");
    } else {
        let p = out.join("seek-res.o");
        std::fs::write(&p, coff(&res)).unwrap();
        println!("cargo:rustc-link-arg-bins={}", p.display());
    }
}
