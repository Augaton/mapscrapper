//! Workshop packaging: GMA whitelist, addon.json and a native .gma writer (with optional splitting into parts).

use crate::crc32::crc32_update;
use crate::prefetch::prefetch;
use regex::Regex;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

/// Mirrors the whitelist enforced by gmad / gmpublish ('*' matches anything, including '/').
const WHITELIST: &[&str] = &[
    "lua/*.lua", "scenes/*.vcd", "particles/*.pcf", "resource/fonts/*.ttf", "scripts/vehicles/*.txt",
    "resource/localization/*/*.properties",
    "maps/*.bsp", "maps/*.lmp", "maps/*.nav", "maps/*.ain", "maps/thumb/*.png",
    "sound/*.wav", "sound/*.mp3", "sound/*.ogg",
    "materials/*.vmt", "materials/*.vtf", "materials/*.png", "materials/*.jpg", "materials/*.jpeg", "materials/colorcorrection/*.raw",
    "models/*.mdl", "models/*.phy", "models/*.ani", "models/*.vvd", "models/*.vtx",
    "data_static/*.txt", "data_static/*.dat", "data_static/*.json", "data_static/*.xml", "data_static/*.csv",
];

pub const VALID_TAGS: [&str; 9] = ["fun", "roleplay", "scenic", "movie", "realism", "cartoon", "water", "comic", "build"];

static WHITELIST_RE: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    WHITELIST
        .iter()
        // JS `.` stops at line terminators: keep that, a name with a CR must not slip through
        .map(|p| Regex::new(&format!("^{}$", regex::escape(p).replace(r"\*", "[^\\n\\r\u{2028}\u{2029}]*"))).expect("static pattern"))
        .collect()
});

/// Can this (lowercase, forward-slash) path be shipped inside a workshop .gma?
pub fn is_gma_allowed(rel: &str) -> bool {
    WHITELIST_RE.iter().any(|re| re.is_match(rel))
}

/// JS `String.prototype.trim`: no U+0085, but U+FEFF counts as white space.
fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}')
}

/// Valid tags only, at most two, "roleplay" when nothing valid is left (config.json is hand-editable).
pub fn clean_tags<S: AsRef<str>>(tags: &[S]) -> Vec<String> {
    let t: Vec<String> = tags.iter().map(|x| js_trim(x.as_ref()).to_lowercase()).filter(|x| VALID_TAGS.contains(&x.as_str())).collect();
    let t = if t.is_empty() { vec!["roleplay".to_string()] } else { t };
    t.into_iter().take(2).collect()
}

/// A JSON string literal, as JSON.stringify writes it.
fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

#[derive(Debug, Clone, PartialEq)]
pub struct AddonJson {
    pub title: String,
    pub description: Option<String>,
    pub kind: &'static str,
    pub tags: Vec<String>,
    pub ignore: Vec<String>,
}

/// Writes addon.json (tab-indented, like JSON.stringify(json, null, '\t')); `ignore` is deduplicated and sorted.
pub fn write_addon_json(dir: &Path, title: &str, description: Option<&str>, tags: &[String], ignore: &[String]) -> Result<AddonJson, String> {
    let mut ig: Vec<String> = ignore.to_vec();
    ig.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16())); // JS default sort: UTF-16 code units
    ig.dedup();
    let json = AddonJson {
        title: title.to_string(),
        description: description.filter(|d| !d.is_empty()).map(String::from),
        kind: "map",
        tags: clean_tags(tags),
        ignore: ig,
    };
    let list = |v: &[String]| {
        if v.is_empty() {
            "[]".to_string()
        } else {
            format!("[\n{}\n\t]", v.iter().map(|x| format!("\t\t{}", json_str(x))).collect::<Vec<_>>().join(",\n"))
        }
    };
    let mut s = format!("{{\n\t\"title\": {}", json_str(&json.title));
    if let Some(d) = &json.description {
        s += &format!(",\n\t\"description\": {}", json_str(d));
    }
    s += &format!(",\n\t\"type\": \"map\",\n\t\"tags\": {},\n\t\"ignore\": {}\n}}\n", list(&json.tags), list(&json.ignore));
    fs::write(dir.join("addon.json"), s).map_err(|e| format!("{}: {e}", dir.join("addon.json").display()))?;
    Ok(json)
}

/// Reads up to `buf.len()` bytes at `pos`; returns how many were read (fewer only at the end of the file).
fn read_at(f: &mut File, pos: u64, buf: &mut [u8]) -> Option<usize> {
    f.seek(SeekFrom::Start(pos)).ok()?;
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(_) => return None,
        }
    }
    Some(n)
}

/// Size (width, height) of a JPEG file, read from its frame header (the workshop icon must be 512x512).
/// None when the file is not a readable JPEG.
pub fn read_jpeg_size(file: &Path) -> Option<(u32, u32)> {
    let mut f = File::open(file).ok()?;
    let mut head = [0u8; 9];
    if read_at(&mut f, 0, &mut head[..2])? < 2 || head[0] != 0xFF || head[1] != 0xD8 {
        return None;
    }
    let mut pos: u64 = 2;
    // a real header has a dozen segments: a file of endless tiny ones is refused, not read to its end
    for _ in 0..4096 {
        if read_at(&mut f, pos, &mut head[..4])? < 4 || head[0] != 0xFF {
            return None;
        }
        let marker = head[1];
        if marker == 0xFF { // fill byte
            pos += 1;
            continue;
        }
        if marker == 0x01 || (0xD0..=0xD8).contains(&marker) { // markers without a length
            pos += 2;
            continue;
        }
        if marker == 0xD9 || marker == 0xDA { // end of image / scan data: no frame header seen
            return None;
        }
        if (0xC0..=0xCF).contains(&marker) && marker != 0xC4 && marker != 0xC8 && marker != 0xCC { // SOFn: precision, height, width
            if read_at(&mut f, pos + 4, &mut head[..5])? < 5 {
                return None;
            }
            return Some((u32::from(u16::from_be_bytes([head[3], head[4]])), u32::from(u16::from_be_bytes([head[1], head[2]]))));
        }
        pos += 2 + u64::from(u16::from_be_bytes([head[2], head[3]]));
    }
    None
}

// ---------- .gma writer ----------

#[derive(Debug, Clone)]
pub struct GmaFile {
    /// Lowercase, forward-slash path stored in the archive.
    pub rel: String,
    pub abs: PathBuf,
    pub size: u64,
}

fn list_files(dir: &Path) -> Result<Vec<GmaFile>, String> {
    fn walk(root: &Path, d: &Path, out: &mut Vec<GmaFile>) -> Result<(), String> {
        for e in fs::read_dir(d).map_err(|e| format!("{}: {e}", d.display()))? {
            let e = e.map_err(|e| format!("{}: {e}", d.display()))?;
            let p = e.path();
            let t = e.file_type().map_err(|e| format!("{}: {e}", p.display()))?; // does not follow links: like Dirent.isFile()
            if t.is_dir() {
                walk(root, &p, out)?;
            } else if t.is_file() {
                let rel = p.strip_prefix(root).unwrap_or(&p).components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/").to_lowercase();
                let size = fs::metadata(&p).map_err(|e| format!("{}: {e}", p.display()))?.len();
                out.push(GmaFile { rel, abs: p, size });
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out)?;
    Ok(out)
}

fn push_str(v: &mut Vec<u8>, s: &str) {
    v.extend_from_slice(s.as_bytes());
    v.push(0);
}

/// Everything before the file contents. `timestamp` is a parameter so that the output is reproducible in tests.
fn gma_header(title: &str, description: Option<&str>, tags: &[String], files: &[GmaFile], crcs: &[u32], timestamp: u64) -> Vec<u8> {
    let mut h = Vec::new();
    h.extend_from_slice(b"GMAD");
    h.push(3);
    h.extend_from_slice(&0u64.to_le_bytes()); // steamid (unused)
    h.extend_from_slice(&timestamp.to_le_bytes());
    h.push(0); // required content (empty list)
    push_str(&mut h, title);
    let desc = description.filter(|d| !d.is_empty()).unwrap_or("Description");
    let tag_list = clean_tags(tags).iter().map(|t| json_str(t)).collect::<Vec<_>>().join(",");
    push_str(&mut h, &format!("{{\"description\":{},\"type\":\"map\",\"tags\":[{}]}}", json_str(desc), tag_list));
    push_str(&mut h, "Author Name");
    h.extend_from_slice(&1u32.to_le_bytes()); // addon version
    for (i, (f, crc)) in files.iter().zip(crcs).enumerate() {
        h.extend_from_slice(&(i as u32 + 1).to_le_bytes());
        push_str(&mut h, &f.rel);
        h.extend_from_slice(&f.size.to_le_bytes());
        h.extend_from_slice(&crc.to_le_bytes());
    }
    h.extend_from_slice(&0u32.to_le_bytes());
    h
}

/// Calls `f` with the content of `file` in chunks; fails when the file got shorter than the size taken at the listing.
fn each_chunk(file: &GmaFile, chunk: &mut [u8], mut f: impl FnMut(&[u8]) -> Result<(), String>) -> Result<(), String> {
    let mut fd = File::open(&file.abs).map_err(|e| format!("{}: {e}", file.abs.display()))?;
    let mut done = 0u64;
    while done < file.size {
        let want = chunk.len().min((file.size - done) as usize);
        let n = fd.read(&mut chunk[..want]).map_err(|e| format!("{}: {e}", file.abs.display()))?;
        if n == 0 {
            return Err(format!("File changed while packing: {}", file.rel));
        }
        f(&chunk[..n])?;
        done += n as u64;
    }
    Ok(())
}

pub struct GmaParams<'a> {
    pub out: &'a Path,
    pub title: &'a str,
    pub description: Option<&'a str>,
    pub tags: &'a [String],
    pub files: &'a [GmaFile],
    /// Seconds since the epoch stored in the header; None = now.
    pub timestamp: Option<u64>,
}

/// Progress callback: (bytes done, bytes total, file just finished).
pub type OnProgress<'a> = &'a mut dyn FnMut(u64, u64, &str);

/// Writes one .gma. Returns the byte size of the archive.
pub fn write_gma(p: &GmaParams, on_progress: OnProgress) -> Result<u64, String> {
    let mut chunk = vec![0u8; 1 << 22];
    let total = p.files.iter().map(|f| f.size).sum::<u64>() * 2;
    let mut progress = 0u64;

    let mut crcs = Vec::with_capacity(p.files.len());
    for f in p.files { // pass 1: per-file CRC
        let mut c = 0u32;
        each_chunk(f, &mut chunk, |b| {
            c = crc32_update(c, b);
            progress += b.len() as u64;
            Ok(())
        })?;
        crcs.push(c);
        on_progress(progress, total, &f.rel);
    }

    let timestamp = p.timestamp.unwrap_or_else(|| SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()));
    let header = gma_header(p.title, p.description, p.tags, p.files, &crcs, timestamp);

    if let Some(parent) = p.out.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    // renamed once complete: an interrupted run never leaves a truncated .gma that could be published
    let mut tmp = p.out.as_os_str().to_owned();
    tmp.push(".mstmp");
    let tmp = PathBuf::from(tmp);
    let mut fd = File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let res = (|| {
        let (mut written, mut all) = (0u64, 0u32);
        let mut put = |b: &[u8]| -> Result<(), String> {
            fd.write_all(b).map_err(|e| format!("{}: {e}", tmp.display()))?;
            all = crc32_update(all, b);
            written += b.len() as u64;
            Ok(())
        };
        put(&header)?;
        for f in p.files { // pass 2: contents
            each_chunk(f, &mut chunk, |b| {
                put(b)?;
                progress += b.len() as u64;
                Ok(())
            })?;
            on_progress(progress, total, &f.rel);
        }
        fd.write_all(&all.to_le_bytes()).map_err(|e| format!("{}: {e}", tmp.display()))?;
        Ok(written + 4)
    })();
    drop(fd);
    match res {
        Ok(n) => {
            fs::rename(&tmp, p.out).map_err(|e| {
                let _ = fs::remove_file(&tmp);
                format!("{}: {e}", p.out.display())
            })?;
            Ok(n)
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Archive {
    pub file: PathBuf,
    pub size: u64,
    pub count: usize,
}

#[derive(Debug, Default)]
pub struct BuildResult {
    pub archives: Vec<Archive>,
    pub rejected: Vec<String>,
}

pub struct BuildParams<'a> {
    pub dir: &'a Path,
    /// Output path without ".gma" (or "_partN.gma").
    pub out_base: &'a Path,
    pub title: &'a str,
    pub description: Option<&'a str>,
    pub tags: &'a [String],
    /// 0 = a single archive.
    pub split_bytes: u64,
    pub timestamp: Option<u64>,
}

/// JS string `<` on UTF-16 code units (differs from byte order only for characters above U+FFFF).
fn cmp_utf16(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// Progress of `build_gmas`: (part, parts, bytes done, bytes total, file).
pub type BuildProgress<'a> = &'a mut dyn FnMut(usize, usize, u64, u64, &str);

/// Package a folder into one or several .gma files. `on_progress`: (part, parts, bytes done, bytes total, file).
pub fn build_gmas(p: &BuildParams, mut on_progress: Option<BuildProgress>) -> Result<BuildResult, String> {
    let all: Vec<GmaFile> = list_files(p.dir)?.into_iter().filter(|f| f.rel != "addon.json").collect();
    let rejected = all.iter().filter(|f| !is_gma_allowed(&f.rel)).map(|f| f.rel.clone()).collect();
    let mut files: Vec<GmaFile> = all.into_iter().filter(|f| is_gma_allowed(&f.rel)).collect();
    let paths: Vec<PathBuf> = files.iter().map(|f| f.abs.clone()).collect();
    prefetch(&paths, 8); // the files were just written: see prefetch.rs
    // the map itself first, then everything else in path order (keeps folders together when splitting)
    files.sort_by(|a, b| b.rel.starts_with("maps/").cmp(&a.rel.starts_with("maps/")).then_with(|| cmp_utf16(&a.rel, &b.rel)));
    let mut groups: Vec<Vec<GmaFile>> = vec![Vec::new()];
    let mut size = 0u64;
    for f in files {
        if p.split_bytes > 0 && size + f.size > p.split_bytes && !groups.last().is_some_and(Vec::is_empty) {
            groups.push(Vec::new());
            size = 0;
        }
        size += f.size;
        if let Some(g) = groups.last_mut() {
            g.push(f);
        }
    }
    let multi = groups.len() > 1;
    let n = groups.len();
    let mut archives = Vec::new();
    for (i, g) in groups.iter().enumerate() {
        if g.is_empty() {
            continue;
        }
        let mut name = p.out_base.as_os_str().to_owned();
        name.push(if multi { format!("_part{}.gma", i + 1) } else { ".gma".to_string() });
        let file = PathBuf::from(name);
        let title = if multi { format!("{} (part {}/{})", p.title, i + 1, n) } else { p.title.to_string() };
        let gp = GmaParams { out: &file, title: &title, description: p.description, tags: p.tags, files: g, timestamp: p.timestamp };
        let mut cb = |d: u64, t: u64, rel: &str| {
            if let Some(f) = on_progress.as_mut() {
                f(i + 1, n, d, t, rel);
            }
        };
        let bytes = write_gma(&gp, &mut cb)?;
        archives.push(Archive { file, size: bytes, count: g.len() });
    }
    Ok(BuildResult { archives, rejected })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crc32::crc32;
    use std::cell::Cell;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ms_pub_{}_{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn put(dir: &Path, rel: &str, data: &[u8]) -> PathBuf {
        let p = dir.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, data).unwrap();
        p
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    struct Gma {
        name: String,
        files: Vec<(String, u64, u32)>,
        data_offset: usize,
    }

    fn cstr(b: &[u8], pos: &mut usize) -> String {
        let e = b[*pos..].iter().position(|&c| c == 0).unwrap();
        let r = String::from_utf8(b[*pos..*pos + e].to_vec()).unwrap();
        *pos += e + 1;
        r
    }

    fn read_gma(b: &[u8]) -> Gma {
        assert_eq!(&b[..4], b"GMAD");
        let mut pos = 4 + 1 + 8 + 8 + 1;
        let name = cstr(b, &mut pos);
        cstr(b, &mut pos); // description json
        cstr(b, &mut pos); // author
        pos += 4;
        let mut files = Vec::new();
        loop {
            let n = u32::from_le_bytes(b[pos..pos + 4].try_into().unwrap());
            pos += 4;
            if n == 0 {
                break;
            }
            let path = cstr(b, &mut pos);
            let size = u64::from_le_bytes(b[pos..pos + 8].try_into().unwrap());
            let crc = u32::from_le_bytes(b[pos + 8..pos + 12].try_into().unwrap());
            pos += 12;
            files.push((path, size, crc));
        }
        Gma { name, files, data_offset: pos }
    }

    #[test]
    fn gma_whitelist() {
        for ok in ["maps/x.bsp", "maps/graphs/x.ain", "maps/thumb/x.png", "materials/a/b.vmt", "models/a.dx90.vtx", "sound/a b/c.wav", "particles/x.pcf", "scenes/a/b.vcd", "scripts/vehicles/jeep.txt"] {
            assert!(is_gma_allowed(ok), "{ok}");
        }
        for no in ["scripts/soundscapes_x.txt", "maps/x_particles.txt", "maps/x_level_sounds.txt", "detail.vbsp", "materials/correction/x.raw", "addon.json", "models/a.dx90.vtx.bak", "maps/x.bsp\r"] {
            assert!(!is_gma_allowed(no), "{no}");
        }
    }

    #[test]
    fn native_gma_writer_filters_orders_splits_and_keeps_contents() {
        let root = tmp("build");
        let dir = root.join("addon");
        let files: Vec<(&str, Vec<u8>)> = vec![
            ("maps/x.bsp", vec![1; 3000]),
            ("materials/a.vmt", b"AAA".to_vec()),
            ("materials/b.vtf", vec![2; 5000]),
            ("sound/c.wav", vec![3; 4000]),
            ("scripts/soundscapes_x.txt", b"nope".to_vec()),
        ];
        for (rel, d) in &files {
            put(&dir, rel, d);
        }
        let json = write_addon_json(&dir, "x", None, &s(&["Build", "bogus"]), &s(&["scripts/soundscapes_x.txt"])).unwrap();
        assert_eq!((json.kind, json.tags, json.ignore), ("map", s(&["build"]), s(&["scripts/soundscapes_x.txt"])));
        let tags = s(&["roleplay"]);
        let out_base = root.join("addon_out");
        let turns = Cell::new(0);
        let mut cb = |_: usize, _: usize, _: u64, _: u64, _: &str| turns.set(turns.get() + 1);
        let p = BuildParams { dir: &dir, out_base: &out_base, title: "My Map", description: None, tags: &tags, split_bytes: 9000, timestamp: Some(7) };
        let res = build_gmas(&p, Some(&mut cb)).unwrap();
        assert!(turns.get() >= 4);
        assert_eq!(res.rejected, s(&["scripts/soundscapes_x.txt"]));
        assert_eq!(res.archives.len(), 2);
        let mut seen = Vec::new();
        for (i, a) in res.archives.iter().enumerate() {
            let raw = fs::read(&a.file).unwrap();
            assert_eq!(raw.len() as u64, a.size);
            let g = read_gma(&raw);
            assert_eq!(g.name, format!("My Map (part {}/2)", i + 1));
            let (body, tail) = raw.split_at(raw.len() - 4);
            assert_eq!(u32::from_le_bytes(tail.try_into().unwrap()), crc32(body), "trailing archive crc");
            let mut off = g.data_offset;
            for (path, size, crc) in &g.files {
                let data = &raw[off..off + *size as usize];
                off += *size as usize;
                assert_eq!(data, files.iter().find(|f| f.0 == path).unwrap().1.as_slice(), "{path}");
                assert_eq!(crc32(data), *crc);
                seen.push(path.clone());
            }
        }
        assert_eq!(seen, s(&["maps/x.bsp", "materials/a.vmt", "materials/b.vtf", "sound/c.wav"]));
        let single_base = root.join("addon_single");
        let p = BuildParams { out_base: &single_base, tags: &[], split_bytes: 0, ..p };
        let single = build_gmas(&p, None).unwrap();
        assert_eq!(single.archives.iter().map(|a| a.file.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>(), s(&["addon_single.gma"]));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn gma_is_written_under_a_temporary_name() {
        let dir = tmp("atomic");
        let src = put(&dir, "in/materials/a.vtf", &[1; 100]);
        let out = dir.join("ok.gma");
        let tags = s(&["fun"]);
        let f = |size| vec![GmaFile { rel: "materials/a.vtf".into(), abs: src.clone(), size }];
        let files = f(100);
        let gp = GmaParams { out: &out, title: "t", description: None, tags: &tags, files: &files, timestamp: Some(1) };
        write_gma(&gp, &mut |_, _, _| {}).unwrap();
        let mut names: Vec<String> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".gma") || n.ends_with(".mstmp")).collect();
        names.sort();
        assert_eq!(names, s(&["ok.gma"]));
        assert_eq!(&fs::read(&out).unwrap()[..4], b"GMAD");
        let bad = dir.join("bad.gma");
        let gp = GmaParams { out: &bad, ..gp };
        // the file shrinks after its checksum was taken
        let e = write_gma(&gp, &mut |_, _, _| fs::write(&src, [1u8; 10]).unwrap()).unwrap_err();
        assert!(e.contains("changed while packing"), "{e}");
        assert!(!bad.exists() && !dir.join("bad.gma.mstmp").exists(), "neither a .gma nor a leftover");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gma_bytes_are_exactly_the_documented_layout() {
        let dir = tmp("exact");
        let src = put(&dir, "a.vmt", b"hello");
        let out = dir.join("o.gma");
        let files = vec![GmaFile { rel: "materials/a.vmt".into(), abs: src, size: 5 }];
        let tags = s(&["fun"]);
        write_gma(&GmaParams { out: &out, title: "T", description: Some("D \"q\""), tags: &tags, files: &files, timestamp: Some(0x1_0000_0002) }, &mut |_, _, _| {}).unwrap();
        let raw = fs::read(&out).unwrap();
        let mut want: Vec<u8> = b"GMAD\x03".to_vec();
        want.extend([0u8; 8]);
        want.extend(0x1_0000_0002u64.to_le_bytes());
        want.push(0);
        want.extend(b"T\0{\"description\":\"D \\\"q\\\"\",\"type\":\"map\",\"tags\":[\"fun\"]}\0Author Name\0");
        want.extend(1u32.to_le_bytes());
        want.extend(1u32.to_le_bytes());
        want.extend(b"materials/a.vmt\0");
        want.extend(5u64.to_le_bytes());
        want.extend(crc32(b"hello").to_le_bytes());
        want.extend(0u32.to_le_bytes());
        want.extend(b"hello");
        want.extend(crc32(&want).to_le_bytes());
        assert_eq!(raw, want);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tags_are_cleaned() {
        assert_eq!(clean_tags::<&str>(&[]), s(&["roleplay"]), "nothing given (JS: a string instead of a list)");
        assert_eq!(clean_tags(&[" FUN ", "bogus", "water", "build"]), s(&["fun", "water"]));
        assert_eq!(clean_tags(&["\u{feff}fun"]), s(&["fun"]));
        assert_eq!(clean_tags(&["\u{85}fun"]), s(&["roleplay"]));
    }

    #[test]
    fn addon_json_carries_the_description_only_when_there_is_one() {
        let dir = tmp("addonjson");
        assert!(write_addon_json(&dir, "a", None, &s(&["fun"]), &[]).unwrap().description.is_none());
        assert_eq!(fs::read_to_string(dir.join("addon.json")).unwrap(), "{\n\t\"title\": \"a\",\n\t\"type\": \"map\",\n\t\"tags\": [\n\t\t\"fun\"\n\t],\n\t\"ignore\": []\n}\n");
        write_addon_json(&dir, "a", Some("about it"), &s(&["fun"]), &s(&["b", "a", "b"])).unwrap();
        let v: serde_json::Value = serde_json::from_str(&fs::read_to_string(dir.join("addon.json")).unwrap()).unwrap();
        assert_eq!(v["description"], "about it");
        assert_eq!(v["ignore"], serde_json::json!(["a", "b"]));
        let _ = fs::remove_dir_all(&dir);
    }

    fn jpeg(w: u16, h: u16) -> Vec<u8> {
        let mut b = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0, 0, 0xFF, 0xC0, 0x00, 0x0B, 8];
        b.extend(h.to_be_bytes());
        b.extend(w.to_be_bytes());
        b.extend([1, 1, 0x11, 0]);
        b
    }

    #[test]
    fn jpeg_size_is_read_from_the_frame_header() {
        let dir = tmp("jpeg");
        assert_eq!(read_jpeg_size(&put(&dir, "a.jpg", &jpeg(512, 512))), Some((512, 512)));
        assert_eq!(read_jpeg_size(&put(&dir, "b.jpg", &jpeg(100, 50))), Some((100, 50)));
        assert_eq!(read_jpeg_size(&put(&dir, "c.png", b"\x89PNG not a jpeg")), None);
        assert_eq!(read_jpeg_size(&dir.join("nowhere.jpg")), None);
        assert_eq!(read_jpeg_size(&put(&dir, "cut.jpg", &jpeg(512, 512)[..12])), None, "truncated before the frame header");
        assert_eq!(read_jpeg_size(&put(&dir, "soi.jpg", &[0xFF, 0xD8])), None);
        // endless tiny segments: refused after a bounded number of reads
        let mut endless = vec![0xFF, 0xD8];
        for _ in 0..20000 {
            endless.extend([0xFF, 0xE0, 0x00, 0x02]);
        }
        assert_eq!(read_jpeg_size(&put(&dir, "endless.jpg", &endless)), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn paths_sort_like_javascript_strings() {
        // U+FFFD (UTF-16: 0xFFFD) sorts after U+1F600 (surrogate 0xD83D) in JS, before it in UTF-8 byte order
        assert_eq!(cmp_utf16("\u{fffd}", "\u{1f600}"), std::cmp::Ordering::Greater);
    }
}
