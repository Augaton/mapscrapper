//! Text and HTML reports written next to the output folder (port of src/report.js).

use crate::i18n::T;
use crate::optimize::OptimizeResult;
use crate::publish::BuildResult;
use crate::scraper::{describe_chain, describe_ref, ChainRef, Summary, WsEntry};
use crate::scraper_util::J;
use crate::ui::{js_trim, Fmt};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const WORKSHOP_URL: &str = "https://steamcommunity.com/sharedfiles/filedetails/?id=";

/// What the reports need besides the run summary.
pub struct Extras<'a> {
    pub opt_res: Option<&'a OptimizeResult>,
    pub gma_res: Option<&'a BuildResult>,
    pub t: T,
    pub fmt: Fmt,
    pub version: &'a str,
}

/// Paths of the files `write_reports` wrote.
#[derive(Debug, Clone, PartialEq)]
pub struct Reports {
    pub txt: PathBuf,
    pub html: PathBuf,
}

// ---------- JS-compatible helpers ----------

/// `String(s).padStart(n)`: counts UTF-16 units like JS.
fn pad_start(s: &str, n: usize) -> String {
    let len = s.encode_utf16().count();
    format!("{}{}", " ".repeat(n.saturating_sub(len)), s)
}

fn pad_end(s: &str, n: usize) -> String {
    let len = s.encode_utf16().count();
    format!("{}{}", s, " ".repeat(n.saturating_sub(len)))
}

/// `/\s*:\s*$/` removed from the end (a label like "Total :").
fn strip_colon_tail(s: &str) -> String {
    let ws = |c: char| js_trim(&c.to_string()).is_empty();
    let body = s.trim_end_matches(ws);
    match body.strip_suffix(':') {
        Some(rest) => rest.trim_end_matches(ws).to_string(),
        None => s.to_string(),
    }
}

/// `s.replace(/^\S+\s+/, '')`.
fn drop_first_word(s: &str) -> String {
    let ws = |c: char| js_trim(&c.to_string()).is_empty();
    let after_word = s.trim_start_matches(|c: char| !ws(c));
    if after_word.len() == s.len() {
        return s.to_string();
    }
    let rest = after_word.trim_start_matches(ws);
    if rest.len() == after_word.len() {
        return s.to_string(); // \S+ must be followed by whitespace
    }
    rest.to_string()
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

/// `new Date().toLocaleString(lang)` for the two languages of the app.
fn format_date(lang: &str, (y, mo, d, h, mi, s): (u32, u32, u32, u32, u32, u32)) -> String {
    if lang == "fr" {
        format!("{d:02}/{mo:02}/{y} {h:02}:{mi:02}:{s:02}")
    } else {
        let h12 = if h % 12 == 0 { 12 } else { h % 12 };
        format!("{mo}/{d}/{y}, {h12}:{mi:02}:{s:02} {}", if h < 12 { "AM" } else { "PM" })
    }
}

/// Local time as (year, month, day, hour, minute, second). The std library has no local time zone: a small system call
/// instead of a date crate (UTC if the platform is unknown).
fn local_now() -> (u32, u32, u32, u32, u32, u32) {
    #[cfg(unix)]
    {
        #[repr(C)]
        struct Tm {
            sec: i32,
            min: i32,
            hour: i32,
            mday: i32,
            mon: i32,
            year: i32,
            wday: i32,
            yday: i32,
            isdst: i32,
            gmtoff: i64,
            zone: usize,
        }
        extern "C" {
            fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm;
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let mut tm = Tm { sec: 0, min: 0, hour: 0, mday: 0, mon: 0, year: 0, wday: 0, yday: 0, isdst: 0, gmtoff: 0, zone: 0 };
        // SAFETY: `tm` is a correctly laid out, writable struct; localtime_r only writes into it.
        if !unsafe { localtime_r(&now, &mut tm) }.is_null() {
            return ((tm.year + 1900) as u32, (tm.mon + 1) as u32, tm.mday as u32, tm.hour as u32, tm.min as u32, tm.sec as u32);
        }
    }
    #[cfg(windows)]
    {
        #[repr(C)]
        struct SystemTime {
            year: u16,
            month: u16,
            dow: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            ms: u16,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetLocalTime(t: *mut SystemTime);
        }
        let mut st = SystemTime { year: 0, month: 0, dow: 0, day: 0, hour: 0, minute: 0, second: 0, ms: 0 };
        // SAFETY: `st` is a correctly laid out, writable SYSTEMTIME.
        unsafe { GetLocalTime(&mut st) };
        return (st.year as u32, st.month as u32, st.day as u32, st.hour as u32, st.minute as u32, st.second as u32);
    }
    #[allow(unreachable_code)]
    {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let (days, rem) = (secs / 86400, secs % 86400);
        // civil-from-days (Howard Hinnant)
        let z = days as i64 + 719468;
        let era = z / 146097;
        let doe = z - era * 146097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        let y = (yoe + era * 400 + i64::from(m <= 2)) as u32;
        (y, m, d, (rem / 3600) as u32, (rem % 3600 / 60) as u32, (rem % 60) as u32)
    }
}

fn now_string(lang: &str) -> String {
    format_date(lang, local_now())
}

fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut o = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        o.push(A[(n >> 18) as usize & 63] as char);
        o.push(A[(n >> 12) as usize & 63] as char);
        o.push(if c.len() > 1 { A[(n >> 6) as usize & 63] as char } else { '=' });
        o.push(if c.len() > 2 { A[n as usize & 63] as char } else { '=' });
    }
    o
}

/// `pathToFileURL(p).href`, or None for a path it cannot express.
fn file_url(p: &str) -> Option<String> {
    let enc = |s: &str| {
        let mut o = String::new();
        for &b in s.as_bytes() {
            if b <= 0x20 || b >= 0x7f || b"\"#%<>?[\\]^`{|}~".contains(&b) {
                let _ = write!(o, "%{b:02X}");
            } else {
                o.push(b as char);
            }
        }
        o
    };
    if p.is_empty() || p.contains('\0') {
        return None;
    }
    let b = p.as_bytes();
    let windows = (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':') || p.starts_with("\\\\");
    let abs = if windows || p.starts_with('/') {
        p.to_string()
    } else {
        std::path::absolute(Path::new(p)).ok()?.to_string_lossy().into_owned()
    };
    if windows {
        let s = abs.replace('\\', "/");
        return Some(match s.strip_prefix("//") {
            Some(unc) => {
                let (host, rest) = unc.split_once('/')?;
                format!("file://{host}/{}", enc(rest))
            }
            None => format!("file:///{}", enc(&s)),
        });
    }
    // Resolve "." and ".." and repeated slashes like path.resolve (a trailing slash is kept).
    let mut segs: Vec<&str> = Vec::new();
    for s in abs.split('/') {
        match s {
            "" | "." => {}
            ".." => {
                segs.pop();
            }
            s => segs.push(s),
        }
    }
    let mut url = String::from("file://");
    for s in &segs {
        url.push('/');
        url.push_str(&enc(s));
    }
    if segs.is_empty() || abs.ends_with('/') {
        url.push('/');
    }
    Some(url)
}

fn lookup(list: &[(String, Vec<ChainRef>)]) -> HashMap<&str, &[ChainRef]> {
    list.iter().map(|(k, v)| (k.as_str(), v.as_slice())).collect()
}

fn d(n: impl std::fmt::Display) -> String {
    n.to_string()
}

/// `Number.prototype.toFixed(1)` for the bar widths (0.5..=100): the exact decimal value rounds half up, where Rust's
/// `{:.1}` rounds ties to even (JS (12.25).toFixed(1) is "12.3").
fn to_fixed1(v: f64) -> String {
    let full = format!("{v:.60}");
    let (int, frac) = full.split_once('.').unwrap_or((&full, ""));
    let tenths = int.parse::<u64>().unwrap_or(0) * 10 + u64::from(frac.as_bytes().first().map_or(0, |b| b - b'0'));
    let n = tenths + u64::from(frac.as_bytes().get(1).is_some_and(|b| *b >= b'5'));
    format!("{}.{}", n / 10, n % 10)
}

// ---------- text ----------

fn section(l: &mut Vec<String>, title: &str, items: impl IntoIterator<Item = String>) {
    let items: Vec<String> = items.into_iter().collect();
    l.push(String::new());
    l.push(format!("== {title} ({}) ==", items.len()));
    l.extend(items);
}

fn addon_line(a: &WsEntry, t: &T, fmt: &Fmt) -> String {
    let size = if a.bytes > 0 { fmt.bytes(a.bytes as f64) } else { String::new() };
    let url = if a.id.is_empty() { "(local .gma)".to_string() } else { format!("{WORKSHOP_URL}{}", a.id) };
    format!("{} {} {}  {}  {}", pad_start(&a.files.to_string(), 6), t.t("sum.filesWord", &[]), pad_start(&size, 10), url, a.name)
}

fn bsp_detail(b: &crate::scraper::BspInfo, t: &T) -> String {
    let tag = if b.compressed { t.t("sum.bspCompressedTag", &[]) } else { String::new() };
    t.t("sum.bspDetail", &[("version", &d(b.version)), ("compressed", &tag), ("pak", &d(b.pak_files))])
}

fn diff_text(df: &crate::scraper::Diff, t: &T, fmt: &Fmt) -> String {
    t.t(
        "sum.diff",
        &[
            ("added", &d(df.added.len())),
            ("addedSize", &fmt.bytes(df.added_bytes as f64)),
            ("removed", &d(df.removed.len())),
            ("removedSize", &fmt.bytes(df.removed_bytes as f64)),
            ("changed", &d(df.changed.len())),
        ],
    )
}

/// The `Stats:` / `Referenced:` lines come straight from the JSON of the summary (same keys and order as JS).
fn json_field(r: &Summary, key: &str) -> String {
    r.to_json().get(key).map_or_else(|| "undefined".to_string(), J::compact)
}

pub fn text_report(r: &Summary, e: &Extras) -> String {
    let (t, fmt) = (&e.t, &e.fmt);
    let mut l: Vec<String> = Vec::new();
    l.push(t.t("rep.title", &[("map", &r.mapname)]));
    l.push(t.t("rep.generated", &[("date", &now_string(t.lang())), ("version", e.version)]));
    l.push(format!("{}: {}", t.t("rep.output", &[]), r.output_dir));
    l.push(format!("{}: {}", t.t("rep.duration", &[]), fmt.duration(r.ms as f64)));
    l.push(String::new());
    l.push(format!("Stats: {}", json_field(r, "stats")));
    l.push(format!("Referenced: {}", json_field(r, "referenced")));
    if r.dry_run {
        l.push(t.t("rep.dry", &[]));
    }
    if let Some(b) = &r.bsp {
        l.push(format!("BSP: {} ({})", b.file, bsp_detail(b, t)));
    }
    if let Some(c) = &r.bsp_compression {
        l.push(format!("{} {} -> {} ({})", t.t("sum.bspCompressed", &[]), fmt.bytes(c.before as f64), fmt.bytes(c.after as f64), c.tool));
    }
    let files_word = t.t("sum.filesWord", &[]);
    if let Some(g) = e.gma_res {
        section(&mut l, &t.t("rep.archives", &[]), g.archives.iter().map(|a| format!("{}  {} {}  {}", pad_start(&fmt.bytes(a.size as f64), 10), a.count, files_word, a.file.to_string_lossy())));
    }
    if let Some(o) = e.opt_res {
        section(&mut l, &format!("{}: {} -> {}", t.t("rep.optimisation", &[]), fmt.bytes(o.before as f64), fmt.bytes(o.after as f64)), o.converted.iter().map(|c| {
            format!("{} -> {}  {}  ({} -> {})", pad_start(&fmt.bytes(c.before as f64), 10), pad_start(&fmt.bytes(c.after as f64), 10), c.rel, c.from, c.to)
        }));
        section(&mut l, &t.t("rep.optSkipped", &[]), o.skipped.iter().map(|x| format!("{}  {}  ({})", pad_start(&fmt.bytes(x.size as f64), 10), x.rel, x.reason)));
    }
    if let Some(df) = &r.diff {
        l.push(String::new());
        l.push(format!("== {} ==", t.t("rep.diff", &[])));
        l.push(diff_text(df, t, fmt));
        for (label, list, sign) in [(t.t("rep.added", &[]), &df.added, '+'), (t.t("rep.removed", &[]), &df.removed, '-'), (t.t("rep.changed", &[]), &df.changed, '~')] {
            if !list.is_empty() {
                l.push(format!("-- {label} ({})", list.len()));
                l.extend(list.iter().map(|f| format!("{sign} {f}")));
            }
        }
    }
    section(&mut l, &t.t("rep.sizeByCategory", &[]), r.bytes.entries().iter().map(|(c, n)| format!("{} {}", pad_end(c, 10), fmt.bytes(*n as f64))));
    let sized = |v: &[crate::scraper::Largest]| v.iter().map(|f| format!("{}  {}", pad_start(&fmt.bytes(f.size as f64), 10), f.rel)).collect::<Vec<_>>();
    section(&mut l, &t.t("rep.largest", &[]), sized(&r.largest));
    section(&mut l, &t.t("rep.bigTextures", &[]), sized(&r.big_textures));
    let missing_refs = lookup(&r.missing_refs);
    let chain_text = |refs: Option<&&[ChainRef]>| describe_chain(refs.copied().unwrap_or(&[]), t).replace('←', "<-");
    let mut missing = Vec::new();
    for f in &r.missing {
        missing.push(f.clone());
        let c = chain_text(missing_refs.get(f.as_str()));
        if !c.is_empty() {
            missing.push(format!("      <- {c}"));
        }
    }
    section(&mut l, &t.t("rep.missing", &[]), missing);
    for (key, list) in [("rep.wsExcluded", &r.workshop.excluded), ("rep.wsExtracted", &r.workshop.extracted), ("rep.wsRequired", &r.workshop.required)] {
        section(&mut l, &t.t(key, &[]), list.iter().map(|a| addon_line(a, t, fmt)));
    }
    section(
        &mut l,
        &t.t("rep.wsDuplicates", &[]),
        r.workshop.duplicates.iter().map(|a| format!("{}{}", addon_line(a, t, fmt), if a.id.is_empty() { String::new() } else { format!("   -> --exclude-workshop {}", a.id) })),
    );
    let providers: HashMap<&str, &str> = r.workshop_providers.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    section(&mut l, &t.t("rep.wsFiles", &[]), r.workshop_missing.iter().map(|f| format!("{f}   <- {}", providers.get(f.as_str()).unwrap_or(&""))));
    section(&mut l, &t.t("rep.incomplete", &[]), r.incomplete_models.iter().cloned());
    section(&mut l, &t.t("rep.packed", &[]), r.packed.iter().cloned());
    section(&mut l, &t.t("rep.notGma", &[]), r.not_gma_allowed.iter().cloned());
    section(&mut l, &t.t("rep.warnings", &[]), r.warnings.iter().cloned().chain(r.workshop.errors.iter().map(|x| format!("workshop: {x}"))));
    section(&mut l, &t.t("rep.notes", &[]), r.notes.iter().cloned());
    let unresolved_refs = lookup(&r.unresolved_refs);
    let unresolved = |kind: &str, names: &[String]| -> Vec<String> {
        names
            .iter()
            .map(|n| {
                let c = chain_text(unresolved_refs.get(format!("{kind}:{n}").as_str()));
                if c.is_empty() { n.clone() } else { format!("{n}   <- {c}") }
            })
            .collect()
    };
    section(&mut l, &t.t("rep.unresolvedEffects", &[]), unresolved("effect", &r.unresolved.effects));
    section(&mut l, &t.t("rep.unresolvedSoundscapes", &[]), unresolved("soundscape", &r.unresolved.soundscapes));
    section(&mut l, &t.t("rep.unresolvedSoundscripts", &[]), unresolved("soundscript", &r.unresolved.soundscripts));
    section(&mut l, &t.t("rep.stock", &[]), r.stock.iter().cloned());
    section(&mut l, &t.t("rep.timings", &[]), r.timings.iter().map(|(n, ms)| format!("{} ms  {n}", pad_start(&ms.to_string(), 7))));
    section(&mut l, &t.t("rep.searchPaths", &[]), r.search_paths.iter().cloned());
    section(&mut l, &t.t("rep.vpks", &[]), r.vpk_files.iter().cloned());
    let mut out = l.join("\n");
    out.push('\n');
    out
}

// ---------- html ----------

fn csp() -> String {
    // The report is opened from disk and shows names taken from third-party maps: even if an escape were missed, only this
    // one script (matched by its hash) may run, and nothing may be loaded, submitted or re-based. Inline CSS stays (the
    // bars set a width).
    format!("default-src 'none'; script-src 'sha256-{}'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'", base64(&Sha256::digest(JS.as_bytes())))
}

fn html_chain(chain: Option<&&[ChainRef]>, t: &T) -> String {
    let chain = match chain {
        Some(c) if !c.is_empty() => c,
        _ => return String::new(),
    };
    let links: Vec<String> = chain
        .iter()
        .map(|r| match r {
            ChainRef::Entity(en) => {
                let mut parts = vec![if en.cls.is_empty() { "entity".to_string() } else { en.cls.clone() }];
                if !en.id.is_empty() {
                    parts.push(format!("#{}", en.id));
                }
                if !en.name.is_empty() {
                    parts.push(format!("\"{}\"", en.name));
                }
                if let Some(f) = en.file.as_ref().filter(|f| !f.is_empty()) {
                    parts.push(format!("[{f}]"));
                }
                let mut s = format!("<span class=\"ent\">{}</span>", esc(&parts.join(" ")));
                if !en.origin.is_empty() {
                    let _ = write!(s, " <button class=\"copy\" data-copy=\"{0}\" title=\"Hammer: View &gt; Go to Coordinates\">{0}</button>", esc(&en.origin));
                }
                s
            }
            ChainRef::Text(_) => format!("<code>{}</code>", esc(&describe_ref(r, t))),
            _ => format!("<span class=\"ent\">{}</span>", esc(&describe_ref(r, t))),
        })
        .collect();
    format!("<span class=\"chain\">{}</span>", links.join("<span class=\"arrow\">←</span>"))
}

struct Page {
    parts: Vec<String>,
    nav: Vec<String>,
}

impl Page {
    /// An empty body leaves the section out.
    fn section(&mut self, id: &str, title: &str, body: &str, count: Option<usize>) {
        if body.is_empty() {
            return;
        }
        let c = count.map(|c| (format!(" <b>{c}</b>"), format!("<span class=\"tag\">{c}</span>")));
        self.nav.push(format!("<a href=\"#{id}\">{}{}</a>", esc(title), c.as_ref().map_or("", |c| &c.0)));
        self.parts.push(format!("<h2 id=\"{id}\">{}{}</h2>{body}", esc(title), c.as_ref().map_or("", |c| &c.1)));
    }
}

fn table(t: &T, id: &str, heads: &[&str], rows: &[String], filter: bool) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let input = if filter { format!("<input class=\"filter\" data-filter=\"#{id}\" placeholder=\"{}\">", esc(&t.t("rep.filter", &[]))) } else { String::new() };
    let ths: String = heads.iter().map(|h| format!("<th data-sort>{}</th>", esc(h))).collect();
    format!("{input}<div class=\"box\"><table id=\"{id}\"><thead><tr>{ths}</tr></thead><tbody>{}</tbody></table></div>", rows.concat())
}

fn list_box(items: &[String]) -> String {
    if items.is_empty() {
        return String::new();
    }
    let lis: String = items.iter().map(|i| format!("<li><code>{}</code></li>", esc(i))).collect();
    format!("<div class=\"box\"><ul>{lis}</ul></div>")
}

fn details(title: &str, count: usize, body: &str) -> String {
    if body.is_empty() {
        return String::new();
    }
    format!("<details><summary>{} <span class=\"tag\">{count}</span></summary>{body}</details>", esc(title))
}

fn size_cell(fmt: &Fmt, n: u64) -> String {
    format!("<td class=\"num\" data-v=\"{n}\">{}</td>", esc(&fmt.bytes(n as f64)))
}

fn addon_rows(list: &[WsEntry], fmt: &Fmt) -> Vec<String> {
    list.iter()
        .map(|a| {
            let first = if a.id.is_empty() {
                esc(if a.name.is_empty() { "(local .gma)" } else { &a.name })
            } else {
                format!("<a href=\"{WORKSHOP_URL}{}\" target=\"_blank\" rel=\"noopener\">{}</a>", esc(&a.id), esc(if a.name.is_empty() { &a.id } else { &a.name }))
            };
            let size = if a.bytes > 0 { size_cell(fmt, a.bytes) } else { "<td></td>".to_string() };
            format!("<tr><td>{first}</td><td class=\"num\" data-v=\"{0}\">{0}</td>{size}<td><code>{1}</code></td></tr>", a.files, esc(&a.id))
        })
        .collect()
}

fn card(value: &str, label: &str, cls: &str) -> String {
    format!("<div class=\"card {cls}\"><b>{}</b><span>{}</span></div>", esc(value), esc(label))
}

pub fn html_report(r: &Summary, e: &Extras) -> String {
    let (t, fmt) = (&e.t, &e.fmt);
    let mut pg = Page { parts: Vec::new(), nav: Vec::new() };
    let s = &r.stats;
    let missing_refs = lookup(&r.missing_refs);
    let unresolved_refs = lookup(&r.unresolved_refs);

    // overview
    let mut cards = vec![
        card(&d(s.files), &t.t("sum.files", &[]), ""),
        card(&fmt.bytes(r.bytes.total as f64), &strip_colon_tail(&t.t("sum.total", &[])), ""),
        card(&d(s.materials), &t.t("sum.materials", &[]), ""),
        card(&d(s.textures), &t.t("sum.textures", &[]), ""),
        card(&d(s.models), &t.t("sum.models", &[]), ""),
        card(&d(s.sounds), &t.t("sum.sounds", &[]), ""),
        card(&d(s.particles), &t.t("sum.particles", &[]), ""),
        card(&d(r.missing.len()), &t.t("rep.missing", &[]), if r.missing.is_empty() { "ok" } else { "bad" }),
    ];
    if !r.workshop_missing.is_empty() {
        cards.push(card(&d(r.workshop_missing.len()), &t.t("rep.wsFiles", &[]), "warn"));
    }
    if s.in_bsp > 0 {
        cards.push(card(&d(s.in_bsp), js_trim(&t.t("sum.inBsp", &[("n", "")])), ""));
    }
    if s.skin_pruned > 0 {
        cards.push(card(&d(s.skin_pruned), js_trim(&t.t("sum.skinPruned", &[("n", "")])), ""));
    }
    if let Some(c) = &r.bsp_compression {
        cards.push(card(&format!("{} → {}", fmt.bytes(c.before as f64), fmt.bytes(c.after as f64)), &strip_colon_tail(&t.t("sum.bspCompressed", &[])), "ok"));
    }
    if let Some(o) = e.opt_res {
        cards.push(card(&format!("-{}", fmt.bytes(o.saved as f64)), &t.t("rep.optimisation", &[]), "ok"));
    }
    let cats: Vec<(&str, u64)> = r.bytes.entries().into_iter().filter(|(c, _)| *c != "total").collect();
    let max = cats.iter().map(|(_, n)| *n as f64).fold(1.0, f64::max);
    let mut bars_src: Vec<(&str, u64)> = cats.iter().filter(|(_, n)| *n > 0).copied().collect();
    bars_src.sort_by_key(|c| std::cmp::Reverse(c.1));
    let bars: String = bars_src
        .iter()
        .map(|(c, n)| {
            let w = ((*n as f64 / max) * 100.0).max(0.5);
            format!("<div class=\"bar\"><span>{}</span><i style=\"width:{}%\"></i><em>{}</em></div>", esc(c), to_fixed1(w), esc(&fmt.bytes(*n as f64)))
        })
        .collect();
    pg.section("overview", &t.t("rep.overview", &[]), &format!("<div class=\"cards\">{}</div><h2>{}</h2><div class=\"box\">{bars}</div>", cards.concat(), esc(&t.t("rep.sizeByCategory", &[]))), None);

    if let Some(df) = r.diff.as_ref().filter(|df| !df.added.is_empty() || !df.removed.is_empty() || !df.changed.is_empty()) {
        let cap = |list: &[String]| {
            let shown = &list[..list.len().min(400)];
            let mut s = list_box(shown);
            if list.len() > 400 {
                let _ = write!(s, "<p class=\"hint\">+{}…</p>", list.len() - 400);
            }
            s
        };
        let body = format!(
            "<p class=\"hint\">{}</p>{}{}{}",
            esc(&diff_text(df, t, fmt)),
            details(&t.t("rep.added", &[]), df.added.len(), &cap(&df.added)),
            details(&t.t("rep.removed", &[]), df.removed.len(), &cap(&df.removed)),
            details(&t.t("rep.changed", &[]), df.changed.len(), &cap(&df.changed))
        );
        pg.section("diff", &t.t("rep.diff", &[]), &body, None);
    }

    let missing_body = if r.missing.is_empty() {
        format!("<p class=\"hint\">{}</p>", esc(&t.t("rep.nothing", &[])))
    } else {
        let rows: Vec<String> = r.missing.iter().map(|f| format!("<tr><td class=\"path\">{}</td><td>{}</td></tr>", esc(f), html_chain(missing_refs.get(f.as_str()), t))).collect();
        format!("<p class=\"hint\">{}</p>{}", esc(&t.t("rep.missingHint", &[])), table(t, "t-missing", &[&t.t("rep.file", &[]), &t.t("rep.usedBy", &[])], &rows, true))
    };
    pg.section("missing", &t.t("rep.missing", &[]), &missing_body, Some(r.missing.len()));

    let (item, files_word, size_h) = (t.t("rep.item", &[]), t.t("sum.filesWord", &[]), t.t("rep.size", &[]));
    let file_h = t.t("rep.file", &[]);
    let mut ws = String::new();
    let lists = [(t.t("rep.wsExcluded", &[]), &r.workshop.excluded), (t.t("rep.wsExtracted", &[]), &r.workshop.extracted), (t.t("rep.wsRequired", &[]), &r.workshop.required), (t.t("rep.wsDuplicates", &[]), &r.workshop.duplicates)];
    for (i, (title, l)) in lists.iter().filter(|(_, l)| !l.is_empty()).enumerate() {
        let _ = write!(ws, "<h3>{}</h3>{}", esc(title), table(t, &format!("t-ws{i}"), &[&item, &files_word, &size_h, "id"], &addon_rows(l, fmt), false));
    }
    if !r.workshop_missing.is_empty() {
        let providers: HashMap<&str, &str> = r.workshop_providers.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let rows: Vec<String> = r.workshop_missing.iter().map(|f| format!("<tr><td class=\"path\">{}</td><td>{}</td></tr>", esc(f), esc(providers.get(f.as_str()).unwrap_or(&"")))).collect();
        ws.push_str(&details(&t.t("rep.wsFiles", &[]), rows.len(), &table(t, "t-wsfiles", &[&file_h, &item], &rows, true)));
    }
    pg.section("workshop", &t.t("rep.workshop", &[]), &ws, None);

    if let Some(g) = e.gma_res {
        let rows: Vec<String> = g.archives.iter().map(|a| format!("<tr><td class=\"path\">{}</td><td class=\"num\" data-v=\"{2}\">{2}</td>{}</tr>", esc(&a.file.to_string_lossy()), size_cell(fmt, a.size), a.count)).collect();
        pg.section("archives", &t.t("rep.archives", &[]), &table(t, "t-gma", &[&file_h, &files_word, &size_h], &rows, false), None);
    }
    if let Some(o) = e.opt_res {
        let rows: Vec<String> = o.converted.iter().map(|c| format!("<tr><td class=\"path\">{}</td>{}{}<td>{}</td></tr>", esc(&c.rel), size_cell(fmt, c.before), size_cell(fmt, c.after), esc(&format!("{} → {}", c.from, c.to)))).collect();
        let skipped: Vec<String> = o.skipped.iter().map(|x| format!("{}  ({})", x.rel, x.reason)).collect();
        let body = format!(
            "<p class=\"hint\">{}</p>{}{}",
            esc(&format!("{} → {} (-{})", fmt.bytes(o.before as f64), fmt.bytes(o.after as f64), fmt.bytes(o.saved as f64))),
            table(t, "t-opt", &[&file_h, &size_h, "→", ""], &rows, true),
            details(&t.t("rep.optSkipped", &[]), skipped.len(), &list_box(&skipped))
        );
        pg.section("optimisation", &t.t("rep.optimisation", &[]), &body, Some(o.converted.len()));
    }
    let largest: Vec<String> = r.largest.iter().map(|f| format!("<tr><td class=\"path\">{}</td>{}</tr>", esc(&f.rel), size_cell(fmt, f.size))).collect();
    pg.section("largest", &t.t("rep.largest", &[]), &table(t, "t-largest", &[&file_h, &size_h], &largest, false), None);

    let mut messages = String::new();
    for w in &r.warnings {
        let _ = write!(messages, "<div class=\"note err\">{}</div>", esc(w));
    }
    for w in &r.workshop.errors {
        let _ = write!(messages, "<div class=\"note err\">workshop: {}</div>", esc(w));
    }
    for n in &r.notes {
        let _ = write!(messages, "<div class=\"note\">{}</div>", esc(n));
    }
    pg.section("notes", &format!("{} / {}", t.t("rep.warnings", &[]), t.t("rep.notes", &[])), &messages, Some(r.warnings.len() + r.notes.len()));

    let mut unresolved_rows = Vec::new();
    for (kind, names, label) in [("effect", &r.unresolved.effects, "sum.unresolved.effects"), ("soundscape", &r.unresolved.soundscapes, "sum.unresolved.soundscapes"), ("soundscript", &r.unresolved.soundscripts, "sum.unresolved.soundscripts")] {
        let label = t.t(label, &[]);
        for n in names {
            unresolved_rows.push(format!("<tr><td>{}</td><td class=\"path\">{}</td><td>{}</td></tr>", esc(&label), esc(n), html_chain(unresolved_refs.get(format!("{kind}:{n}").as_str()), t)));
        }
    }
    let used_by = t.t("rep.usedBy", &[]);
    let timings: Vec<String> = r.timings.iter().map(|(n, ms)| format!("{ms} ms  {n}")).collect();
    let big: Vec<String> = r.big_textures.iter().map(|f| format!("{}  {}", fmt.bytes(f.size as f64), f.rel)).collect();
    let more = [
        details(&drop_first_word(&t.t("sum.unresolved", &[("n", &d(unresolved_rows.len()))])), unresolved_rows.len(), &table(t, "t-unres", &["", &file_h, &used_by], &unresolved_rows, true)),
        details(&t.t("rep.incomplete", &[]), r.incomplete_models.len(), &list_box(&r.incomplete_models)),
        details(&t.t("rep.bigTextures", &[]), big.len(), &list_box(&big)),
        details(&t.t("rep.packed", &[]), r.packed.len(), &list_box(&r.packed)),
        details(&t.t("rep.notGma", &[]), r.not_gma_allowed.len(), &list_box(&r.not_gma_allowed)),
        details(&t.t("rep.stock", &[]), r.stock.len(), &list_box(&r.stock)),
        details(&t.t("rep.timings", &[]), timings.len(), &list_box(&timings)),
        details(&t.t("rep.searchPaths", &[]), r.search_paths.len(), &list_box(&r.search_paths)),
        details(&t.t("rep.vpks", &[]), r.vpk_files.len(), &list_box(&r.vpk_files)),
    ]
    .concat();
    pg.section("more", "…", &more, None);

    let folder_url = file_url(&r.output_dir).unwrap_or_default();
    let bsp_line = r.bsp.as_ref().map_or(String::new(), |b| format!("<p class=\"sub\">BSP: {} ({})</p>", esc(&b.file), esc(&bsp_detail(b, t))));
    let out_link = if !folder_url.is_empty() && !r.dry_run { format!("<a href=\"{}\">{}</a>", esc(&folder_url), esc(&r.output_dir)) } else { esc(&r.output_dir) };
    let dry = if r.dry_run { format!("<span class=\"tag\">{}</span>", esc(&t.t("rep.dry", &[]))) } else { String::new() };
    format!(
        "<!doctype html>\n<html lang=\"{}\"><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"{}\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n<title>{}</title><style>{CSS}</style></head>\n<body><main>\n<h1>{}{dry}</h1>\n<p class=\"sub\">{} · {}: {}</p>\n<p class=\"sub\">{}: {out_link}</p>{bsp_line}\n<nav>{}</nav>\n{}\n</main><script>{JS}</script></body></html>\n",
        esc(t.lang()),
        csp(),
        esc(&t.t("rep.title", &[("map", &r.mapname)])),
        esc(&r.mapname),
        esc(&t.t("rep.generated", &[("date", &now_string(t.lang())), ("version", e.version)])),
        esc(&t.t("rep.duration", &[])),
        esc(&fmt.duration(r.ms as f64)),
        esc(&t.t("rep.output", &[])),
        pg.nav.concat(),
        pg.parts.join("\n")
    )
}

/// Writes `<output>_report.txt` and `<output>_report.html`; returns their paths.
pub fn write_reports(r: &Summary, e: &Extras) -> Result<Reports, String> {
    let txt = PathBuf::from(format!("{}_report.txt", r.output_dir));
    let html = PathBuf::from(format!("{}_report.html", r.output_dir));
    // the folder of the output exists once something was copied: an analysis into a new folder still has a place for its reports
    if let Some(dir) = txt.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|x| format!("{}: {x}", dir.display()))?;
    }
    std::fs::write(&txt, text_report(r, e)).map_err(|x| format!("{}: {x}", txt.display()))?;
    std::fs::write(&html, html_report(r, e)).map_err(|x| format!("{}: {x}", html.display()))?;
    Ok(Reports { txt, html })
}

const CSS: &str = r####"
:root{--bg:#f6f7f9;--card:#fff;--text:#1d2330;--muted:#667085;--line:#e4e7ec;--accent:#2f9e63;--warn:#c4620c;--bad:#c2342d;--code:#eef1f5}
@media(prefers-color-scheme:dark){:root{--bg:#12151b;--card:#1b2029;--text:#e6e9ef;--muted:#98a2b3;--line:#2a313d;--accent:#48c78e;--warn:#f0a35e;--bad:#f0706a;--code:#232a35}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--text);font:14px/1.5 "Segoe UI",system-ui,sans-serif}
main{max-width:1180px;margin:0 auto;padding:24px 16px 64px}h1{margin:0 0 4px;font-size:24px}h2{margin:32px 0 10px;font-size:17px}
.sub{color:var(--muted);margin:0 0 4px;word-break:break-all}.sub a{color:var(--accent)}
nav{display:flex;flex-wrap:wrap;gap:6px;margin:16px 0 0}nav a{padding:4px 10px;border:1px solid var(--line);border-radius:999px;color:var(--text);text-decoration:none;background:var(--card);font-size:13px}
.cards{display:grid;grid-template-columns:repeat(auto-fill,minmax(150px,1fr));gap:10px;margin-top:18px}
.card{background:var(--card);border:1px solid var(--line);border-radius:10px;padding:12px 14px}.card b{display:block;font-size:20px}.card span{color:var(--muted);font-size:12px}
.card.bad b{color:var(--bad)}.card.warn b{color:var(--warn)}.card.ok b{color:var(--accent)}
.box{background:var(--card);border:1px solid var(--line);border-radius:10px;padding:12px 14px;overflow-x:auto}
.bar{display:grid;grid-template-columns:110px 1fr 90px;gap:10px;align-items:center;margin:5px 0}.bar i{display:block;height:10px;border-radius:5px;background:var(--accent);min-width:2px}.bar em{font-style:normal;color:var(--muted);text-align:right}
table{border-collapse:collapse;width:100%}th,td{text-align:left;padding:5px 8px;border-bottom:1px solid var(--line);vertical-align:top}th{font-size:12px;color:var(--muted);font-weight:600;white-space:nowrap}th[data-sort]{cursor:pointer}
td.num{white-space:nowrap;text-align:right;font-variant-numeric:tabular-nums}code,td.path{font-family:Consolas,ui-monospace,monospace;font-size:12.5px;word-break:break-all}
.chain{color:var(--muted)}.chain .ent{color:var(--text);font-weight:600}.chain .arrow{opacity:.6;padding:0 3px}
button.copy{font:inherit;font-size:12px;border:1px solid var(--line);background:var(--code);color:var(--text);border-radius:6px;padding:0 6px;cursor:pointer}
input.filter{width:100%;max-width:340px;margin:0 0 8px;padding:6px 10px;border:1px solid var(--line);border-radius:8px;background:var(--card);color:var(--text)}
details{margin:8px 0}summary{cursor:pointer;font-weight:600}ul{margin:6px 0;padding-left:20px}li{margin:3px 0}
.note{border-left:3px solid var(--warn);padding:4px 10px;margin:6px 0;background:var(--card)}.err{border-left-color:var(--bad)}.hint{color:var(--muted);margin:0 0 8px}.tag{display:inline-block;padding:1px 8px;border-radius:999px;background:var(--code);font-size:12px;margin-left:8px}
"####;

const JS: &str = r####"
document.querySelectorAll('input[data-filter]').forEach(function(inp){inp.addEventListener('input',function(){var q=inp.value.toLowerCase();document.querySelectorAll(inp.dataset.filter+' tbody tr').forEach(function(tr){tr.hidden=tr.textContent.toLowerCase().indexOf(q)<0;});});});
document.querySelectorAll('th[data-sort]').forEach(function(th){th.addEventListener('click',function(){var tb=th.closest('table').tBodies[0],i=th.cellIndex,dir=th.dataset.dir==='asc'?-1:1;th.dataset.dir=dir===1?'asc':'desc';Array.prototype.slice.call(tb.rows).sort(function(a,b){var x=a.cells[i].dataset.v||a.cells[i].textContent,y=b.cells[i].dataset.v||b.cells[i].textContent,nx=parseFloat(x),ny=parseFloat(y);return(!isNaN(nx)&&!isNaN(ny)&&a.cells[i].dataset.v!==undefined?nx-ny:x.localeCompare(y))*dir;}).forEach(function(r){tb.appendChild(r);});});});
document.querySelectorAll('button[data-copy]').forEach(function(b){b.addEventListener('click',function(){if(navigator.clipboard)navigator.clipboard.writeText(b.dataset.copy);b.textContent='✓ '+b.dataset.copy;});});
"####;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_matches_node_to_locale_string() {
        // Values taken from node 22: new Date(2026,0,5,3,4,5) and new Date(2026,11,25,0,4,5) / 13:04:05.
        assert_eq!(format_date("en", (2026, 1, 5, 3, 4, 5)), "1/5/2026, 3:04:05 AM");
        assert_eq!(format_date("en", (2026, 12, 25, 0, 4, 5)), "12/25/2026, 12:04:05 AM");
        assert_eq!(format_date("en", (2026, 12, 25, 13, 4, 5)), "12/25/2026, 1:04:05 PM");
        assert_eq!(format_date("en", (2026, 12, 25, 12, 0, 0)), "12/25/2026, 12:00:00 PM");
        assert_eq!(format_date("fr", (2026, 1, 5, 3, 4, 5)), "05/01/2026 03:04:05");
        assert_eq!(format_date("fr", (2026, 12, 25, 13, 4, 5)), "25/12/2026 13:04:05");
        let (y, mo, d, h, mi, s) = local_now();
        assert!(y >= 2024 && (1..=12).contains(&mo) && (1..=31).contains(&d) && h < 24 && mi < 60 && s < 62);
    }

    #[test]
    fn file_urls_like_path_to_file_url() {
        // Expected values come from node 22 `pathToFileURL(p).href`.
        assert_eq!(file_url("/").as_deref(), Some("file:///"));
        assert_eq!(file_url("/x/../y/./z/").as_deref(), Some("file:///y/z/"));
        assert_eq!(file_url("/x//y").as_deref(), Some("file:///x/y"));
        assert_eq!(file_url("/a b/#é").as_deref(), Some("file:///a%20b/%23%C3%A9"));
        assert_eq!(file_url("/a\\b^c{d}|e`f\"g<h>i?j%k[l]m~n;,=@$&+!()'").as_deref(), Some("file:///a%5Cb%5Ec%7Bd%7D%7Ce%60f%22g%3Ch%3Ei%3Fj%25k%5Bl%5Dm%7En;,=@$&+!()'"));
        assert_eq!(file_url("/a/b\u{1}\u{7f}").as_deref(), Some("file:///a/b%01%7F"));
        assert_eq!(file_url("C:\\a b\\c").as_deref(), Some("file:///C:/a%20b/c"));
        assert_eq!(file_url(""), None);
    }

    #[test]
    fn js_string_helpers() {
        assert_eq!(strip_colon_tail("Total :"), "Total");
        assert_eq!(strip_colon_tail("Total\u{a0}: \u{a0}"), "Total");
        assert_eq!(strip_colon_tail("No colon"), "No colon");
        assert_eq!(drop_first_word("3 effects not found"), "effects not found");
        assert_eq!(drop_first_word("word"), "word");
        assert_eq!(pad_start("é", 3), "  é");
        assert_eq!(pad_start("\u{1F600}", 3), " \u{1F600}"); // two UTF-16 units
        assert_eq!(pad_end("ab", 4), "ab  ");
        assert_eq!(pad_start("toolong", 3), "toolong");
        assert_eq!(esc("<a href=\"x\">&'</a>"), "&lt;a href=&quot;x&quot;&gt;&amp;&#39;&lt;/a&gt;");
    }

    #[test]
    fn bar_widths_round_ties_up_like_to_fixed() {
        assert_eq!(to_fixed1(12.25), "12.3"); // JS (12.25).toFixed(1); Rust {:.1} would say 12.2
        assert_eq!(to_fixed1(0.5), "0.5");
        assert_eq!(to_fixed1(100.0), "100.0");
        assert_eq!(to_fixed1(99.96), "100.0");
        assert_eq!(to_fixed1(33.349), "33.3");
    }

    #[test]
    fn base64_and_csp_hash() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foob"), "Zm9vYg==");
        assert!(csp().starts_with("default-src 'none'; script-src 'sha256-"));
    }
}
