//! Reads the directory tree of *_dir.vpk files (v1/v2) to know which files ship with the game,
//! and can read the small text / particle files stored inside them (stock soundscripts, soundscapes, .pcf).

use crate::mdl::latin1;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// What is needed to read a script / particle file later.
#[derive(Debug, Clone, PartialEq)]
pub struct VpkEntry {
    pub dir_file: PathBuf,
    pub archive: u16,
    pub offset: u32,
    pub length: u32,
    pub preload: Option<Vec<u8>>,
    pub data_start: u64,
}

#[derive(Debug, Default)]
pub struct StockIndex {
    /// Every path of every archive (lowercase).
    pub set: HashSet<String>,
    /// The *_dir.vpk files found.
    pub files: Vec<PathBuf>,
    pub readable: HashMap<String, VpkEntry>,
}

/// scripts/*.txt and particles/*.(pcf|txt). The JS regex used `.+`, which does not match a line terminator.
fn is_readable(rel: &str) -> bool {
    let inner_ok = |s: &str| !s.is_empty() && !s.contains(['\n', '\r']);
    if let Some(r) = rel.strip_prefix("scripts/").and_then(|r| r.strip_suffix(".txt")) {
        return inner_ok(r);
    }
    if let Some(r) = rel.strip_prefix("particles/") {
        return [".pcf", ".txt"].iter().any(|e| r.strip_suffix(e).is_some_and(inner_ok));
    }
    false
}

/// Adds every path of the archive to `into` and, when given, what is needed to read the scripts / particle files
/// to `readable` (first definition of a path wins). A file that is not a VPK adds nothing.
pub fn read_vpk_dir(file: &Path, into: &mut HashSet<String>, readable: Option<&mut HashMap<String, VpkEntry>>) -> std::io::Result<()> {
    let buf = fs::read(file)?;
    scan_tree(&buf, file, into, readable);
    Ok(())
}

fn scan_tree(buf: &[u8], file: &Path, into: &mut HashSet<String>, mut readable: Option<&mut HashMap<String, VpkEntry>>) {
    let u32_at = |o: usize| u32::from_le_bytes([buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]);
    let u16_at = |o: usize| u16::from_le_bytes([buf[o], buf[o + 1]]);
    if buf.len() < 12 || u32_at(0) != 0x55aa_1234 {
        return;
    }
    let version = u32_at(4);
    let tree_size = u32_at(8) as usize;
    let header_size = if version == 2 { 28 } else { 12 };
    let mut pos = header_size;
    let end = buf.len().min(pos + tree_size);
    // NUL-terminated string at pos, clamped to the tree (a missing terminator ends at `end`).
    let read_str = |pos: &mut usize| -> String {
        let z = buf.get(*pos..).and_then(|s| s.iter().position(|&c| c == 0)).map_or(end, |i| (*pos + i).min(end));
        let s = if *pos < z { latin1(&buf[*pos..z]) } else { String::new() };
        *pos = z + 1;
        s
    };
    while pos < end {
        let ext = read_str(&mut pos);
        if ext.is_empty() {
            break;
        }
        loop {
            let dir = read_str(&mut pos);
            if dir.is_empty() {
                break;
            }
            let prefix = if dir == " " { String::new() } else { dir.to_lowercase() + "/" };
            loop {
                let name = read_str(&mut pos);
                if name.is_empty() {
                    break;
                }
                if pos + 18 > end {
                    return;
                }
                // crc(4) preload(2) archive(2) offset(4) length(4) terminator(2) + preload bytes
                let preload = u16_at(pos + 4) as usize;
                let archive = u16_at(pos + 6);
                let offset = u32_at(pos + 8);
                let length = u32_at(pos + 12);
                let preload_at = pos + 18;
                pos += 18 + preload;
                let rel = format!("{}{}.{}", prefix, name.to_lowercase(), ext.to_lowercase());
                if let Some(map) = readable.as_deref_mut() {
                    if !map.contains_key(&rel) && is_readable(&rel) && length < (1 << 24) {
                        let preload = (preload > 0).then(|| buf[preload_at..(preload_at + preload).min(buf.len())].to_vec());
                        map.insert(rel.clone(), VpkEntry { dir_file: file.to_path_buf(), archive, offset, length, preload, data_start: (header_size + tree_size) as u64 });
                    }
                }
                into.insert(rel);
            }
        }
    }
}

/// Content of a file recorded by read_vpk_dir (None when it cannot be read).
pub fn read_vpk_file(entry: &VpkEntry) -> Option<Vec<u8>> {
    let mut out = entry.preload.clone().unwrap_or_default();
    if entry.length > 0 {
        let embedded = entry.archive == 0x7fff;
        let file = if embedded { entry.dir_file.clone() } else { archive_path(&entry.dir_file, entry.archive) };
        let mut f = fs::File::open(file).ok()?;
        let start = (if embedded { entry.data_start } else { 0 }) + entry.offset as u64;
        // Check before allocating: a hostile length must not cost memory.
        if start.checked_add(entry.length as u64)? > f.metadata().ok()?.len() {
            return None;
        }
        f.seek(SeekFrom::Start(start)).ok()?;
        let at = out.len();
        out.resize(at + entry.length as usize, 0);
        f.read_exact(&mut out[at..]).ok()?;
    }
    Some(out)
}

/// `x_dir.vpk` -> `x_007.vpk` (suffix matched case-insensitively); any other name is kept.
fn archive_path(dir_file: &Path, archive: u16) -> PathBuf {
    let Some(name) = dir_file.file_name().and_then(|n| n.to_str()) else { return dir_file.to_path_buf() };
    match name.len().checked_sub(8).filter(|&i| name.is_char_boundary(i)) {
        Some(i) if name[i..].eq_ignore_ascii_case("_dir.vpk") => dir_file.with_file_name(format!("{}_{:03}.vpk", &name[..i], archive)),
        _ => dir_file.to_path_buf(),
    }
}

/// Index every *_dir.vpk found directly inside the given directories.
pub fn load_stock_index<P: AsRef<Path>>(dirs: &[P]) -> StockIndex {
    let mut idx = StockIndex::default();
    for d in dirs {
        let Ok(rd) = fs::read_dir(d) else { continue };
        // Node's readdirSync is alphabetically sorted (libuv scandir): do the same so "first wins" is stable.
        let mut names: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| e.file_name()).collect();
        names.sort();
        for n in names {
            let s = n.to_string_lossy();
            if s.len() >= 8 && s.is_char_boundary(s.len() - 8) && s[s.len() - 8..].eq_ignore_ascii_case("_dir.vpk") {
                idx.files.push(d.as_ref().join(&n));
            }
        }
    }
    for f in &idx.files {
        // corrupt vpk: ignore
        let _ = read_vpk_dir(f, &mut idx.set, Some(&mut idx.readable));
    }
    idx
}
