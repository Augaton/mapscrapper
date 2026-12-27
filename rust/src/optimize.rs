//! Texture optimizer: walks a folder, re-encodes big uncompressed / oversized VTFs to DXT1/DXT5 with a size cap.
//! The heavy work (decode + DXT encode) runs on scoped threads that pull jobs from a shared counter; results go back
//! to the calling thread, which reports progress and aggregates them.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Instant;

use crate::prefetch::prefetch;
use crate::vtf::{self, flags, fmt};
use crate::kv;

const LOSSLESS_MIN: u64 = 16 * 1024; // the lossless DXT5 -> DXT1 pass pays off even on small textures
const BUMP_KEYS: [&str; 6] = ["$bumpmap", "$bumpmap2", "$normalmap", "$normalmap2", "$ssbump", "$bumpmask"];
const NORMAL_SUFFIXES: [&str; 8] = ["_n", "_nm", "_nrm", "_norm", "_normal", "_normals", "_bump", "_ssbump"];

fn is_compressed(f: i32) -> bool {
    matches!(f, 13 | 14 | 15 | 20)
}

/// Recursively lists the files whose name satisfies `keep` (symlinks are neither followed nor listed), sorted by name
/// within each folder (what libuv's readdir gives the JS version).
pub fn walk(dir: &Path, keep: &dyn Fn(&str) -> bool) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk_into(dir, keep, &mut out);
    out
}

fn walk_into(dir: &Path, keep: &dyn Fn(&str) -> bool, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for e in entries {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            walk_into(&e.path(), keep, out);
        } else if ft.is_file() && keep(&e.file_name().to_string_lossy()) {
            out.push(e.path());
        }
    }
}

fn ends_with_ci(name: &str, ext: &str) -> bool {
    name.len() >= ext.len() && name.as_bytes()[name.len() - ext.len()..].eq_ignore_ascii_case(ext.as_bytes())
}

/// JS `String.prototype.trim`: Unicode whitespace plus the BOM, but not U+0085.
fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}')
}

/// Write next to the file, then rename over it: an interrupted run (or a full disk) never leaves a truncated file.
pub(crate) fn replace_file(file: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut tmp = file.as_os_str().to_owned();
    tmp.push(".mstmp");
    let tmp = PathBuf::from(tmp);
    let r = std::fs::write(&tmp, data).and_then(|()| std::fs::rename(&tmp, file));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// What converting one file came to.
enum Outcome {
    Skip(String),
    AlphaUsed,
    Done { before: usize, after: usize, from: String, to: String, lossless: bool },
}

struct Job {
    file: PathBuf,
    rel: String,
    size: u64,
    compress: bool,
    lossless: bool,
}

/// Re-encode one file in place.
fn convert_file(job: &Job, max_size: usize) -> Outcome {
    match convert_inner(job, max_size) {
        Ok(o) => o,
        Err(e) => Outcome::Skip(e),
    }
}

fn convert_inner(job: &Job, max_size: usize) -> Result<Outcome, String> {
    let buf = std::fs::read(&job.file).map_err(|e| e.to_string())?;
    let Some(h) = vtf::parse(&buf) else { return Ok(Outcome::Skip("not a VTF".into())) };
    if job.lossless {
        // DXT5 whose alpha is opaque everywhere -> DXT1, colours untouched
        let Some(slim) = vtf::strip_opaque_alpha(&buf, &h)? else { return Ok(Outcome::AlphaUsed) };
        replace_file(&job.file, &slim).map_err(|e| e.to_string())?;
        let (w, ht) = (h.width, h.height);
        return Ok(Outcome::Done { before: buf.len(), after: slim.len(), from: format!("DXT5 {w}x{ht}"), to: format!("DXT1 {w}x{ht} (lossless)"), lossless: true });
    }
    let out = vtf::reencode(&buf, &h, max_size, job.compress)?;
    if out.buf.len() >= buf.len() {
        return Ok(Outcome::Skip("no gain".into()));
    }
    replace_file(&job.file, &out.buf).map_err(|e| e.to_string())?;
    Ok(Outcome::Done {
        before: buf.len(),
        after: out.buf.len(),
        from: format!("{} {}x{}", h.format_name(), h.width, h.height),
        to: format!("{} {}x{}", vtf::name_of(out.fmt).unwrap_or("?"), out.w, out.h),
        lossless: false,
    })
}

/// Normal maps referenced by the VMTs of a folder (materials/...vtf, lowercase).
pub fn collect_normal_maps(dir: &Path) -> HashSet<String> {
    let mut set = HashSet::new();
    for file in walk(dir, &|n| ends_with_ci(n, ".vmt")) {
        let Ok(bytes) = std::fs::read(&file) else { continue };
        let Ok(tree) = kv::parse(&String::from_utf8_lossy(&bytes)) else { continue };
        for (key, values) in kv::flatten(&tree) {
            if !BUMP_KEYS.contains(&key.as_str()) {
                continue;
            }
            for v in values {
                let mut p = js_trim(&v).replace('\\', "/");
                p = p.trim_start_matches('/').to_string();
                if ends_with_ci(&p, ".vtf") {
                    p.truncate(p.len() - 4);
                }
                set.insert(format!("materials/{}.vtf", p.to_lowercase()));
            }
        }
    }
    set
}

pub struct Options {
    /// Cap for width/height (0 = no downscale).
    pub max_size: usize,
    /// Files smaller than this are left alone.
    pub min_bytes: u64,
    /// Never DXT-compress normal / bump maps (artefacts are most visible there): only cap their size.
    pub keep_normals: bool,
    /// Known normal maps (materials/...vtf); scanned from the folder's VMTs when `None`.
    pub normal_maps: Option<HashSet<String>>,
    /// Worker threads (0 = CPU count - 1, max 8).
    pub threads: usize,
}

impl Default for Options {
    fn default() -> Self {
        Options { max_size: 2048, min_bytes: 1 << 20, keep_normals: false, normal_maps: None, threads: 0 }
    }
}

pub struct Converted {
    pub rel: String,
    pub before: u64,
    pub after: u64,
    pub from: String,
    pub to: String,
}

pub struct Skipped {
    pub rel: String,
    pub reason: String,
    pub size: u64,
}

#[derive(Default)]
pub struct OptimizeResult {
    pub converted: Vec<Converted>,
    pub skipped: Vec<Skipped>,
    pub untouched: usize,
    pub kept_normals: usize,
    pub capped_normals: usize,
    pub lossless: usize,
    pub lossless_saved: u64,
    pub before: u64,
    pub after: u64,
    pub saved: u64,
    pub ms: u64,
    pub threads: usize,
}

/// Threads for CPU-bound work: what was asked for, else CPU count - 1, max 8.
pub fn worker_count(asked: usize) -> usize {
    let cpus = std::thread::available_parallelism().map_or(1, usize::from);
    if asked > 0 { asked } else { cpus.saturating_sub(1).clamp(1, 8) }
}

/// Re-encodes the textures of `dir` in place (only `*.vtf` files are touched).
/// `on_progress(done, total, rel)` runs on the calling thread: once with `(0, total, "")`, then once per finished job.
pub fn optimize_textures(dir: &Path, o: &Options, on_progress: &mut dyn FnMut(usize, usize, &str)) -> OptimizeResult {
    let threads = worker_count(o.threads);
    let mut res = OptimizeResult { threads, ..Default::default() };
    let t0 = Instant::now();
    let normals: Option<HashSet<String>> = o.keep_normals.then(|| o.normal_maps.clone().unwrap_or_else(|| collect_normal_maps(dir)));

    let vtfs = walk(dir, &|n| ends_with_ci(n, ".vtf"));
    prefetch(&vtfs, 8); // the folder was just written: see prefetch.rs
    let mut jobs: Vec<Job> = Vec::new();
    let mut head = [0u8; 512];
    for file in vtfs {
        let (size, n) = match std::fs::metadata(&file).and_then(|m| {
            let mut f = std::fs::File::open(&file)?;
            let mut n = 0;
            while n < head.len() {
                match f.read(&mut head[n..])? {
                    0 => break,
                    k => n += k,
                }
            }
            Ok((m.len(), n))
        }) {
            Ok(x) => x,
            Err(e) => {
                let rel = rel_path(dir, &file);
                res.skipped.push(Skipped { rel, reason: e.to_string(), size: 0 });
                continue;
            }
        };
        if size < LOSSLESS_MIN {
            continue;
        }
        let rel = rel_path(dir, &file);
        let Some(h) = vtf::parse(&head[..n]) else {
            res.skipped.push(Skipped { rel, reason: "not a VTF".into(), size });
            continue;
        };
        if let Some(reason) = unsupported(&h) {
            res.skipped.push(Skipped { rel, reason, size });
            continue;
        }
        let too_big = o.max_size > 0 && usize::from(h.width.max(h.height)) > o.max_size;
        if h.format == fmt::DXT5 && !too_big {
            jobs.push(Job { file, rel, size, compress: true, lossless: true }); // its alpha may be unused
            continue;
        }
        if size < o.min_bytes {
            continue;
        }
        if is_compressed(h.format) && !too_big {
            res.untouched += 1;
            continue;
        }
        // --keep-normals: never DXT-compress a normal map (block artefacts show up in the lighting); only cap its size
        let is_normal = normals.as_ref().is_some_and(|set| {
            let lower = rel.to_lowercase();
            h.flags & flags::NORMAL != 0 || set.contains(&lower) || NORMAL_SUFFIXES.iter().any(|s| ends_with_ci(&rel, &format!("{s}.vtf")))
        });
        if is_normal && !too_big {
            res.kept_normals += 1;
            continue;
        }
        let compress = !(is_normal && !is_compressed(h.format));
        if !compress {
            res.capped_normals += 1;
        }
        jobs.push(Job { file, rel, size, compress, lossless: false });
    }
    jobs.sort_by_key(|j| std::cmp::Reverse(j.size)); // biggest first: better balance across workers (stable)

    let total = jobs.len();
    on_progress(0, total, "");
    let mut outcomes: Vec<Option<Outcome>> = (0..total).map(|_| None).collect();
    let workers = threads.min(total);
    if workers <= 1 {
        for (i, j) in jobs.iter().enumerate() {
            outcomes[i] = Some(convert_file(j, o.max_size));
            on_progress(i + 1, total, &j.rel);
        }
    } else {
        let next = AtomicUsize::new(0);
        let (tx, rx) = mpsc::channel::<(usize, Outcome)>();
        std::thread::scope(|s| {
            for _ in 0..workers {
                let tx = tx.clone();
                let (jobs, next) = (&jobs, &next);
                s.spawn(move || loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(j) = jobs.get(i) else { break };
                    if tx.send((i, convert_file(j, o.max_size))).is_err() {
                        break;
                    }
                });
            }
            drop(tx);
            for (done, (i, out)) in rx.iter().enumerate() {
                on_progress(done + 1, total, &jobs[i].rel);
                outcomes[i] = Some(out);
            }
        });
    }

    // aggregate in job order: the result does not depend on which worker finished first
    for (job, out) in jobs.iter().zip(outcomes) {
        match out {
            Some(Outcome::AlphaUsed) => res.untouched += 1,
            Some(Outcome::Done { before, after, from, to, lossless }) => {
                if lossless {
                    res.lossless += 1;
                    res.lossless_saved += (before - after) as u64;
                }
                res.converted.push(Converted { rel: job.rel.clone(), before: before as u64, after: after as u64, from, to });
                res.before += before as u64;
                res.after += after as u64;
            }
            Some(Outcome::Skip(reason)) => res.skipped.push(Skipped { rel: job.rel.clone(), reason, size: job.size }),
            None => res.skipped.push(Skipped { rel: job.rel.clone(), reason: "worker failed".into(), size: job.size }),
        }
    }
    res.saved = res.before - res.after;
    res.ms = t0.elapsed().as_millis() as u64;
    res.converted.sort_by_key(|c| std::cmp::Reverse(c.before - c.after));
    res
}

/// Why the optimizer cannot handle this texture, if it cannot.
fn unsupported(h: &vtf::Header) -> Option<String> {
    if h.frames != 1 {
        Some(format!("animated ({} frames)", h.frames))
    } else if h.faces != 1 {
        Some("cubemap".into())
    } else if h.depth != 1 {
        Some("volume texture".into())
    } else if vtf::image_size(h.format, i64::from(h.width), i64::from(h.height)) < 0 {
        Some(format!("unsupported format {}", h.format_name()))
    } else {
        None
    }
}

fn rel_path(dir: &Path, file: &Path) -> String {
    let r = file.strip_prefix(dir).unwrap_or(file);
    r.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vtf::tests::{make_rgba, make_vtf};
    use crate::vtf::{Mip, DEFAULT_REFLECTIVITY};

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mapscraper-opt-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn put(dir: &Path, rel: &str, data: &[u8]) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    }

    fn with_flags(mut v: Vec<u8>, f: u32) -> Vec<u8> {
        v[20..24].copy_from_slice(&f.to_le_bytes());
        v
    }

    fn quiet() -> impl FnMut(usize, usize, &str) {
        |_, _, _| {}
    }

    #[test]
    fn converts_big_uncompressed_skips_small_dxt_and_animated() {
        let dir = tmp("basic");
        let big = make_vtf(1024, 1024, 0, &make_rgba(1024, 1024, false), 2);
        put(&dir, "a/big.vtf", &big);
        let small = make_vtf(64, 64, 0, &make_rgba(64, 64, false), 2);
        put(&dir, "small.vtf", &small);
        let mut anim = make_vtf(1024, 512, 0, &make_rgba(1024, 512, false), 2);
        anim[24..26].copy_from_slice(&2u16.to_le_bytes());
        put(&dir, "anim.vtf", &anim);
        let mut calls = Vec::new();
        let res = optimize_textures(&dir, &Options { max_size: 512, ..Default::default() }, &mut |d, t, f| calls.push((d, t, f.to_string())));
        assert_eq!(res.converted.len(), 1);
        assert_eq!(res.converted[0].rel, "a/big.vtf");
        assert!(res.converted[0].after < big.len() as u64 / 20, "size shrank a lot");
        assert_eq!(vtf::parse(&std::fs::read(dir.join("a/big.vtf")).unwrap()).unwrap().width, 512);
        assert!(res.skipped.iter().any(|s| s.rel == "anim.vtf" && s.reason.contains("animated")));
        assert_eq!(std::fs::read(dir.join("small.vtf")).unwrap().len(), small.len(), "small untouched");
        assert_eq!(calls, vec![(0, 1, String::new()), (1, 1, "a/big.vtf".to_string())]);
        assert!(!dir.join("a/big.vtf.mstmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn keep_normals_resizes_but_never_dxt_compresses() {
        let dir = tmp("normals");
        put(&dir, "materials/n/wall.vmt", b"\"LightmappedGeneric\"\n{\n\t\"$bumpmap\" \"n/wall_bumpy\"\n}\n");
        put(&dir, "materials/n/wall.vtf", &make_vtf(1024, 1024, 0, &make_rgba(1024, 1024, false), 2));
        put(&dir, "materials/n/wall_bumpy.vtf", &make_vtf(1024, 1024, 0, &make_rgba(1024, 1024, false), 2));
        put(&dir, "materials/n/flagged.vtf", &with_flags(make_vtf(1024, 512, 3, &make_rgba(1024, 512, false), 2), flags::NORMAL));
        put(&dir, "materials/n/small_n.vtf", &make_vtf(512, 512, 0, &make_rgba(512, 512, true), 2));
        let res = optimize_textures(&dir, &Options { max_size: 512, keep_normals: true, threads: 2, ..Default::default() }, &mut quiet());
        let fmt_of = |rel: &str| {
            let h = vtf::parse(&std::fs::read(dir.join(rel)).unwrap()).unwrap();
            (h.format_name(), h.width, h.height)
        };
        assert_eq!(fmt_of("materials/n/wall.vtf"), ("DXT1".to_string(), 512, 512));
        assert_eq!(fmt_of("materials/n/wall_bumpy.vtf"), ("BGR888".to_string(), 512, 512));
        assert_eq!(fmt_of("materials/n/flagged.vtf"), ("BGR888".to_string(), 512, 256));
        assert_eq!(fmt_of("materials/n/small_n.vtf"), ("RGBA8888".to_string(), 512, 512)); // within the cap: untouched
        assert_eq!((res.converted.len(), res.capped_normals, res.kept_normals), (3, 2, 1));
        let buf = std::fs::read(dir.join("materials/n/flagged.vtf")).unwrap();
        let h = vtf::parse(&buf).unwrap();
        assert!(h.flags & flags::NORMAL != 0, "flags preserved");
        assert_eq!(vtf::decode(&buf, &h).unwrap().len(), 512 * 256 * 4);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn lossless_pass_on_dxt5_with_unused_alpha() {
        let dir = tmp("lossless");
        let big = |alpha: bool| vtf::write(&[Mip { rgba: make_rgba(256, 256, alpha), w: 256, h: 256 }], fmt::DXT5, 0x2000, DEFAULT_REFLECTIVITY, 1.0);
        put(&dir, "materials/a/opaque.vtf", &big(false));
        put(&dir, "materials/a/alpha.vtf", &big(true));
        let res = optimize_textures(&dir, &Options { threads: 1, ..Default::default() }, &mut quiet());
        assert_eq!((res.lossless, res.converted.len(), res.untouched), (1, 1, 1));
        assert_eq!(res.converted[0].to, "DXT1 256x256 (lossless)");
        assert_eq!(vtf::parse(&std::fs::read(dir.join("materials/a/alpha.vtf")).unwrap()).unwrap().format_name(), "DXT5");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn results_do_not_depend_on_the_thread_count() {
        let mut snap = Vec::new();
        for threads in [1, 3] {
            let dir = tmp(&format!("threads{threads}"));
            for i in 0..5 {
                put(&dir, &format!("t{i}.vtf"), &make_vtf(512 + 64 * i, 512, 0, &make_rgba(512 + 64 * i, 512, i % 2 == 0), 2));
            }
            let res = optimize_textures(&dir, &Options { max_size: 256, min_bytes: 0, threads, ..Default::default() }, &mut quiet());
            let files: Vec<Vec<u8>> = (0..5).map(|i| std::fs::read(dir.join(format!("t{i}.vtf"))).unwrap()).collect();
            snap.push((res.converted.iter().map(|c| (c.rel.clone(), c.after)).collect::<Vec<_>>(), files));
            std::fs::remove_dir_all(&dir).unwrap();
        }
        assert_eq!(snap[0], snap[1]);
    }

    #[test]
    fn collects_normal_maps_from_vmts() {
        let dir = tmp("collect");
        put(&dir, "a.VMT", b"\"X\" { \"$BumpMap\" \" \\Brick\\Wall_N.VTF \" \"$basetexture\" \"brick/wall\" \"$normalmap2\" \"/rock/n\" }");
        put(&dir, "sub/b.vmt", b"\"X\" { \"$ssbump\" \"s/b\" }");
        put(&dir, "sub/c.txt", b"\"X\" { \"$bumpmap\" \"no\" }");
        let set = collect_normal_maps(&dir);
        let mut v: Vec<_> = set.into_iter().collect();
        v.sort();
        assert_eq!(v, vec!["materials/brick/wall_n.vtf", "materials/rock/n.vtf", "materials/s/b.vtf"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn js_trim_keeps_nel_and_strips_bom() {
        assert_eq!(js_trim("\u{feff} a\u{a0}"), "a");
        assert_eq!(js_trim("\u{85}a"), "\u{85}a");
    }
}
