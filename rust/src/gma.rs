//! Garry's Mod addon (.gma) reader + workshop index: which installed workshop item provides which file.
//! Handles raw GMAs ("GMAD") and LZMA-compressed ones (workshop *_legacy.bin). Port of src/gma.js.

use crate::lzma::{read_full_at, FileSource, LzmaDecoder, LzmaError};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

const INDEX_VERSION: u64 = 2;

/// The two ways a header parse stops: the buffer is too short (read more and retry), or the file is not a GMA.
#[derive(Debug, Clone, PartialEq)]
pub enum GmaError {
    NeedMore,
    Other(String),
}

impl std::fmt::Display for GmaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GmaError::NeedMore => f.write_str("need more data"),
            GmaError::Other(m) => f.write_str(m),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GmaFile {
    /// Lowercase, forward slashes.
    pub path: String,
    pub size: u64,
    pub crc: u32,
    /// Offset inside the data section.
    pub offset: u64,
}

#[derive(Debug, Clone)]
pub struct GmaHeader {
    pub name: String,
    pub author: String,
    pub type_: String,
    /// `tags` of the JSON description, as found (an empty array when absent).
    pub tags: Value,
    pub files: Vec<GmaFile>,
    pub data_offset: usize,
    /// Set by `read_gma` (always false for `parse_header`).
    pub compressed: bool,
}

/// Console / report text: no control characters, at most 120 UTF-16 units (a cut surrogate pair becomes U+FFFD,
/// what a lone surrogate turns into when it is written out).
fn tidy(s: &str) -> String {
    let mut out = String::new();
    let mut units = 0;
    for c in s.chars().filter(|&c| !matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}' | '\u{9b}')) {
        let n = c.len_utf16();
        if units + n > 120 {
            if units < 120 {
                out.push('\u{FFFD}');
            }
            break;
        }
        out.push(c);
        units += n;
    }
    out
}

/// `String(v)` of a parsed JSON value.
fn js_string(v: &Value) -> String {
    match v {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(|x| if x.is_null() { String::new() } else { js_string(x) }).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

fn u32at(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4).map_or(0, |s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// Parse the GMA header + file table from a buffer that holds the beginning of the (decompressed) file.
pub fn parse_header(buf: &[u8]) -> Result<GmaHeader, GmaError> {
    if buf.len() < 22 {
        return Err(GmaError::NeedMore);
    }
    if &buf[0..4] != b"GMAD" {
        return Err(GmaError::Other("not a GMA".to_string()));
    }
    let version = buf[4];
    let mut p = 5 + 8 + 8; // steamid + timestamp
    let str_at = |p: &mut usize| -> Result<String, GmaError> {
        let end = buf.get(*p..).and_then(|r| r.iter().position(|&b| b == 0)).ok_or(GmaError::NeedMore)? + *p;
        let s = String::from_utf8_lossy(&buf[*p..end]).into_owned();
        *p = end + 1;
        Ok(s)
    };
    if version > 1 {
        while !str_at(&mut p)?.is_empty() { /* required content, unused */ }
    }
    let name = str_at(&mut p)?;
    let desc = str_at(&mut p)?;
    let author = str_at(&mut p)?;
    p += 4; // addon version
    let mut files = Vec::new();
    let mut offset = 0u64;
    loop {
        if p + 4 > buf.len() {
            return Err(GmaError::NeedMore);
        }
        let num = u32at(buf, p);
        p += 4;
        if num == 0 {
            break;
        }
        let fpath = str_at(&mut p)?;
        if p + 12 > buf.len() {
            return Err(GmaError::NeedMore);
        }
        let size = u32at(buf, p) as u64 + (u32at(buf, p + 4) as u64) * 4_294_967_296;
        let crc = u32at(buf, p + 8);
        p += 12;
        files.push(GmaFile { path: fpath.replace('\\', "/").to_lowercase(), size, crc, offset });
        offset = offset.saturating_add(size);
    }
    let mut type_ = String::new();
    let mut tags = Value::Array(Vec::new());
    if let Ok(Value::Object(j)) = serde_json::from_str::<Value>(&desc) {
        // plain text descriptions fail to parse and keep the defaults
        if let Some(t) = j.get("type").filter(|t| truthy(t)) {
            type_ = js_string(t);
        }
        if let Some(t) = j.get("tags").filter(|t| truthy(t)) {
            tags = t.clone();
        }
    }
    Ok(GmaHeader { name: tidy(&name), author: tidy(&author), type_: tidy(&type_), tags, files, data_offset: p, compressed: false })
}

/// Read header + table of a .gma / _legacy.bin file, decoding as little as possible.
pub fn read_gma(file: &Path) -> Result<GmaHeader, String> {
    let fd = File::open(file).map_err(|e| format!("{e}, open '{}'", file.display()))?;
    let size = fd.metadata().map_err(|e| e.to_string())?.len();
    let mut magic = [0u8; 4];
    read_full_at(&fd, &mut magic, 0).map_err(|e| e.to_string())?;
    let compressed = &magic != b"GMAD";
    let mut want: u64 = 1 << 16;
    loop {
        let head;
        let exhausted;
        if !compressed {
            let mut h = vec![0u8; want.min(size) as usize];
            let n = read_full_at(&fd, &mut h, 0).map_err(|e| e.to_string())?;
            h.truncate(n);
            exhausted = h.len() as u64 >= size;
            head = h;
        } else {
            // the table sits at the start of the stream: decode only a prefix (restart with a bigger one if needed)
            let mut dec = LzmaDecoder::alone_file(fd.try_clone().map_err(|e| e.to_string())?)?;
            let cap = want.min(dec.win_size() as u64 - 512);
            match dec.decode_to(cap) {
                Ok(_) | Err(LzmaError::NeedInput) => {}
                Err(e) => return Err(e.to_string()),
            }
            head = dec.get_range(0, dec.total().min(cap) as usize)?;
            exhausted = dec.finished || cap < want;
        }
        match parse_header(&head) {
            Ok(mut h) => {
                h.compressed = compressed;
                return Ok(h);
            }
            Err(GmaError::NeedMore) => {
                if want >= (1 << 26) {
                    return Err("GMA file table too large".to_string()); // 64 MB: far beyond any real addon
                }
                if exhausted {
                    return Err("truncated GMA (or file table larger than the LZMA window)".to_string());
                }
            }
            Err(GmaError::Other(m)) => return Err(m),
        }
        want *= 4;
    }
}

/// path.resolve(): absolute and lexically normalised (`.` and `..` folded), no symlink lookups.
fn resolve(p: &Path) -> PathBuf {
    let abs = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(p) };
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::ParentDir => {
                if !matches!(out.components().next_back(), Some(Component::RootDir | Component::Prefix(_)) | None) {
                    out.pop();
                }
            }
            Component::CurDir => {}
            c => out.push(c.as_os_str()),
        }
    }
    out
}

/// Sorted by byte order like libuv's scandir, so the order does not depend on the file system.
fn list_dir(dir: &Path) -> Option<Vec<String>> {
    let mut names: Vec<String> = std::fs::read_dir(dir).ok()?.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    Some(names)
}

fn mtime_ms(md: &std::fs::Metadata) -> f64 {
    md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0.0, |d| d.as_secs() as f64 * 1e3 + d.subsec_nanos() as f64 / 1e6)
}

/// One scanned addon, as the index keeps it (and as the json cache stores it).
#[derive(Debug, Clone)]
struct Entry {
    size: u64,
    mtime: f64,
    id: String,
    name: String,
    compressed: bool,
    data_offset: u64,
    files: Vec<(String, u64, u32)>,
    error: Option<String>,
}

impl Entry {
    fn from_json(v: &Value) -> Option<Entry> {
        let num = |k: &str| v.get(k).and_then(|x| x.as_u64().or_else(|| x.as_f64().map(|f| f as u64)));
        let files = v
            .get("files")?
            .as_array()?
            .iter()
            .map(|f| {
                let f = f.as_array()?;
                Some((f.first()?.as_str()?.to_string(), f.get(1)?.as_u64()?, f.get(2)?.as_u64()? as u32))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Entry {
            size: num("size")?,
            mtime: v.get("mtime")?.as_f64()?,
            id: v.get("id")?.as_str()?.to_string(),
            name: v.get("name")?.as_str()?.to_string(),
            compressed: v.get("compressed")?.as_bool()?,
            data_offset: num("dataOffset")?,
            files,
            error: v.get("error").and_then(|e| e.as_str()).map(String::from),
        })
    }

    fn to_json(&self) -> Value {
        let mut m = serde_json::Map::new();
        m.insert("size".into(), self.size.into());
        m.insert("mtime".into(), serde_json::Number::from_f64(self.mtime).map_or(Value::Null, Value::Number));
        m.insert("id".into(), self.id.clone().into());
        m.insert("name".into(), self.name.clone().into());
        m.insert("compressed".into(), self.compressed.into());
        m.insert("dataOffset".into(), self.data_offset.into());
        m.insert("files".into(), Value::Array(self.files.iter().map(|(p, s, c)| Value::Array(vec![p.clone().into(), (*s).into(), (*c).into()])).collect()));
        if let Some(e) = &self.error {
            m.insert("error".into(), e.clone().into());
        }
        Value::Object(m)
    }
}

#[derive(Debug, Clone)]
pub struct Addon {
    pub file: String,
    pub id: String,
    pub name: String,
    pub compressed: bool,
    pub data_offset: u64,
    pub mtime: f64,
    pub files: Vec<GmaFile>,
}

/// A copy of a file inside an addon, with the size the addon stores it at.
pub struct AddonCopy<'a> {
    pub addon: &'a Addon,
    pub size: u64,
}

/// A file extracted from an addon into the cache: where it is, and which addon (index in `WorkshopIndex::addons`).
#[derive(Debug, Clone)]
pub struct Extracted {
    pub path: PathBuf,
    pub addon: usize,
}

pub struct WorkshopIndex {
    gamepath: PathBuf,
    cache_dir: PathBuf,
    index_file: PathBuf,
    pub addons: Vec<Addon>,
    /// rel -> (addon index, file index) list
    pub by_path: HashMap<String, Vec<(usize, usize)>>,
    pub errors: Vec<String>,
    /// addon file -> decoder positioned somewhere in its stream
    decoders: HashMap<String, LzmaDecoder<FileSource>>,
}

impl WorkshopIndex {
    /// `gamepath`: .../GarrysMod/garrysmod. `cache_dir`: where the index and extracted files go (default: the app cache).
    pub fn new(gamepath: &Path, cache_dir: Option<PathBuf>) -> WorkshopIndex {
        let cache_dir = cache_dir.unwrap_or_else(crate::paths::cache_dir);
        // one index per game install, so scanning another game folder never clobbers this one
        let digest = Sha256::digest(resolve(gamepath).to_string_lossy().to_lowercase().as_bytes());
        let tag: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
        WorkshopIndex {
            gamepath: gamepath.to_path_buf(),
            index_file: cache_dir.join(format!("workshop-index-{tag}.json")),
            cache_dir,
            addons: Vec::new(),
            by_path: HashMap::new(),
            errors: Vec::new(),
            decoders: HashMap::new(),
        }
    }

    /// Candidate GMA files: workshop downloads + addons/*.gma. Each is `(file, workshop id)`.
    pub fn locate(&self) -> Vec<(PathBuf, String)> {
        let mut out = Vec::new();
        let content = resolve(&self.gamepath.join("..").join("..").join("..").join("workshop").join("content").join("4000"));
        for id in list_dir(&content).unwrap_or_default() {
            for n in list_dir(&content.join(&id)).unwrap_or_default() {
                let l = n.to_lowercase();
                if l.ends_with(".gma") || l.ends_with(".bin") {
                    out.push((content.join(&id).join(&n), id.clone()));
                }
            }
        }
        for n in list_dir(&self.gamepath.join("addons")).unwrap_or_default() {
            if !n.to_lowercase().ends_with(".gma") {
                continue;
            }
            // _(\d{6,})\.gma$ : the id is the digit run right before the extension
            let stem = &n[..n.len() - 4];
            let digits = stem.bytes().rev().take_while(u8::is_ascii_digit).count();
            let id = if digits >= 6 && stem.len() > digits && stem.as_bytes()[stem.len() - digits - 1] == b'_' { stem[stem.len() - digits..].to_string() } else { String::new() };
            out.push((self.gamepath.join("addons").join(&n), id));
        }
        out
    }

    pub fn build(&mut self) -> &mut Self {
        self.build_with(&mut |_, _| {})
    }

    /// Scan the addons (re-reading only those whose size or mtime changed since the json cache was written).
    pub fn build_with(&mut self, on_progress: &mut dyn FnMut(usize, usize)) -> &mut Self {
        let mut cache: HashMap<String, Entry> = HashMap::new();
        if let Ok(text) = std::fs::read_to_string(&self.index_file) {
            if let Ok(j) = serde_json::from_str::<Value>(&text) {
                if j.get("version").and_then(Value::as_u64) == Some(INDEX_VERSION) {
                    if let Some(m) = j.get("addons").and_then(Value::as_object) {
                        // an entry of an unexpected shape is simply not trusted
                        cache = m.iter().filter_map(|(k, v)| Some((k.clone(), Entry::from_json(v)?))).collect();
                    }
                }
            }
        }
        let found = self.locate();
        let mut next: Vec<(String, Entry)> = Vec::new();
        let mut dirty = false;
        let cached = cache.len();
        for (i, (file, id)) in found.iter().enumerate() {
            on_progress(i + 1, found.len());
            let Ok(st) = std::fs::metadata(file) else { continue };
            let key = file.to_string_lossy().into_owned();
            let mtime = mtime_ms(&st);
            let entry = match cache.remove(&key) {
                Some(e) if e.size == st.len() && e.mtime == mtime => e,
                _ => {
                    dirty = true;
                    match read_gma(file) {
                        Ok(g) => Entry {
                            size: st.len(),
                            mtime,
                            id: id.clone(),
                            name: g.name,
                            compressed: g.compressed,
                            data_offset: g.data_offset as u64,
                            files: g.files.into_iter().map(|f| (f.path, f.size, f.crc)).collect(),
                            error: None,
                        },
                        Err(e) => {
                            self.errors.push(format!("{key}: {e}"));
                            Entry { size: st.len(), mtime, id: id.clone(), name: String::new(), compressed: false, data_offset: 0, files: Vec::new(), error: Some(e) }
                        }
                    }
                }
            };
            next.push((key, entry));
        }
        if dirty || cached != next.len() {
            let addons: serde_json::Map<String, Value> = next.iter().map(|(k, e)| (k.clone(), e.to_json())).collect();
            let doc = serde_json::json!({ "version": INDEX_VERSION, "addons": addons });
            // the cache is optional
            let _ = std::fs::create_dir_all(&self.cache_dir).and_then(|()| std::fs::write(&self.index_file, doc.to_string()));
        }
        for (file, e) in next {
            let ai = self.addons.len();
            let mut offset = 0u64;
            let files: Vec<GmaFile> = e
                .files
                .into_iter()
                .map(|(path, size, crc)| {
                    let f = GmaFile { path, size, crc, offset };
                    offset = offset.saturating_add(size);
                    f
                })
                .collect();
            for (fi, f) in files.iter().enumerate() {
                self.by_path.entry(f.path.clone()).or_default().push((ai, fi));
            }
            self.addons.push(Addon { file, id: e.id, name: e.name, compressed: e.compressed, data_offset: e.data_offset, mtime: e.mtime, files });
        }
        self
    }

    /// Addons providing a game-relative (lowercase) path.
    pub fn providers(&self, rel: &str) -> Vec<&Addon> {
        self.by_path.get(rel).map_or_else(Vec::new, |h| h.iter().map(|&(ai, _)| &self.addons[ai]).collect())
    }

    /// Like `providers`, with the size each addon stores the file at.
    pub fn copies(&self, rel: &str) -> Vec<AddonCopy<'_>> {
        self.by_path.get(rel).map_or_else(Vec::new, |h| h.iter().map(|&(ai, fi)| AddonCopy { addon: &self.addons[ai], size: self.addons[ai].files[fi].size }).collect())
    }

    /// Extract a file from the first addon that provides it (a cached copy is reused); None when none can.
    pub fn extract(&mut self, rel: &str) -> Option<Extracted> {
        let hits = self.by_path.get(rel)?.clone();
        if rel.contains([':', '\\']) || rel.split('/').any(|seg| seg == ".." || seg.is_empty()) {
            return None; // never extract outside the cache
        }
        for (ai, fi) in hits {
            let addon = &self.addons[ai];
            let f = addon.files[fi].clone();
            let id = if addon.id.is_empty() { Path::new(&addon.file).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() } else { addon.id.clone() };
            let mut dest = self.cache_dir.join("gma-cache").join(format!("{}_{}", id, (addon.mtime + 0.5).floor() as i64));
            dest.extend(rel.split('/'));
            let result = (|| -> Result<(), String> {
                if std::fs::metadata(&dest).is_ok_and(|st| st.len() == f.size) {
                    return Ok(());
                }
                if let Some(dir) = dest.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                }
                self.extract_to(ai, &f, &dest)
            })();
            match result {
                Ok(()) => return Some(Extracted { path: dest, addon: ai }),
                Err(e) => {
                    let msg = format!("{} \u{2192} {}: {}", self.addons[ai].file, rel, e);
                    self.errors.push(msg);
                }
            }
        }
        None
    }

    fn extract_to(&mut self, ai: usize, f: &GmaFile, dest: &Path) -> Result<(), String> {
        let (file, compressed, start) = {
            let a = &self.addons[ai];
            (a.file.clone(), a.compressed, a.data_offset + f.offset)
        };
        let mut tmp = dest.as_os_str().to_owned();
        tmp.push(".part");
        let tmp = PathBuf::from(tmp);
        let mut out = File::create(&tmp).map_err(|e| e.to_string())?;
        let res = if !compressed {
            copy_raw(&file, start, f.size, &mut out)
        } else {
            // out-of-order requests restart the stream: a window only moves forward
            let behind = |d: &LzmaDecoder<FileSource>| start < d.total() - d.total().min(d.win_size() as u64);
            let mut dec = match self.decoders.remove(&file) {
                Some(d) if !behind(&d) => Ok(d),
                _ => File::open(&file).map_err(|e| e.to_string()).and_then(|fd| LzmaDecoder::alone_file(fd).map_err(|e| e.to_string())),
            };
            let r = match dec.as_mut() {
                Ok(d) => d.read_range(start, f.size, &mut |chunk| out.write_all(chunk).map_err(|e| e.to_string())),
                Err(e) => Err(e.clone()),
            };
            if let Ok(d) = dec {
                self.decoders.insert(file, d);
            }
            r
        };
        drop(out);
        match res {
            Ok(()) => std::fs::rename(&tmp, dest).map_err(|e| e.to_string()),
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                Err(e)
            }
        }
    }

    /// Release the open addon files.
    pub fn close(&mut self) {
        self.decoders.clear();
    }
}

fn copy_raw(file: &str, start: u64, size: u64, out: &mut File) -> Result<(), String> {
    let fd = File::open(file).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; (size.min(1 << 24) as usize).max(1)];
    let mut done = 0u64;
    while done < size {
        let want = (buf.len() as u64).min(size - done) as usize;
        let n = crate::lzma::read_at(&fd, &mut buf[..want], start + done).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("unexpected end of GMA".to_string());
        }
        out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        done += n as u64;
    }
    Ok(())
}
