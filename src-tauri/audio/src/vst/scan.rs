//! Finds installed plugins without running any of them.

use crate::win::registry::{Key, HKEY_LOCAL_MACHINE};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Found {
    pub path: String,
    pub name: String,
    /// 2 or 3.
    pub format: u8,
}

fn folders() -> Vec<PathBuf> {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from).unwrap_or_default();
    let files = env("ProgramFiles");
    let mut all = vec![
        files.join(r"Common Files\VST3"),
        env("LOCALAPPDATA").join(r"Programs\Common\VST3"),
        files.join("VSTPlugins"),
        files.join(r"Steinberg\VSTPlugins"),
        files.join(r"Common Files\VST2"),
        files.join(r"Common Files\Steinberg\VST2"),
    ];
    let set = Key::read(HKEY_LOCAL_MACHINE, r"SOFTWARE\VST").ok().and_then(|k| k.text("VSTPluginsPath"));
    all.extend(set.map(PathBuf::from));
    all
}

/// Every 64-bit plugin, by name. One that comes as both VST3 and VST2 is
/// listed once, as VST3.
pub fn all() -> Vec<Found> {
    let mut seen = HashSet::new();
    let mut by_name: HashMap<String, Found> = HashMap::new();
    for folder in folders() {
        if folder.is_absolute() {
            walk(&folder, 0, &mut |path, format| {
                if !seen.insert(path.to_string_lossy().to_lowercase()) {
                    return;
                }
                let name = tidy(&path.file_stem().unwrap_or_default().to_string_lossy());
                let entry = Found { path: path.to_string_lossy().into_owned(), name: name.clone(), format };
                let old = by_name.entry(name.to_lowercase()).or_insert_with(|| entry.clone());
                if format > old.format {
                    *old = entry;
                }
            });
        }
    }
    let mut all: Vec<Found> = by_name.into_values().collect();
    all.sort_by_key(|f| f.name.to_lowercase());
    all
}

fn walk(folder: &Path, depth: u8, found: &mut impl FnMut(&Path, u8)) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        let ext = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        if ext == "vst3" {
            if binary(&path).is_some_and(|b| exports(&b, &["GetPluginFactory"])) {
                found(&path, 3);
            }
        } else if path.is_dir() {
            if depth < 4 {
                walk(&path, depth + 1, found);
            }
        } else if ext == "dll" && exports(&path, &["VSTPluginMain", "main"]) {
            found(&path, 2);
        }
    }
}

/// A VST3 is either a file or a folder with the file deep inside.
pub fn binary(path: &Path) -> Option<PathBuf> {
    if path.is_dir() {
        let inner = path.join(r"Contents\x86_64-win").join(path.file_name()?);
        return inner.is_file().then_some(inner);
    }
    path.is_file().then(|| path.to_owned())
}

/// "ADverb x64" and "Addictive Keys.64" don't need to say so.
fn tidy(stem: &str) -> String {
    const ENDS: [&str; 11] =
        ["(64 bit)", "(x64)", "(64)", "_x64", "-x64", " x64", ".x64", ".64", "_64", "-standalone", "_standalone"];
    let mut s = stem.trim();
    let cut = |s: &str| {
        let end = ENDS.iter().find(|e| s.len() > e.len() && s.to_ascii_lowercase().ends_with(**e))?;
        Some(s.len() - end.len())
    };
    while let Some(at) = cut(s) {
        s = s[..at].trim_end();
    }
    s.to_owned()
}

/// Is this a 64-bit DLL that offers one of these functions?
fn exports(path: &Path, any: &[&str]) -> bool {
    File::open(path).ok().and_then(|mut f| look(&mut f, any)).unwrap_or(false)
}

fn look(f: &mut (impl Read + Seek), any: &[&str]) -> Option<bool> {
    fn get(f: &mut (impl Read + Seek), at: u64, len: usize) -> Option<Vec<u8>> {
        let mut b = vec![0; len];
        f.seek(SeekFrom::Start(at)).ok()?;
        f.read_exact(&mut b).ok()?;
        Some(b)
    }
    let u16_at = |b: &[u8], i: usize| Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?));
    let u32_at = |b: &[u8], i: usize| Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?));

    let dos = get(f, 0, 64)?;
    if &dos[..2] != b"MZ" {
        return None;
    }
    let pe = u32_at(&dos, 60)? as u64;
    let head = get(f, pe, 24 + 120)?;
    // PE, x86-64, 64-bit optional header
    if &head[..4] != b"PE\0\0" || u16_at(&head, 4)? != 0x8664 || u16_at(&head, 24)? != 0x20B {
        return None;
    }
    let count = u16_at(&head, 6)? as usize;
    let sections = get(f, pe + 24 + u16_at(&head, 20)? as u64, count * 40)?;
    let file_at = |rva: u32| {
        sections.chunks_exact(40).find_map(|s| {
            let (size, start, raw) = (u32_at(s, 16)?.max(u32_at(s, 8)?), u32_at(s, 12)?, u32_at(s, 20)?);
            (rva >= start && rva - start < size).then(|| (rva - start) as u64 + raw as u64)
        })
    };
    let table = get(f, file_at(u32_at(&head, 24 + 112)?)?, 40)?;
    let names = (u32_at(&table, 24)? as usize).min(20_000);
    let list = get(f, file_at(u32_at(&table, 32)?)?, names * 4)?;
    for at in list.chunks_exact(4) {
        let mut text = [0u8; 20];
        f.seek(SeekFrom::Start(file_at(u32_at(at, 0)?)?)).ok()?;
        let n = f.read(&mut text).ok()?;
        let name = text[..n].split(|b| *b == 0).next()?;
        if any.iter().any(|a| a.as_bytes() == name) {
            return Some(true);
        }
    }
    Some(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_lose_their_bits() {
        assert_eq!(tidy("BritPre_x64"), "BritPre");
        assert_eq!(tidy("LABS (64 Bit).64"), "LABS");
        assert_eq!(tidy("TDR Nova"), "TDR Nova");
        assert_eq!(tidy("x64"), "x64");
    }

    #[test]
    fn reads_what_a_dll_offers() {
        let dll = Path::new(r"C:\Windows\System32\version.dll");
        assert!(exports(dll, &["nope", "VerQueryValueW"]));
        assert!(!exports(dll, &["VSTPluginMain"]));
        assert!(!exports(Path::new(r"C:\Windows\win.ini"), &["main"]));
    }
}
