//! LZMA compression of a BSP without any external tool. The layout is the one of `bspzip -repack -compress` (RepackBSP in
//! utils/common/bsplib.cpp of the public Source SDK 2013), which the engine reads:
//! - a lump is an `LZMA` header (magic, real size, stream size, 5 property bytes) and a raw stream, and its directory entry
//!   holds the real size;
//! - the game lump is not compressed as a whole but entry by entry: `filelen` stays the real size, and the compressed one is
//!   the distance to the next entry, hence an empty entry at the end;
//! - the pakfile stays a plain zip whose entries use method 14 (LZMA).
//!
//! What does not shrink stays as it was, and so do the sounds of the pakfile: the engine sometimes plays ADPCM waves badly
//! when they come from a compressed entry (Valve wiki, "Compression (Source 1)").

use crate::bsp::{central_directory, end_record, i32le, set_u16, set_u32, to_u32, u16le, u32le, Bsp, LUMP_GAME, LUMP_PAKFILE};
use crate::lzma::decompress_raw;
use crate::optimize::replace_file;
use lzma_rust2::{LzmaOptions, LzmaWriter};
use std::collections::HashMap;
use std::io::Write;
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::OnceLock;

const HEADER_SIZE: usize = 1036;
const GAME_COMPRESSED: u16 = 1;
const ZIP_STORED: u16 = 0;
const ZIP_LZMA: u16 = 14;
/// Version of the LZMA SDK the engine embeds (9.38), written in front of every zip entry.
const ZIP_LZMA_VERSION: [u8; 2] = [9, 38];
const MAX_DICT: usize = 1 << 24; // what Valve's encoder uses
const CHUNK: usize = 1 << 20;

/// `(bytes done, bytes total)`, called from the worker threads.
pub type OnProgress<'a> = &'a (dyn Fn(u64, u64) + Sync);

/// A compressed block: the 5 property bytes and the raw stream.
struct Packed {
    props: [u8; 5],
    stream: Vec<u8>,
}

impl Packed {
    /// The block as a BSP lump holds it.
    fn as_lump(&self, real_size: usize) -> Result<Vec<u8>, String> {
        let mut v = b"LZMA".to_vec();
        v.extend_from_slice(&to_u32(real_size, "lump size")?.to_le_bytes());
        v.extend_from_slice(&to_u32(self.stream.len(), "lump size")?.to_le_bytes());
        v.extend_from_slice(&self.props);
        v.extend_from_slice(&self.stream);
        Ok(v)
    }
}

/// None when the block does not shrink, or when our own decoder does not give the same bytes back.
fn compress(data: &[u8], tick: &dyn Fn(usize)) -> Option<Packed> {
    let mut o = LzmaOptions::with_preset(5);
    o.dict_size = data.len().next_power_of_two().clamp(4096, MAX_DICT) as u32;
    let mut props = [o.get_props(), 0, 0, 0, 0];
    props[1..].copy_from_slice(&o.dict_size.to_le_bytes());
    let mut w = LzmaWriter::new_no_header(Vec::new(), &o, false).ok()?;
    for c in data.chunks(CHUNK) {
        w.write_all(c).ok()?;
        tick(c.len());
    }
    let stream = w.finish().ok()?;
    let smaller = stream.len() + 17 < data.len();
    (smaller && decompress_raw(&props, data.len() as u64, &stream, 0).is_ok_and(|d| d == data)).then_some(Packed { props, stream })
}

/// Compresses the blocks on `threads` workers, the biggest first.
fn compress_all(buf: &[u8], blocks: Vec<Range<usize>>, threads: usize, on_progress: OnProgress) -> HashMap<Range<usize>, Packed> {
    let mut blocks = blocks;
    blocks.sort_by_key(|r| (std::cmp::Reverse(r.len()), r.start));
    blocks.dedup();
    let total: u64 = blocks.iter().map(|r| r.len() as u64).sum();
    let (next, done) = (AtomicUsize::new(0), AtomicU64::new(0));
    let results: Vec<OnceLock<Packed>> = blocks.iter().map(|_| OnceLock::new()).collect();
    let tick = |n: usize| on_progress(done.fetch_add(n as u64, Ordering::Relaxed) + n as u64, total);
    on_progress(0, total);
    std::thread::scope(|s| {
        for _ in 0..threads.clamp(1, blocks.len().max(1)) {
            s.spawn(|| {
                while let Some(i) = Some(next.fetch_add(1, Ordering::Relaxed)).filter(|i| *i < blocks.len()) {
                    if let Some(p) = compress(&buf[blocks[i].clone()], &tick) {
                        let _ = results[i].set(p);
                    }
                }
            });
        }
    });
    blocks.into_iter().zip(results).filter_map(|(r, p)| Some((r, p.into_inner()?))).collect()
}

fn span(buf: &[u8], ofs: i64, len: i64, what: &str) -> Result<Range<usize>, String> {
    let r = usize::try_from(ofs).ok().zip(usize::try_from(len).ok()).map(|(o, l)| o..o.saturating_add(l));
    r.filter(|r| r.end <= buf.len()).ok_or_else(|| format!("{what} outside the file"))
}

struct GameEntry {
    /// The 16 bytes of the directory.
    dir: [u8; 16],
    data: Range<usize>,
    compressed: bool,
}

fn game_entries(buf: &[u8], lump: Range<usize>) -> Result<Vec<GameEntry>, String> {
    let b = &buf[lump];
    let n = usize::try_from(i32le(b, 0)).unwrap_or(usize::MAX);
    if b.len() < 4 || n > (b.len() - 4) / 16 {
        return Err("damaged game lump".to_string());
    }
    let ofs = |i: usize| i64::from(i32le(b, 4 + i * 16 + 8));
    let mut out = Vec::new();
    for i in 0..n {
        let at = 4 + i * 16;
        let mut dir = [0u8; 16];
        dir.copy_from_slice(&b[at..at + 16]);
        let mut len = i64::from(i32le(b, at + 12));
        if len == 0 && i + 1 == n && dir[..4] == [0; 4] {
            break; // the empty entry that ends an already compressed game lump: written again below
        }
        let compressed = len > 0 && u16le(b, at + 4) & GAME_COMPRESSED != 0;
        if compressed {
            if i + 1 == n {
                return Err("damaged game lump".to_string());
            }
            len = ofs(i + 1) - ofs(i);
        }
        let data = if len == 0 { 0..0 } else { span(buf, ofs(i), len, "game lump entry")? };
        out.push(GameEntry { dir, data, compressed });
    }
    Ok(out)
}

struct PakEntry {
    central: Vec<u8>,
    /// Local header, name and extra field.
    head: Range<usize>,
    data: Range<usize>,
}

impl PakEntry {
    fn compressible(&self) -> bool {
        let name = self.central.get(46..46 + u16le(&self.central, 28) as usize).unwrap_or_default().to_ascii_lowercase();
        let sound = [&b".wav"[..], b".mp3", b".ogg"].iter().any(|e| name.ends_with(e));
        u16le(&self.central, 10) == ZIP_STORED && !self.data.is_empty() && !sound
    }
}

fn pak_entries(buf: &[u8], lump: Range<usize>) -> Result<Vec<PakEntry>, String> {
    let zip = &buf[lump.clone()];
    central_directory(zip)?
        .into_iter()
        .map(|e| {
            let o = e.offset as usize;
            if u32le(zip, o) != 0x0403_4b50 {
                return Err(format!("pakfile: bad local header for {}", e.name));
            }
            let data = o + 30 + u16le(zip, o + 26) as usize + u16le(zip, o + 28) as usize;
            let end = data + e.csize as usize;
            if end > zip.len() {
                return Err(format!("pakfile: truncated entry {}", e.name));
            }
            Ok(PakEntry { central: e.central, head: lump.start + o..lump.start + data, data: lump.start + data..lump.start + end })
        })
        .collect()
}

fn align(out: &mut Vec<u8>, n: usize) {
    out.resize(out.len().next_multiple_of(n), 0);
}

fn write_game_lump(out: &mut Vec<u8>, buf: &[u8], entries: &[GameEntry], packed: &HashMap<Range<usize>, Packed>) -> Result<(), String> {
    let dir = out.len();
    out.extend_from_slice(&to_u32(entries.len() + 1, "game lump")?.to_le_bytes());
    out.resize(dir + 4 + (entries.len() + 1) * 16, 0);
    for (i, e) in entries.iter().enumerate() {
        align(out, 4);
        let mut d = e.dir;
        set_u32(&mut d, 8, to_u32(out.len(), "offset")?);
        let raw = &buf[e.data.clone()];
        match packed.get(&e.data).filter(|_| !e.compressed) {
            Some(p) => {
                let flags = u16le(&d, 4) | GAME_COMPRESSED;
                set_u16(&mut d, 4, flags);
                out.extend(p.as_lump(raw.len())?);
            }
            None => out.extend_from_slice(raw),
        }
        out[dir + 4 + i * 16..dir + 20 + i * 16].copy_from_slice(&d);
    }
    let end = to_u32(out.len(), "offset")?;
    set_u32(out, dir + 4 + entries.len() * 16 + 8, end);
    Ok(())
}

fn write_pak(out: &mut Vec<u8>, buf: &[u8], entries: &[PakEntry], packed: &HashMap<Range<usize>, Packed>) -> Result<(), String> {
    let start = out.len();
    let mut cd: Vec<u8> = Vec::new();
    for e in entries {
        let at = to_u32(out.len() - start, "offset")?;
        let mut head = buf[e.head.clone()].to_vec();
        let mut central = e.central.clone();
        match packed.get(&e.data).filter(|_| e.compressible()) {
            Some(p) => {
                // the extra fields only pad stored data: they go away
                head.truncate(30 + u16le(&head, 26) as usize);
                central.truncate(46 + u16le(&central, 28) as usize);
                let csize = to_u32(9 + p.stream.len(), "size")?;
                set_u16(&mut head, 8, ZIP_LZMA);
                set_u32(&mut head, 18, csize);
                set_u16(&mut head, 28, 0);
                set_u16(&mut central, 10, ZIP_LZMA);
                set_u32(&mut central, 20, csize);
                set_u32(&mut central, 30, 0); // extra and comment lengths
                out.extend(head);
                out.extend(ZIP_LZMA_VERSION);
                out.extend(5u16.to_le_bytes());
                out.extend(p.props);
                out.extend_from_slice(&p.stream);
            }
            None => {
                out.extend(head);
                out.extend_from_slice(&buf[e.data.clone()]);
            }
        }
        set_u32(&mut central, 42, at);
        cd.extend(central);
    }
    let at = out.len() - start;
    out.extend_from_slice(&cd);
    out.extend(end_record(entries.len(), cd.len(), at)?);
    Ok(())
}

/// Writes a compressed copy of `src` to `dest` (which may be the same file: it is replaced only once complete). Returns `(size before, size after)`; when nothing
/// shrinks, nothing is written and both are equal.
pub fn compress_bsp(src: &Path, dest: &Path, threads: usize, on_progress: OnProgress) -> Result<(u64, u64), String> {
    let bsp = Bsp::open(src)?;
    let buf = std::fs::read(src).map_err(|e| format!("{e}, open '{}'", src.display()))?;

    let mut order: Vec<usize> = (0..bsp.lumps.len()).filter(|&i| bsp.lumps[i].len != 0).collect();
    order.sort_by_key(|&i| bsp.lumps[i].ofs);
    let mut spans: Vec<Range<usize>> = vec![0..0; bsp.lumps.len()];
    let (mut game, mut pak, mut blocks) = (Vec::new(), Vec::new(), Vec::new());
    for &i in &order {
        let l = bsp.lumps[i];
        spans[i] = span(&buf, i64::from(l.ofs), i64::from(l.len), &format!("lump {i}"))?;
        match i {
            LUMP_GAME => {
                game = game_entries(&buf, spans[i].clone())?;
                blocks.extend(game.iter().filter(|e| !e.compressed && !e.data.is_empty()).map(|e| e.data.clone()));
            }
            LUMP_PAKFILE => {
                pak = pak_entries(&buf, spans[i].clone())?;
                blocks.extend(pak.iter().filter(|e| e.compressible()).map(|e| e.data.clone()));
            }
            _ if l.uncompressed == 0 => blocks.push(spans[i].clone()),
            _ => {} // compressed already
        }
    }
    let packed = compress_all(&buf, blocks, threads, on_progress);

    let mut out = buf[..HEADER_SIZE].to_vec();
    let mut placed: HashMap<Range<usize>, [u32; 3]> = HashMap::new(); // LDR and HDR lumps may share their data
    for i in 0..bsp.lumps.len() {
        // an empty lump keeps its version only
        set_u32(&mut out, 8 + i * 16, 0);
        set_u32(&mut out, 12 + i * 16, 0);
        set_u32(&mut out, 20 + i * 16, 0);
    }
    for &i in &order {
        let r = spans[i].clone();
        let entry = match placed.get(&r) {
            Some(e) => *e,
            None => {
                align(&mut out, if i == LUMP_PAKFILE { 2048 } else { 4 });
                let at = out.len();
                let mut real = bsp.lumps[i].uncompressed;
                match i {
                    LUMP_GAME => write_game_lump(&mut out, &buf, &game, &packed)?,
                    LUMP_PAKFILE => write_pak(&mut out, &buf, &pak, &packed)?,
                    _ => match packed.get(&r).filter(|_| real == 0) {
                        Some(p) => {
                            out.extend(p.as_lump(r.len())?);
                            real = to_u32(r.len(), "lump size")?;
                        }
                        None => out.extend_from_slice(&buf[r.clone()]),
                    },
                }
                let e = [to_u32(at, "offset")?, to_u32(out.len() - at, "lump size")?, real];
                placed.insert(r, e);
                e
            }
        };
        set_u32(&mut out, 8 + i * 16, entry[0]);
        set_u32(&mut out, 12 + i * 16, entry[1]);
        set_u32(&mut out, 20 + i * 16, entry[2]);
    }
    let before = buf.len() as u64;
    if out.len() >= buf.len() {
        return Ok((before, before));
    }
    replace_file(dest, &out).map_err(|e| format!("{e}, open '{}'", dest.display()))?;
    Ok((before, out.len() as u64))
}
