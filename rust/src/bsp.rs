//! Source engine BSP reader (lump directory, entity lump, texdata strings, static props, embedded pakfile) and the
//! native pakfile writer. Port of src/bsp.js.

use crate::crc32::crc32;
use crate::lzma::{decompress_raw, read_full_at};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

pub const LUMP_ENTITIES: usize = 0;
pub const LUMP_LIGHTING: usize = 8;
pub const LUMP_GAME: usize = 35;
pub const LUMP_PAKFILE: usize = 40;
pub const LUMP_CUBEMAPS: usize = 42;
pub const LUMP_TEXDATA_STRINGS: usize = 43;
pub const LUMP_LIGHTING_HDR: usize = 53;
const HEADER_SIZE: usize = 1036;

// No file we parse out of a pakfile (VMT, MDL, script, PCF...) gets near this: a hostile header can claim 4 GiB, or hide a
// 200 KB deflate stream that inflates to hundreds of MB.
const MAX_ENTRY: u32 = 1 << 29;

// All the readers below stay inside buffers whose length was checked first; a short read yields 0 rather than a panic.
pub(crate) fn u16le(b: &[u8], o: usize) -> u16 {
    b.get(o..o + 2).map_or(0, |s| u16::from_le_bytes([s[0], s[1]]))
}
pub(crate) fn u32le(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4).map_or(0, |s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}
pub(crate) fn i32le(b: &[u8], o: usize) -> i32 {
    u32le(b, o) as i32
}

/// Buffer.toString('latin1').
pub fn latin1(b: &[u8]) -> String {
    b.iter().map(|&c| c as char).collect()
}

/// Lowercase with forward slashes: the key form of every path in a pakfile and in the static prop table.
fn norm_path(s: &str) -> String {
    s.to_lowercase().replace('\\', "/")
}

#[derive(Debug, Clone, Copy)]
pub struct Lump {
    pub ofs: i32,
    pub len: i32,
    pub version: i32,
    pub uncompressed: u32,
}

pub struct Bsp {
    file: File,
    pub path: String,
    pub size: u64,
    pub version: i32,
    pub lumps: Vec<Lump>,
    ent_text: OnceLock<String>,
}

/// Static props: `(model, skins)` in the order the models appear in the lump; skins in insertion order,
/// -1 meaning "unknown, keep every skin".
pub type StaticProps = Vec<(String, Vec<i32>)>;

impl Bsp {
    pub fn open(path: &Path) -> Result<Bsp, String> {
        let shown = path.display().to_string();
        let file = File::open(path).map_err(|e| format!("{e} ({shown})"))?;
        let size = file.metadata().map_err(|e| e.to_string())?.len();
        let mut bsp = Bsp { file, path: shown.clone(), size, version: 0, lumps: Vec::new(), ent_text: OnceLock::new() };
        let hdr = bsp.read(0, HEADER_SIZE as i64)?;
        if hdr.len() < HEADER_SIZE || &hdr[0..4] != b"VBSP" {
            return Err(format!("Not a Source BSP: {shown}"));
        }
        bsp.version = i32le(&hdr, 4);
        bsp.lumps = (0..64)
            .map(|i| {
                let o = 8 + i * 16;
                Lump { ofs: i32le(&hdr, o), len: i32le(&hdr, o + 4), version: i32le(&hdr, o + 8), uncompressed: u32le(&hdr, o + 12) }
            })
            .collect();
        Ok(bsp)
    }

    /// Up to `len` bytes at `ofs`; empty for an offset outside the file or a non-positive length.
    pub fn read(&self, ofs: i64, len: i64) -> Result<Vec<u8>, String> {
        if ofs < 0 || len <= 0 || ofs as u64 >= self.size {
            return Ok(Vec::new());
        }
        let n = (len as u64).min(self.size - ofs as u64) as usize;
        let mut buf = vec![0u8; n];
        let got = read_full_at(&self.file, &mut buf, ofs as u64).map_err(|e| e.to_string())?;
        buf.truncate(got);
        Ok(buf)
    }

    /// Valve LZMA wrapper: 'LZMA' + actualSize + lzmaSize + 5 props bytes. Anything else is returned as is.
    pub fn unwrap(buf: Vec<u8>) -> Result<Vec<u8>, String> {
        if buf.len() > 17 && &buf[0..4] == b"LZMA" {
            return Ok(decompress_raw(&buf[12..17], u32le(&buf, 4) as u64, &buf, 17)?);
        }
        Ok(buf)
    }

    pub fn read_lump(&self, i: usize) -> Result<Vec<u8>, String> {
        match self.lumps.get(i) {
            Some(l) if l.len > 0 => Bsp::unwrap(self.read(l.ofs as i64, l.len as i64)?),
            _ => Ok(Vec::new()),
        }
    }

    /// True when the lumps are LZMA-compressed (bspzip -repack -compress).
    pub fn is_compressed(&self) -> Result<bool, String> {
        Ok(self.read(self.lumps[LUMP_ENTITIES].ofs as i64, 4)? == b"LZMA")
    }

    /// Raw entity lump text (latin1), read once.
    pub fn entity_text(&self) -> Result<&str, String> {
        if let Some(t) = self.ent_text.get() {
            return Ok(t);
        }
        let text = latin1(&self.read_lump(LUMP_ENTITIES)?);
        Ok(self.ent_text.get_or_init(|| text))
    }

    /// Entity lump as `[key, value]` lists (keys lowercased), one per entity.
    pub fn entities(&self) -> Result<Vec<Vec<(String, String)>>, String> {
        Ok(parse_entities(self.entity_text()?))
    }

    /// Material names used by brushes, displacements, overlays...
    pub fn texdata_strings(&self) -> Result<Vec<String>, String> {
        Ok(self.read_lump(LUMP_TEXDATA_STRINGS)?.split(|&b| b == 0).filter(|s| !s.is_empty()).map(latin1).collect())
    }

    /// Static props (skin is at offset 32 of the prop struct in every lump version).
    pub fn static_props(&self) -> Result<StaticProps, String> {
        let dir = self.read_lump(LUMP_GAME)?;
        let mut props = PropTable::default();
        if dir.len() < 4 {
            return Ok(Vec::new());
        }
        let n = i32le(&dir, 0) as i64;
        let mut i = 0i64;
        while i < n && (4 + i * 16 + 16) as usize <= dir.len() {
            let o = (4 + i * 16) as usize;
            if &dir[o..o + 4] != b"prps" {
                i += 1; // 'sprp' little-endian
                continue;
            }
            let flags = u16le(&dir, o + 4);
            let ofs = i32le(&dir, o + 8) as i64;
            let mut len = i32le(&dir, o + 12) as i64;
            // compressed game lump: filelen is the uncompressed size, the real length runs up to the next lump
            if flags & 1 != 0 && i + 1 < n && (4 + (i + 1) * 16 + 16) as usize <= dir.len() {
                len = i32le(&dir, (4 + (i + 1) * 16 + 8) as usize) as i64 - ofs;
            }
            let data = Bsp::unwrap(self.read(ofs, len)?)?;
            if data.len() < 4 {
                break;
            }
            let dlen = data.len() as i64;
            let mut p = 4i64;
            let dict_count = i32le(&data, 0);
            let mut names: Vec<String> = Vec::new();
            let mut k = 0;
            while k < dict_count && p + 128 <= dlen {
                let at = p as usize;
                let end = data[at..at + 128].iter().position(|&b| b == 0).unwrap_or(128);
                let name = latin1(&data[at..at + end]);
                props.reset(&norm_path(&name));
                names.push(name);
                k += 1;
                p += 128;
            }
            if p + 4 > dlen {
                break;
            }
            let leaf_count = i32le(&data, p as usize) as i64;
            p += 4 + leaf_count * 2;
            if p + 4 > dlen {
                break;
            }
            if p < 0 {
                return Err("The value of \"offset\" is out of range.".to_string()); // what Buffer.readInt32LE raises
            }
            let prop_count = i32le(&data, p as usize) as i64;
            p += 4;
            let stride = if prop_count > 0 { (dlen - p) / prop_count } else { 0 };
            let skins_known = (36..=128).contains(&stride) && dlen - p == stride * prop_count;
            if skins_known {
                for k in 0..prop_count {
                    let s = (p + k * stride) as usize;
                    if let Some(model) = names.get(u16le(&data, s + 24) as usize) {
                        props.add_skin(&norm_path(model), i32le(&data, s + 32));
                    }
                }
            } else {
                props.add_skin_everywhere(-1); // -1 = unknown, keep every skin
            }
            break;
        }
        Ok(props.into_vec())
    }

    /// File names (`c<x>_<y>_<z>`, no extension) of the cubemaps the engine asks for: one per env_cubemap.
    pub fn cubemap_names(&self) -> Result<Vec<String>, String> {
        let lump = self.read_lump(LUMP_CUBEMAPS)?;
        Ok(lump.chunks_exact(16).map(|s| format!("c{}_{}_{}", i32le(s, 0), i32le(s, 4), i32le(s, 8))).collect())
    }

    /// Embedded pakfile (an owned copy: the caller keeps it next to the BSP).
    pub fn pak(&self) -> Result<Pak, String> {
        let l = self.lumps[LUMP_PAKFILE];
        Ok(Pak::new(self.read(l.ofs as i64, l.len as i64)?))
    }
}

/// An insertion-ordered map model -> set of skins (what a JS Map of Sets gives).
#[derive(Default)]
struct PropTable {
    index: HashMap<String, usize>,
    rows: Vec<(String, Vec<i32>)>,
    seen: Vec<HashSet<i32>>,
}

impl PropTable {
    /// `Map.set(name, new Set())`: a repeated name keeps its place and loses its skins.
    fn reset(&mut self, name: &str) {
        match self.index.get(name) {
            Some(&i) => {
                self.rows[i].1.clear();
                self.seen[i].clear();
            }
            None => {
                self.index.insert(name.to_string(), self.rows.len());
                self.rows.push((name.to_string(), Vec::new()));
                self.seen.push(HashSet::new());
            }
        }
    }
    fn add(&mut self, i: usize, skin: i32) {
        if self.seen[i].insert(skin) {
            self.rows[i].1.push(skin);
        }
    }
    fn add_skin(&mut self, name: &str, skin: i32) {
        if let Some(&i) = self.index.get(name) {
            self.add(i, skin);
        }
    }
    fn add_skin_everywhere(&mut self, skin: i32) {
        for i in 0..self.rows.len() {
            self.add(i, skin);
        }
    }
    fn into_vec(self) -> StaticProps {
        self.rows
    }
}

/// The `{ "key" "value" ... }` blocks of an entity lump.
pub fn parse_entities(text: &str) -> Vec<Vec<(String, String)>> {
    static BLOCK: OnceLock<Regex> = OnceLock::new();
    static PAIR: OnceLock<Regex> = OnceLock::new();
    let block = BLOCK.get_or_init(|| Regex::new(r"\{([^{}]*)\}").expect("static regex"));
    // JS \s on latin1 text: tab, LF, VT, FF, CR, space, NBSP (not U+0085, which the regex crate would also count)
    let pair = PAIR.get_or_init(|| Regex::new("\"([^\"\r\n]*)\"[\t\n\x0B\x0C\r \u{A0}]+\"([^\"\r\n]*)\"").expect("static regex"));
    let mut out = Vec::new();
    for b in block.captures_iter(text) {
        let pairs: Vec<(String, String)> = pair.captures_iter(&b[1]).map(|m| (m[1].to_lowercase(), m[2].to_string())).collect();
        if !pairs.is_empty() {
            out.push(pairs);
        }
    }
    out
}

struct Entry {
    name: String,
    /// Lowercased name: how the pakfile is looked up.
    key: String,
    method: u16,
    csize: u32,
    usize: u32,
    offset: u32,
}

/// Tiny zip reader (stored / deflate / lzma entries), enough for BSP pakfiles.
pub struct Pak {
    buf: Vec<u8>,
    /// Entries that exist but could not be read (reported once, by the scraper), in the order they failed.
    damaged: Mutex<Vec<String>>,
    /// Entries in directory order; the key is the lowercased path.
    entries: Vec<Entry>,
    index: HashMap<String, usize>,
}

/// Position of the end-of-central-directory record, searched backwards over the last 64 KiB.
fn find_eocd(buf: &[u8]) -> Option<usize> {
    let last = buf.len().checked_sub(22)?;
    (last.saturating_sub(65535)..=last).rev().find(|&i| u32le(buf, i) == 0x0605_4b50)
}

impl Pak {
    pub fn new(buf: Vec<u8>) -> Pak {
        let mut pak = Pak { buf, damaged: Mutex::new(Vec::new()), entries: Vec::new(), index: HashMap::new() };
        let Some(e) = find_eocd(&pak.buf) else { return pak };
        let b = &pak.buf;
        let count = u16le(b, e + 10);
        let mut p = u32le(b, e + 16) as usize;
        let mut found = Vec::new();
        for _ in 0..count {
            if p + 46 > b.len() || u32le(b, p) != 0x0201_4b50 {
                break;
            }
            let nl = u16le(b, p + 28) as usize;
            let xl = u16le(b, p + 30) as usize;
            let cl = u16le(b, p + 32) as usize;
            let name = latin1(&b[(p + 46).min(b.len())..(p + 46 + nl).min(b.len())]).replace('\\', "/");
            let key = name.to_lowercase();
            found.push(Entry { name, key, method: u16le(b, p + 10), csize: u32le(b, p + 20), usize: u32le(b, p + 24), offset: u32le(b, p + 42) });
            p += 46 + nl + xl + cl;
        }
        for en in found {
            // Map.set: a repeated name replaces the entry but keeps its place
            match pak.index.get(&en.key) {
                Some(&i) => pak.entries[i] = en,
                None => {
                    pak.index.insert(en.key.clone(), pak.entries.len());
                    pak.entries.push(en);
                }
            }
        }
        pak
    }

    /// `rel` is a lowercase, forward-slash path.
    pub fn has(&self, rel: &str) -> bool {
        self.index.contains_key(rel)
    }

    pub fn size(&self) -> usize {
        self.entries.len()
    }

    /// The (lowercased) paths of the entries, in directory order.
    pub fn names(&self) -> impl Iterator<Item = &str> + '_ {
        self.entries.iter().map(|e| e.key.as_str())
    }

    /// Paths (original case) of the entries that could not be read so far.
    pub fn damaged(&self) -> Vec<String> {
        self.damaged.lock().map(|d| d.clone()).unwrap_or_default()
    }

    /// Content of an entry; None when it is absent or damaged. A bad entry must not abort the analysis of the whole map.
    pub fn read(&self, rel: &str) -> Option<Vec<u8>> {
        let en = &self.entries[*self.index.get(rel)?];
        match self.read_entry(en) {
            Ok(d) => Some(d),
            Err(_) => {
                if let Ok(mut d) = self.damaged.lock() {
                    if !d.contains(&en.name) {
                        d.push(en.name.clone());
                    }
                }
                None
            }
        }
    }

    fn read_entry(&self, en: &Entry) -> Result<Vec<u8>, String> {
        let b = &self.buf;
        let o = en.offset as usize;
        if o + 30 > b.len() || u32le(b, o) != 0x0403_4b50 {
            return Err("bad local header".to_string());
        }
        if en.usize > MAX_ENTRY {
            return Err("entry too large".to_string());
        }
        let start = o + 30 + u16le(b, o + 26) as usize + u16le(b, o + 28) as usize;
        let data = &b[start.min(b.len())..(start + en.csize as usize).min(b.len())];
        match en.method {
            0 => Ok(data.to_vec()),
            // a stream longer than declared is refused
            8 => {
                let limit = en.usize.max(1) as u64;
                let mut out = Vec::new();
                flate2::read::DeflateDecoder::new(data).take(limit + 1).read_to_end(&mut out).map_err(|e| e.to_string())?;
                if out.len() as u64 > limit {
                    return Err("inflated data larger than declared".to_string());
                }
                Ok(out)
            }
            14 => {
                // zip-lzma: version(2) propsSize(2) props(5) stream
                if data.len() < 4 {
                    return Err("short lzma entry".to_string());
                }
                let ps = u16le(data, 2) as usize;
                let props = &data[4..(4 + ps).min(data.len())];
                Ok(decompress_raw(props, en.usize as u64, data, 4 + ps)?)
            }
            m => Err(format!("unsupported method {m}")),
        }
    }
}

/// A file to put in the pakfile: `rel` is the path inside it, `abs` where the content is read from.
pub struct PackFile {
    pub rel: String,
    pub abs: std::path::PathBuf,
}

/// An entry of an existing pakfile: its central directory record as it is, and what is needed to find its content.
pub(crate) struct OldEntry {
    pub central: Vec<u8>,
    pub name: String,
    pub csize: u32,
    pub offset: u32,
}

pub(crate) fn set_u16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}
pub(crate) fn set_u32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
pub(crate) fn to_u32(v: usize, what: &str) -> Result<u32, String> {
    u32::try_from(v).map_err(|_| format!("The value of \"{what}\" is out of range."))
}

/// Buffer.from(name, 'latin1'): the low byte of every UTF-16 code unit.
fn latin1_bytes(s: &str) -> Vec<u8> {
    s.encode_utf16().map(|u| u as u8).collect()
}

/// Central directory of a pakfile that is about to be rewritten: anything unusual is an error, not a guess.
pub(crate) fn central_directory(zip: &[u8]) -> Result<Vec<OldEntry>, String> {
    let mut old: Vec<OldEntry> = Vec::new();
    match find_eocd(zip) {
        Some(eocd) => {
            let mut p = u32le(zip, eocd + 16) as usize;
            for _ in 0..u16le(zip, eocd + 10) {
                if p + 46 > zip.len() || u32le(zip, p) != 0x0201_4b50 {
                    return Err("pakfile: corrupted central directory".to_string());
                }
                let nl = u16le(zip, p + 28) as usize;
                let xl = u16le(zip, p + 30) as usize;
                let cl = u16le(zip, p + 32) as usize;
                if u16le(zip, p + 8) & 8 != 0 {
                    return Err("pakfile: data descriptors are not supported".to_string());
                }
                let name = latin1(&zip[(p + 46).min(zip.len())..(p + 46 + nl).min(zip.len())]).replace('\\', "/").to_lowercase();
                old.push(OldEntry { central: zip[p..(p + 46 + nl + xl + cl).min(zip.len())].to_vec(), name, csize: u32le(zip, p + 20), offset: u32le(zip, p + 42) });
                p += 46 + nl + xl + cl;
            }
        }
        None if zip.len() > 22 => return Err("pakfile: end of central directory not found".to_string()),
        None => {}
    }
    Ok(old)
}

/// End-of-central-directory record: `cd_len` bytes of directory starting at `cd_at`.
pub(crate) fn end_record(entries: usize, cd_len: usize, cd_at: usize) -> Result<[u8; 22], String> {
    let n = u16::try_from(entries).map_err(|_| "pakfile: too many entries".to_string())?;
    let mut end = [0u8; 22];
    set_u32(&mut end, 0, 0x0605_4b50);
    set_u16(&mut end, 8, n);
    set_u16(&mut end, 10, n);
    set_u32(&mut end, 12, to_u32(cd_len, "value")?);
    set_u32(&mut end, 16, to_u32(cd_at, "value")?);
    Ok(end)
}

/// The offsets the game lump holds (absolute, unlike everything else in a lump), as `(where in the file, offset)`.
fn game_offsets(bsp: &Bsp) -> Result<Vec<(i64, i64)>, String> {
    let l = bsp.lumps[LUMP_GAME];
    let count = i32le(&bsp.read(l.ofs as i64, 4.min(l.len as i64))?, 0).max(0) as i64;
    let dir = bsp.read(l.ofs as i64, (4 + count * 16).min(l.len as i64))?;
    Ok((12..dir.len().saturating_sub(3)).step_by(16).map(|at| (l.ofs as i64 + at as i64, i32le(&dir, at) as i64)).collect())
}

/// Add / replace files in the pakfile of a BSP without any external tool.
/// Existing entries are carried over byte for byte; new ones are stored uncompressed. `copies` lists existing entries to
/// have under a second name too, as `(existing, second name)`, both lowercase: they are not counted in the result.
/// `dest` may not be the same file as `src`. Returns `(added, replaced)`; like the JS, `added` goes negative when the
/// old pakfile listed a name twice and a new file replaces both.
pub fn pack_files(src: &Path, dest: &Path, files: &[PackFile], copies: &[(String, String)]) -> Result<(i64, usize), String> {
    let bsp = Bsp::open(src)?;
    let lump = bsp.lumps[LUMP_PAKFILE];
    let head = bsp.read(0, HEADER_SIZE as i64)?;
    let zip = if lump.len > 0 { bsp.read(lump.ofs as i64, lump.len as i64)? } else { Vec::new() };

    let old = central_directory(&zip)?;

    // Map semantics: the last file wins, the first position stays
    let mut incoming: Vec<(String, &PackFile)> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for f in files {
        let key = norm_path(&f.rel);
        match at.get(&key) {
            Some(&i) => incoming[i].1 = f,
            None => {
                at.insert(key.clone(), incoming.len());
                incoming.push((key, f));
            }
        }
    }

    let mut parts: Vec<Vec<u8>> = Vec::new();
    let mut central: Vec<Vec<u8>> = Vec::new();
    let mut pos = 0usize;
    let mut replaced = 0usize;
    // offsets of the local header, of the content, and of its end
    let find = |e: &OldEntry| {
        let o = e.offset as usize;
        if o + 30 > zip.len() || u32le(&zip, o) != 0x0403_4b50 {
            return Err(format!("pakfile: bad local header for {}", e.name));
        }
        let data = (o + 30 + u16le(&zip, o + 26) as usize + u16le(&zip, o + 28) as usize).min(zip.len());
        Ok((o, data, (data + e.csize as usize).min(zip.len())))
    };
    for e in &old {
        if at.contains_key(&e.name) {
            replaced += 1;
            continue;
        }
        let (o, _, end) = find(e)?;
        let local = zip[o..end].to_vec();
        let mut c = e.central.clone();
        set_u32(&mut c, 42, to_u32(pos, "value")?);
        pos += local.len();
        parts.push(local);
        central.push(c);
    }
    for (from, to) in copies {
        let e = old.iter().rfind(|e| e.name == *from).ok_or_else(|| format!("pakfile: no entry {from}"))?;
        let (o, data, end) = find(e)?;
        let name = latin1_bytes(to);
        let nl = u16::try_from(name.len()).map_err(|_| "The value of \"value\" is out of range.".to_string())?;
        // same content, same compression: only the name changes, and the extra fields (padding) go away
        let mut local = zip[o..o + 30].to_vec();
        set_u16(&mut local, 26, nl);
        set_u16(&mut local, 28, 0);
        local.extend_from_slice(&name);
        local.extend_from_slice(&zip[data..end]);
        let mut c = e.central[..46].to_vec();
        set_u16(&mut c, 28, nl);
        set_u32(&mut c, 30, 0); // extra and comment lengths
        set_u32(&mut c, 42, to_u32(pos, "value")?);
        c.extend_from_slice(&name);
        pos += local.len();
        parts.push(local);
        central.push(c);
    }
    for (name, f) in &incoming {
        let data = std::fs::read(&f.abs).map_err(|e| format!("{e}, open '{}'", f.abs.display()))?;
        let name_buf = latin1_bytes(name);
        let crc = crc32(&data);
        let size = to_u32(data.len(), "value")?;
        let nl = u16::try_from(name_buf.len()).map_err(|_| "The value of \"value\" is out of range.".to_string())?;
        let mut local = vec![0u8; 30];
        set_u32(&mut local, 0, 0x0403_4b50);
        set_u16(&mut local, 4, 10); // version needed; flags, method (stored), time, date = 0
        set_u32(&mut local, 14, crc);
        set_u32(&mut local, 18, size);
        set_u32(&mut local, 22, size);
        set_u16(&mut local, 26, nl);
        let mut c = vec![0u8; 46];
        set_u32(&mut c, 0, 0x0201_4b50);
        set_u16(&mut c, 4, 20);
        set_u16(&mut c, 6, 10);
        set_u32(&mut c, 16, crc);
        set_u32(&mut c, 20, size);
        set_u32(&mut c, 24, size);
        set_u16(&mut c, 28, nl);
        set_u32(&mut c, 42, to_u32(pos, "value")?);
        c.extend_from_slice(&name_buf);
        pos += 30 + name_buf.len() + data.len();
        local.extend_from_slice(&name_buf);
        parts.push(local);
        parts.push(data);
        central.push(c);
    }
    let cd: Vec<u8> = central.concat();
    let end = end_record(central.len(), cd.len(), pos)?;

    // The new pakfile goes at the end of the file. What follows the old one (usually nothing) moves down over it, by a multiple
    // of 4 to stay aligned. If something shares bytes with it, nothing moves and the old pakfile becomes dead space.
    let size = bsp.size as i64;
    let (pak_at, pak_end) = (lump.ofs as i64, lump.ofs as i64 + lump.len as i64);
    let game = game_offsets(&bsp)?;
    let others = || bsp.lumps.iter().enumerate().filter(|(i, l)| *i != LUMP_PAKFILE && l.len > 0).map(|(_, l)| (l.ofs as i64, l.ofs as i64 + l.len as i64));
    let apart = lump.len > 0
        && pak_end <= size
        && others().all(|(from, to)| to <= pak_at || from >= pak_end)
        && game.iter().all(|&(at, ofs)| if at >= pak_end { ofs == 0 || ofs >= pak_end } else { ofs <= pak_at });
    let mut tail = if apart { bsp.read(pak_end, size - pak_end)? } else { Vec::new() };
    if tail.len() <= 4 && others().all(|(_, to)| to <= pak_at) {
        tail.clear(); // mere padding
    }
    let (keep, shift) = if apart { (pak_at, (pak_end - pak_at) / 4 * 4) } else { (size, 0) };
    let gap = if tail.is_empty() { 0 } else { pak_end - shift - keep };
    let end_of_rest = keep + gap + tail.len() as i64;
    let pad = (4 - end_of_rest.rem_euclid(4)) % 4;

    let to_i32 = |v: i64| i32::try_from(v).map_err(|_| "The value of \"value\" is out of range.".to_string());
    let mut hdr = head;
    if !tail.is_empty() {
        for (i, l) in bsp.lumps.iter().enumerate().filter(|(_, l)| l.ofs as i64 >= pak_end) {
            hdr[8 + i * 16..12 + i * 16].copy_from_slice(&to_i32(l.ofs as i64 - shift)?.to_le_bytes());
        }
        for &(at, ofs) in game.iter().filter(|(at, ofs)| *at >= pak_end && *ofs >= pak_end) {
            let at = (at - pak_end) as usize;
            tail[at..at + 4].copy_from_slice(&to_i32(ofs - shift)?.to_le_bytes());
        }
    }
    hdr[8 + LUMP_PAKFILE * 16..12 + LUMP_PAKFILE * 16].copy_from_slice(&to_i32(end_of_rest + pad)?.to_le_bytes());
    hdr[12 + LUMP_PAKFILE * 16..16 + LUMP_PAKFILE * 16].copy_from_slice(&to_i32((pos + cd.len() + 22) as i64)?.to_le_bytes());

    let mut out = std::io::BufWriter::with_capacity(1 << 20, File::create(dest).map_err(|e| format!("{e}, open '{}'", dest.display()))?);
    let io = |e: std::io::Error| e.to_string();
    out.write_all(&hdr).map_err(io)?;
    let mut chunk = vec![0u8; 1 << 22];
    let mut done = HEADER_SIZE as i64;
    while done < keep {
        let want = (chunk.len() as i64).min(keep - done) as usize;
        let n = crate::lzma::read_at(&bsp.file, &mut chunk[..want], done as u64).map_err(io)?;
        if n == 0 {
            return Err("unexpected end of BSP".to_string());
        }
        out.write_all(&chunk[..n]).map_err(io)?;
        done += n as i64;
    }
    out.write_all(&vec![0u8; gap as usize]).map_err(io)?;
    out.write_all(&tail).map_err(io)?;
    out.write_all(&vec![0u8; pad as usize]).map_err(io)?;
    for b in &parts {
        out.write_all(b).map_err(io)?;
    }
    out.write_all(&cd).map_err(io)?;
    out.write_all(&end).map_err(io)?;
    out.flush().map_err(io)?;
    Ok((incoming.len() as i64 - replaced as i64, replaced))
}
