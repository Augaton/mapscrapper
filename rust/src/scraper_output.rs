//! The output side of the scraper: the plan against the previous run, the BSP pakfile, the parallel copy, the stale files
//! cleanup and the state file.

use super::*;
use crate::bsp::{pack_files, Bsp, PackFile};
use crate::bsp_compress::compress_bsp;
use crate::crc32::crc32;
use crate::optimize::worker_count;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// Fingerprint of a file that goes inside the BSP.
enum Tag {
    Crc(u32),
    Mtime(f64),
}

struct PackSource {
    abs: PathBuf,
    size: u64,
    tag: Tag,
}

struct ToolResult {
    ok: bool,
    status: Option<i32>,
    output: String,
}

fn dir_size(dir: &Path) -> u64 {
    let mut total = 0;
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.filter_map(|e| e.ok()) {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                total += dir_size(&p);
            } else if let Ok(md) = fs::metadata(&p) {
                total += md.len();
            }
        }
    }
    total
}

/// Free bytes on the disk that holds `dir` (or its first existing parent); None when unknown.
fn free_space(dir: &Path) -> Option<u64> {
    let mut p = resolve_path(dir);
    while !is_dir(&p) {
        p = p.parent()?.to_path_buf();
    }
    free_space_of(&p)
}

#[cfg(windows)]
fn free_space_of(p: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
    }
    let wide: Vec<u16> = p.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
    // SAFETY: `wide` is NUL-terminated and the three out pointers are valid for a u64 each, for the duration of the call
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free) };
    (ok != 0).then_some(avail)
}

/// No statvfs without unsafe code or a crate: `df` is on every Linux / macOS.
#[cfg(not(windows))]
fn free_space_of(p: &Path) -> Option<u64> {
    let out = Command::new("df").arg("-Pk").arg("--").arg(p).stderr(Stdio::null()).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let line = text.lines().nth(1)?;
    let tokens: Vec<&str> = line.split_whitespace().collect();
    // Filesystem 1024-blocks Used Available Capacity Mounted-on: the capacity is the first "NN%" after the numbers
    let cap = tokens.iter().skip(3).position(|t| t.ends_with('%'))? + 3;
    tokens.get(cap - 1)?.parse::<u64>().ok()?.checked_mul(1024)
}

fn is_disk_full(e: &std::io::Error) -> bool {
    // ENOSPC on Unix; ERROR_DISK_FULL / ERROR_HANDLE_DISK_FULL on Windows
    matches!(e.raw_os_error(), Some(28) | Some(112) | Some(39))
}

/// Last `n` characters (UTF-16 units in the JS; characters are close enough for a message).
fn tail(s: &str, n: usize) -> String {
    let count = s.chars().count();
    s.chars().skip(count.saturating_sub(n)).collect()
}

fn read_state(file: &Path) -> Option<PrevState> {
    let text = fs::read_to_string(file).ok()?;
    let j = J::parse(&text)?;
    if j.get("version")?.as_f64()? != STATE_VERSION as f64 {
        return None;
    }
    let J::Obj(files) = j.get("files")? else { return None };
    let files = files
        .iter()
        .map(|(k, v)| {
            let pair = v.as_array().and_then(|a| Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?)));
            (k.clone(), pair)
        })
        .collect();
    let bsp = match j.get("bsp") {
        Some(b @ J::Obj(_)) => Some(PrevBsp {
            sig: b.get("sig").and_then(|s| s.as_str()).map(String::from),
            packed: b.get("packed").and_then(|p| p.as_array()).map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default(),
            compression: b.get("compression").and_then(|c| {
                Some(BspCompression { before: c.get("before")?.as_f64()? as u64, after: c.get("after")?.as_f64()? as u64, tool: c.get("tool")?.as_str()?.to_string() })
            }),
        }),
        _ => None,
    };
    Some(PrevState { optimize_sig: j.get("optimizeSig").and_then(|s| s.as_str()).map(String::from), files, bsp })
}

impl Scraper {
    /// Fails early (before any work) when the output folder is not ours to clear.
    pub(super) fn check_output(&mut self) -> Result<(), String> {
        if self.dry_run {
            return Ok(());
        }
        self.last_state = read_state(&self.state_file);
        if self.incremental && self.last_state.is_some() && is_dir(&self.output_dir) {
            self.prev_state = read_state(&self.state_file);
        }
        if self.prev_state.is_none() && is_dir(&self.output_dir) {
            let foreign: Vec<String> = list_names(&self.output_dir)
                .iter()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| !OUTPUT_ENTRIES.contains(&n.to_lowercase().as_str()))
                .collect();
            if !foreign.is_empty() {
                let files = foreign.iter().take(4).cloned().collect::<Vec<_>>().join(", ");
                return Err(self.t.t("error.refuseClear", &[("dir", &self.output_dir.to_string_lossy()), ("files", &files)]));
            }
        }
        Ok(())
    }

    /// Path + fingerprint of a file that goes inside the BSP (generated files only exist once execute() ran).
    fn pack_source(&mut self, p: &str) -> Option<PackSource> {
        if let Some(g) = self.generated.get(p) {
            let b = g.content.as_bytes();
            return Some(PackSource { abs: g.abs.clone(), size: b.len() as u64, tag: Tag::Crc(crc32(b)) });
        }
        let i = self.resolve(p)?;
        let (abs, size, mtime) = {
            let r = &self.resolved[i as usize];
            (r.path.clone(), r.size, r.mtime)
        };
        // content hash (not mtime) for small files, so that touching them does not force a BSP rebuild
        let tag = if size < (1 << 22) { Tag::Crc(crc32(&fs::read(&abs).ok()?)) } else { Tag::Mtime(mtime) };
        Some(PackSource { abs, size, tag })
    }

    pub(super) fn plan_bsp(&mut self) {
        let rel = format!("maps/{}.bsp", self.mapname);
        let Some(src) = self.bsp_path.clone() else {
            self.note("warn.noBsp", &[("file", &rel)]);
            return;
        };
        // Files that a workshop .gma cannot contain must travel inside the BSP.
        for f in self.copied.to_vec() {
            if f != rel && !is_gma_allowed(&f) {
                self.pack_list.add(&f);
                self.not_gma_allowed.push(f);
            }
        }
        let mut pack: Vec<(String, PackSource)> = Vec::new();
        for p in self.pack_list.to_vec() {
            if let Some(info) = self.pack_source(&p) {
                pack.push((p, info));
            }
        }
        pack.sort_by(|a, b| js_cmp(&a.0, &b.0));
        let (size, mtime) = fs::metadata(&src).map(|m| (m.len(), mtime_ms(&m))).unwrap_or((0, 0.0));
        let dest = self.output_dir.join(&rel);
        let mut sig = vec![
            J::from(size),
            J::Num(mtime),
            // not a mere `true`: up to 3.3 that also meant "asked for, but no bspzip was found"
            if self.compress_bsp { "lzma".into() } else { J::Bool(false) },
            J::Arr(pack.iter().map(|(r, i)| J::Arr(vec![r.as_str().into(), i.size.into(), match i.tag { Tag::Crc(c) => J::Int(c as i64), Tag::Mtime(m) => J::Num(m) }])).collect()),
        ];
        if !self.cubemap_copies.is_empty() {
            sig.push(self.cubemap_old.as_str().into());
        }
        let sig = J::Arr(sig).compact();
        let kept = self.prev_state.as_ref().and_then(|p| p.bsp.as_ref()).is_some_and(|b| b.sig.as_deref() == Some(sig.as_str())) && is_file(&dest);
        self.bsp_plan = Some(BspPlan { rel: rel.clone(), src, size, dest, sig, kept, pack: pack.into_iter().map(|(r, i)| (r, i.abs)).collect() });
        self.copied.add(&rel);
        self.stats.files += 1;
    }

    /// Decide what really has to be written, compare with the previous run, check the free space.
    pub(super) fn finalize_plan(&mut self, fmt: &dyn Fn(u64) -> String) -> Result<(), String> {
        let (mut write_bytes, mut write_files, mut kept_files, mut total_bytes) = (0u64, 0u64, 0u64, 0u64);
        let reset_vtf = self.prev_state.as_ref().is_some_and(|p| p.optimize_sig.as_deref() != Some(self.optimize_sig.as_str()));
        for e in self.plan_list.iter_mut() {
            total_bytes += e.size;
            if let Some(prev) = &self.prev_state {
                let vtf_reset = e.key.ends_with(".vtf") && reset_vtf;
                if let Some(Some((ps, pm))) = prev.files.get(&e.key) {
                    if !vtf_reset && *ps == e.size as f64 && *pm == e.mtime {
                        if let Ok(ds) = fs::metadata(self.output_dir.join(&e.key)) {
                            e.kept = true;
                            e.dest_size = ds.len();
                            kept_files += 1;
                            continue;
                        }
                    }
                }
            }
            write_bytes += e.size;
            write_files += 1;
        }
        if let Some(b) = &self.bsp_plan {
            total_bytes += b.size;
            if b.kept {
                kept_files += 1;
            } else {
                write_bytes += b.size;
                write_files += 1;
            }
        }

        let last = if self.dry_run { read_state(&self.state_file) } else { self.last_state.take() };
        if let Some(last) = &last {
            let mut d = Diff::default();
            let mut now: HashSet<&str> = HashSet::new();
            for e in &self.plan_list {
                now.insert(&e.key);
                match last.files.get(&e.key) {
                    None => {
                        d.added.push(e.key.clone());
                        d.added_bytes += e.size;
                    }
                    Some(Some((ps, pm))) if *ps == e.size as f64 && *pm == e.mtime => {}
                    Some(_) => d.changed.push(e.key.clone()),
                }
            }
            for (key, p) in &last.files {
                if !now.contains(key.as_str()) {
                    d.removed.push(key.clone());
                    d.removed_bytes += p.map_or(0, |(s, _)| s as u64);
                }
            }
            for l in [&mut d.added, &mut d.removed, &mut d.changed] {
                l.sort_by(|a, b| js_cmp(a, b));
            }
            self.diff = Some(d);
        }
        if !self.dry_run {
            self.last_state = last;
        }

        let mut free = None;
        if !self.dry_run {
            free = self.free_space.or_else(|| free_space(&self.output_dir));
            let margin = 64 * 1024 * 1024;
            if let Some(f) = free {
                if write_bytes + margin > f {
                    let reclaimed = if self.prev_state.is_none() && is_dir(&self.output_dir) { dir_size(&self.output_dir) } else { 0 };
                    if write_bytes + margin > f + reclaimed {
                        return Err(self.t.t("error.diskSpace", &[("dir", &self.output_dir.to_string_lossy()), ("need", &fmt(write_bytes)), ("free", &fmt(f + reclaimed))]));
                    }
                }
            }
        }
        self.plan_info = Some(PlanInfo {
            files: (self.plan_list.len() + usize::from(self.bsp_plan.is_some()) + self.generated.len()) as u64,
            bytes: total_bytes,
            write_files,
            write_bytes,
            kept_files,
            free,
        });
        Ok(())
    }

    fn prepare_output(&mut self) -> Result<(), String> {
        if self.prev_state.is_none() && is_dir(&self.output_dir) {
            fs::remove_dir_all(&self.output_dir).map_err(|e| format!("{e}, rm '{}'", self.output_dir.display()))?;
        }
        fs::create_dir_all(&self.output_dir).map_err(|e| format!("{e}, mkdir '{}'", self.output_dir.display()))?;
        for g in self.generated.values() {
            if let Some(d) = g.abs.parent() {
                fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            fs::write(&g.abs, &g.content).map_err(|e| format!("{e}, open '{}'", g.abs.display()))?;
        }
        Ok(())
    }

    /// Copy what changed with several threads: file by file under a temporary name, renamed once complete. The result
    /// (warnings, state, accounting) is gathered in plan order, so it does not depend on which thread was faster.
    fn copy_all(&mut self) -> Result<(), String> {
        let todo: Vec<usize> = (0..self.plan_list.len()).filter(|&i| !self.plan_list[i].kept).collect();
        let total_bytes: u64 = todo.iter().map(|&i| self.plan_list[i].size).sum();
        let total_files = todo.len() as u64;
        let mut dirs: HashSet<PathBuf> = HashSet::new();
        for &i in &todo {
            if let Some(d) = self.output_dir.join(&self.plan_list[i].key).parent() {
                dirs.insert(d.to_path_buf());
            }
        }
        for d in &dirs {
            fs::create_dir_all(d).map_err(|e| format!("{e}, mkdir '{}'", d.display()))?;
        }

        let cb = self.callbacks.on_progress.as_deref();
        let plan_list = &self.plan_list;
        let out_dir = &self.output_dir;
        let next = AtomicUsize::new(0);
        let (done_bytes, done_files) = (AtomicU64::new(0), AtomicU64::new(0));
        let last_emit = Mutex::new(Instant::now());
        let fatal: Mutex<Option<String>> = Mutex::new(None);
        let failures: Mutex<Vec<(usize, String)>> = Mutex::new(Vec::new());
        let progress = |current: &str, force: bool| {
            if !force {
                let Ok(mut last) = last_emit.lock() else { return };
                if last.elapsed() < Duration::from_millis(80) {
                    return;
                }
                *last = Instant::now();
            }
            if let Some(cb) = cb {
                cb(&ProgressEvent { done_bytes: done_bytes.load(Ordering::Relaxed), total_bytes, done_files: done_files.load(Ordering::Relaxed), total_files, current: current.to_string() });
            }
        };
        let worker = || {
            while fatal.lock().map_or(true, |f| f.is_none()) {
                // a full disk stops every worker, not just the one that hit it
                let n = next.fetch_add(1, Ordering::Relaxed);
                let Some(&i) = todo.get(n) else { return };
                let e = &plan_list[i];
                let dest = out_dir.join(&e.key);
                let mut tmp = dest.as_os_str().to_owned();
                tmp.push(TMP_SUFFIX);
                let tmp = PathBuf::from(tmp);
                // defence in depth: the key never holds "..", but the destination must stay inside the output folder anyway
                let inside = dest.strip_prefix(out_dir).is_ok_and(|r| r.components().all(|c| matches!(c, Component::Normal(_))));
                let res = if inside { fs::copy(&e.src, &tmp).and_then(|_| fs::rename(&tmp, &dest)) } else { Err(std::io::Error::other("path escapes the output folder")) };
                if let Err(err) = res {
                    let _ = fs::remove_file(&tmp);
                    if is_disk_full(&err) {
                        if let Ok(mut f) = fatal.lock() {
                            *f = Some(format!("{err}, copyfile '{}' -> '{}'", e.src.display(), tmp.display()));
                        }
                        return;
                    }
                    if let Ok(mut f) = failures.lock() {
                        f.push((i, err.to_string()));
                    }
                }
                done_bytes.fetch_add(e.size, Ordering::Relaxed);
                done_files.fetch_add(1, Ordering::Relaxed);
                progress(&e.key, false);
            }
        };
        progress("", true);
        let threads = self.copy_threads.min(todo.len()).max(1);
        std::thread::scope(|s| {
            for _ in 1..threads {
                s.spawn(worker);
            }
            worker();
        });
        if let Some(f) = fatal.into_inner().ok().flatten() {
            return Err(f);
        }
        progress("", true);

        let mut failed = failures.into_inner().unwrap_or_default();
        failed.sort();
        for (i, msg) in failed {
            self.plan_list[i].failed = true;
            let key = self.plan_list[i].key.clone();
            self.warn("warn.copyFailed", &[("file", &key), ("error", &msg)]);
        }
        for i in 0..self.plan_list.len() {
            let e = &self.plan_list[i];
            if e.failed {
                continue;
            }
            let (key, size, mtime, kept, dest_size) = (e.key.clone(), e.size, e.mtime, e.kept, e.dest_size);
            if kept {
                self.stats.kept += 1;
            } else {
                self.stats.written += 1;
            }
            self.state_files.push((key.clone(), size, mtime));
            self.account(&key, if kept { dest_size } else { size });
        }
        Ok(())
    }

    /// Incremental mode: delete what a previous run copied and the map no longer needs.
    fn remove_stale(&mut self) -> Result<(), String> {
        if self.prev_state.is_none() {
            return Ok(());
        }
        let mut stale = 0;
        walk_stale(&self.output_dir, "", &self.copied, &mut stale)?;
        self.stats.stale += stale;
        Ok(())
    }

    pub(super) fn execute_inner(&mut self) -> Result<(), String> {
        if self.dry_run {
            for i in 0..self.plan_list.len() {
                let (k, s) = (self.plan_list[i].key.clone(), self.plan_list[i].size);
                self.account(&k, s);
            }
            return self.execute_bsp();
        }
        self.phase(Some("phase.prepare"));
        self.prepare_output()?;
        self.phase(Some("phase.copy"));
        self.copy_all()?;
        self.execute_bsp()?;
        self.phase(Some("phase.cleanup"));
        self.remove_stale()?;
        // atomic: a crash never leaves a half-written state behind; the state is optional
        let mut tmp = self.state_file.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        if fs::write(&tmp, self.state_json()).and_then(|_| fs::rename(&tmp, &self.state_file)).is_err() {
            let _ = fs::remove_file(&tmp);
        }
        Ok(())
    }

    fn state_json(&self) -> String {
        let files = J::Obj(self.state_files.iter().map(|(k, s, m)| (k.clone(), J::Arr(vec![(*s).into(), J::Num(*m)]))).collect());
        let bsp = self.state_bsp.as_ref().map_or(J::Null, |(sig, packed, c)| {
            J::obj([
                ("sig", sig.as_str().into()),
                ("packed", J::strs(packed)),
                ("compression", c.as_ref().map_or(J::Null, |c| J::obj([("before", c.before.into()), ("after", c.after.into()), ("tool", c.tool.as_str().into())]))),
            ])
        });
        J::obj([("version", STATE_VERSION.into()), ("optimizeSig", self.optimize_sig.as_str().into()), ("files", files), ("bsp", bsp)]).compact()
    }

    fn find_tool(&self, names: &[&str]) -> Option<PathBuf> {
        let base = self.gamepath.parent()?;
        for dir in ["bin", "bin/win64", "bin/x64"] {
            for n in names {
                let p = base.join(dir).join(n);
                if is_file(&p) {
                    return Some(p);
                }
            }
        }
        None
    }

    /// Run a Valve tool (a BSP compression takes minutes), killed after `timeout`.
    fn run_tool(&self, exe: &Path, args: &[&std::ffi::OsStr], timeout: Duration) -> ToolResult {
        let mut cmd = Command::new(exe);
        cmd.args(args).env("VPROJECT", &self.gamepath).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        if let Some(d) = exe.parent() {
            cmd.current_dir(d);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return ToolResult { ok: false, status: None, output: tail(e.to_string().trim(), 300) },
        };
        fn drain<R: Read + Send + 'static>(r: Option<R>) -> std::thread::JoinHandle<String> {
            std::thread::spawn(move || {
                let mut keep: Vec<u8> = Vec::new();
                if let Some(mut r) = r {
                    let mut buf = [0u8; 4096];
                    while let Ok(n) = r.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        keep.extend_from_slice(&buf[..n]);
                        if keep.len() > 16000 {
                            keep.drain(..keep.len() - 8000);
                        }
                    }
                }
                String::from_utf8_lossy(&keep).into_owned()
            })
        }
        let (out_h, err_h) = (drain(child.stdout.take()), drain(child.stderr.take()));
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break s.code(),
                Ok(None) if start.elapsed() > timeout => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(_) => break None,
            }
        };
        let (out, err) = (out_h.join().unwrap_or_default(), err_h.join().unwrap_or_default());
        let text = tail(&out, 4000);
        let err = tail(&err, 4000);
        ToolResult { ok: status == Some(0), status, output: tail(js_trim(if err.is_empty() { &text } else { &err }), 300) }
    }

    fn execute_bsp(&mut self) -> Result<(), String> {
        if let Some(b) = self.bsp_plan.take() {
            let r = self.execute_bsp_plan(&b);
            self.bsp_plan = Some(b);
            r?;
        }
        self.report_cubemaps();
        Ok(())
    }

    /// Says what became of the cubemaps of a renamed map. The BSP that was written answers, so that neither a BSP kept from a
    /// previous run nor one that could not be repacked is said to be fixed when it is not.
    fn report_cubemaps(&mut self) {
        if self.cubemap_copies.is_empty() {
            return;
        }
        let fixed = |dest: &Path| Bsp::open(dest).and_then(|b| b.pak()).is_ok_and(|p| self.cubemap_copies.iter().all(|(_, to)| p.has(to)));
        let key = match &self.bsp_plan {
            Some(_) if self.dry_run => "note.cubemapsWillFix",
            Some(b) if fixed(&b.dest) => "note.cubemapsFixed",
            _ => "note.cubemapsRenamed",
        };
        let (old, map, n) = (self.cubemap_old.clone(), self.mapname.clone(), self.cubemap_copies.len().to_string());
        self.note(key, &[("old", &old), ("map", &map), ("n", &n)]);
    }

    fn execute_bsp_plan(&mut self, b: &BspPlan) -> Result<(), String> {
        let names: Vec<String> = b.pack.iter().map(|(r, _)| r.clone()).collect();
        if self.dry_run {
            self.packed = names;
            self.account(&b.rel, b.size);
            return Ok(());
        }
        if b.kept {
            let prev = self.prev_state.as_ref().and_then(|p| p.bsp.as_ref());
            self.packed = prev.map(|p| p.packed.clone()).unwrap_or_default();
            self.bsp_compression = prev.and_then(|p| p.compression.clone());
            self.stats.kept += 1;
        } else {
            self.phase(Some("phase.pack"));
            if let Some(d) = b.dest.parent() {
                fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            // built under a temporary name (still ending in .bsp for Valve's tools), renamed once complete
            let work = b.dest.with_file_name(format!("{}{}.bsp", self.mapname, TMP_SUFFIX));
            let _ = fs::remove_file(&work);
            let r = self.build_bsp(b, &work, &names);
            if let Err(e) = r {
                let _ = fs::remove_file(&work);
                return Err(e);
            }
            self.stats.written += 1;
        }
        let lost: Vec<&String> = self.not_gma_allowed.iter().filter(|f| !self.packed.contains(f)).collect();
        if !lost.is_empty() {
            let files = format!("{}{}", lost.iter().take(6).map(|s| s.as_str()).collect::<Vec<_>>().join(", "), if lost.len() > 6 { "\u{2026}" } else { "" });
            let count = lost.len().to_string();
            self.warn("warn.notEmbedded", &[("count", &count), ("files", &files)]);
        }
        self.state_bsp = Some((b.sig.clone(), self.packed.clone(), self.bsp_compression.clone()));
        let size = fs::metadata(&b.dest).map_err(|e| e.to_string())?.len();
        self.account(&b.rel, size);
        Ok(())
    }

    fn build_bsp(&mut self, b: &BspPlan, work: &Path, names: &[String]) -> Result<(), String> {
        if !b.pack.is_empty() || !self.cubemap_copies.is_empty() {
            let files: Vec<PackFile> = b.pack.iter().map(|(r, a)| PackFile { rel: r.clone(), abs: a.clone() }).collect();
            // native pakfile writer: no external tool needed
            match pack_files(&b.src, work, &files, &self.cubemap_copies) {
                Ok(_) => self.packed = names.to_vec(),
                // only the cubemaps were to be copied, which bspzip cannot do: report_cubemaps() says that they were not
                Err(_) if b.pack.is_empty() => {
                    let _ = fs::remove_file(work);
                }
                Err(e) => {
                    // unusual pakfile: fall back to Valve's tool (bspzipplusplus first: GMod's own bspzip bloats the BSP)
                    let _ = fs::remove_file(work);
                    match self.find_tool(&["bspzipplusplus.exe"]).or_else(|| self.find_tool(&["bspzip.exe"])) {
                        None => self.warn("warn.packNoTool", &[("error", &e)]),
                        Some(tool) => {
                            let list_file = self.output_dir.join("zipfiles.txt");
                            let list: String = b.pack.iter().flat_map(|(r, a)| [r.clone(), a.to_string_lossy().into_owned()]).collect::<Vec<_>>().join("\r\n") + "\r\n";
                            fs::write(&list_file, list).map_err(|e| e.to_string())?;
                            let r = self.run_tool(&tool, &["-addorupdatelist".as_ref(), b.src.as_os_str(), list_file.as_os_str(), work.as_os_str()], Duration::from_secs(600));
                            let _ = fs::remove_file(&list_file);
                            if r.ok && is_file(work) {
                                self.packed = names.to_vec();
                            } else {
                                let _ = fs::remove_file(work);
                                let tool_name = tool.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                                let status = r.status.map_or("null".to_string(), |s| s.to_string());
                                self.warn("warn.packFailed", &[("error", &e), ("tool", &tool_name), ("status", &status), ("output", &r.output)]);
                            }
                        }
                    }
                }
            }
        }
        if !is_file(work) {
            fs::copy(&b.src, work).map_err(|e| format!("{e}, copyfile '{}' -> '{}'", b.src.display(), work.display()))?;
        }
        if self.compress_bsp {
            self.phase(Some("phase.compress"));
            self.compress_output_bsp(work)?;
        }
        fs::rename(work, &b.dest).map_err(|e| e.to_string())
    }

    fn compress_output_bsp(&mut self, dest: &Path) -> Result<(), String> {
        let cb = self.callbacks.on_progress.as_deref();
        let progress = |done_bytes: u64, total_bytes: u64| {
            if let Some(cb) = cb {
                cb(&ProgressEvent { done_bytes, total_bytes, ..Default::default() });
            }
        };
        match compress_bsp(dest, dest, worker_count(self.threads), &progress) {
            Ok((before, after)) if after < before => {
                self.bsp_compression = Some(BspCompression { before, after, tool: "LZMA".to_string() });
                self.note("note.bspCompressed", &[]);
            }
            Ok(_) => self.note("note.bspNoGain", &[]),
            // the uncompressed BSP is as good as the source: ship it, and say so
            Err(e) => self.warn("warn.compressFailed", &[("error", &e)]),
        }
        Ok(())
    }
}

fn walk_stale(dir: &Path, rel_dir: &str, copied: &OSet, stale: &mut u64) -> Result<bool, String> {
    let mut left = false;
    let rd = fs::read_dir(dir).map_err(|e| format!("{e}, scandir '{}'", dir.display()))?;
    for e in rd.filter_map(|e| e.ok()) {
        let abs = e.path();
        let name = e.file_name().to_string_lossy().to_lowercase();
        let rel = if rel_dir.is_empty() { name } else { format!("{rel_dir}/{name}") };
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            if walk_stale(&abs, &rel, copied, stale)? {
                left = true;
            } else {
                fs::remove_dir(&abs).map_err(|e| format!("{e}, rmdir '{}'", abs.display()))?;
            }
        } else if copied.has(&rel) || rel == "addon.json" {
            left = true;
        } else {
            let _ = fs::remove_file(&abs);
            *stale += 1;
        }
    }
    Ok(left)
}
