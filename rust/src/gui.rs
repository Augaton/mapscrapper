//! The graphical interface: `mapscraper --gui` (and a double-click on the exe under Windows) starts a small web server on
//! 127.0.0.1, opens the page it serves (gui.html) in the browser, and runs the very code of the console on the clicks:
//! the job is `Cli::run_map`, its output goes to a buffer the page shows as a log.
//!
//! What keeps it closed to everything but that page: the server only listens on the loopback address; the API needs a token
//! that only the opened URL carries (after the `#`, so it is never sent anywhere); `Host` and `Origin` must be our own (a
//! web page of another site, or a rebound DNS name, cannot drive it); the page is embedded, no file is served from the disk;
//! the files the page can have opened are the ones of the last result, never a path it sends.
//! The process ends by itself when the page is gone (no request for `idle`), and never while a job runs.

use crate::cli::*;
use crate::cli_run::{ago, is_bsp, known_publish, valid_game, valid_map, Cli, Job, PublishInfo};
use crate::i18n::{LANGS, T};
use crate::publish::{self, VALID_TAGS};
use crate::scraper::Extract;
use crate::scraper_util::{basename, J};
use crate::steam;
use crate::ui::{self, Colors, Ui, UiOptions};
use serde_json::{json, Value};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PAGE: &str = include_str!("gui.html");
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// How long the page may stay silent before the program ends (a tab in the background polls about once a minute).
pub const IDLE: Duration = Duration::from_secs(180);
/// A request must be complete within this, however slowly it is sent.
const REQUEST_DEADLINE: Duration = Duration::from_secs(5);
/// Connections served at the same time; more are closed at once.
const MAX_CONNECTIONS: usize = 256;
const MAX_HEAD: usize = 16 * 1024;
const MAX_BODY: usize = 256 * 1024;
const LOG_MAX: usize = 256 * 1024;
const MAX_ENTRIES: usize = 2000;
/// What the folder browser shows above the drive letters, on Windows.
const DRIVES: &str = ":drives";

/// The texts of the page: keys of the message catalogs.
const LABELS: &[&str] = &[
    "ask.compressBsp", "ask.gma", "ask.incremental", "ask.materials", "ask.models", "ask.optimize", "ask.others", "ask.sounds", "cli.latest", "cli.outdated", "game.invalid", "gui.browse", "gui.busy", "gui.closed", "gui.done", "gui.extractNow", "gui.failed", "gui.folders", "gui.game", "gui.log", "gui.map",
    "gui.noMap", "gui.nothing", "gui.noToken", "gui.openFolder", "gui.openReport", "gui.options", "gui.out", "gui.quit", "gui.quitBusy", "gui.running", "gui.start", "gui.stat.files", "gui.stat.missing", "gui.stat.size", "gui.stat.warnings", "gui.summary", "gui.up", "map.choose", "menu.analyse", "menu.analyse.hint", "menu.extract",
    "menu.extract.hint", "menu.publish", "menu.publish.hint", "menu.title", "menu.update", "menu.update.hint", "pub.description", "pub.icon", "pub.tags", "pub.title",
];

// ---------- the console of Windows ----------

#[cfg(windows)]
mod console {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
        fn FreeConsole() -> i32;
    }

    /// The console is ours alone: we were started from Explorer (double-click, shortcut), not from a terminal.
    pub fn alone() -> bool {
        let mut ids = [0u32; 2];
        // SAFETY: the buffer is writable for the two entries announced
        unsafe { GetConsoleProcessList(ids.as_mut_ptr(), 2) == 1 }
    }

    /// Closes our console window; the program goes on without it.
    pub fn release() {
        // SAFETY: plain Win32 call, no argument
        unsafe {
            FreeConsole();
        }
    }
}

#[cfg(not(windows))]
mod console {
    pub fn alone() -> bool {
        false
    }
    pub fn release() {}
}

// ---------- state ----------

struct Outcome {
    json: Value,
    report: PathBuf,
    folder: PathBuf,
}

#[derive(Default)]
struct JobState {
    running: bool,
    log: Arc<Mutex<Vec<u8>>>,
    error: Option<String>,
    outcome: Option<Outcome>,
    /// The step the job is in, and how far it is (0 to 100) when it knows.
    phase: String,
    pct: Option<u32>,
}

struct Shared {
    token: String,
    host: String,
    config_file: PathBuf,
    lang: Mutex<&'static str>,
    /// The newest version published, once the check answered.
    latest: Mutex<Option<String>>,
    /// The game folder found at the start ("" when none).
    game: String,
    /// The map given on the command line.
    initial: String,
    idle: Duration,
    /// The code in the opened address: the first load of the page trades it for the token, once.
    boot: Mutex<Option<String>>,
    /// Connections being served.
    active: AtomicUsize,
    /// A request carrying the token has come: the page is open.
    touched: AtomicBool,
    seen: Mutex<Instant>,
    job: Mutex<JobState>,
    stop: AtomicBool,
}

/// The output of the console `Ui` of a job: the page shows it as it grows.
struct LogWriter(Arc<Mutex<Vec<u8>>>);

impl Write for LogWriter {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if let Ok(mut l) = self.0.lock() {
            l.extend_from_slice(b);
            if l.len() > LOG_MAX {
                let cut = l.len() - LOG_MAX;
                l.drain(..cut);
            }
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn random_token() -> String {
    // the standard hasher is seeded by the system: 128 bits no other program of the machine can guess
    let mut out = String::new();
    for _ in 0..2 {
        let mut h = RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

fn home() -> Option<PathBuf> {
    ["USERPROFILE", "HOME"].iter().find_map(|k| std::env::var_os(k).filter(|v| !v.is_empty())).map(PathBuf::from)
}

impl Shared {
    fn lang(&self) -> &'static str {
        self.lang.lock().map_or("en", |l| *l)
    }

    /// True once, for the code the program put in the address it opened.
    fn take_boot(&self, code: &str) -> bool {
        let Ok(mut boot) = self.boot.lock() else { return false };
        if boot.as_deref() == Some(code) {
            *boot = None;
            return true;
        }
        false
    }
}

fn lossy(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// The game folder: the one asked for, the one remembered, the one Steam knows.
fn find_game(cfg: &Obj, t: T, asked: Option<&str>) -> String {
    let ok = |p: &str| valid_game(t)(p).is_none();
    asked
        .filter(|p| ok(p))
        .map(str::to_string)
        .or_else(|| cfg.str("gamepath").filter(|p| ok(p)).map(str::to_string))
        .or_else(|| steam::detect_game_path_auto().map(|p| lossy(&p)))
        .map(|p| lossy(&resolve(&p)))
        .unwrap_or_default()
}

// ---------- HTTP ----------

struct Req {
    method: String,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Req {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

struct Resp {
    status: u16,
    ctype: &'static str,
    body: Vec<u8>,
    csp: Option<String>,
}

fn json_resp(status: u16, v: Value) -> Resp {
    Resp { status, ctype: "application/json; charset=utf-8", body: v.to_string().into_bytes(), csp: None }
}

fn error_resp(status: u16, msg: &str) -> Resp {
    json_resp(status, json!({ "error": msg }))
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// One request, or None when the peer sends something that is not one (or too much, or too slowly).
/// One read, within what is left of the request's deadline (a peer that sends a byte at a time does not keep a thread for ever).
fn read_within(s: &mut TcpStream, chunk: &mut [u8], deadline: Instant) -> Option<usize> {
    let left = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero())?;
    s.set_read_timeout(Some(left)).ok()?;
    s.read(chunk).ok().filter(|n| *n > 0)
}

fn read_request(s: &mut TcpStream) -> Option<Req> {
    let deadline = Instant::now() + REQUEST_DEADLINE;
    s.set_write_timeout(Some(REQUEST_DEADLINE)).ok()?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = find(&buf, b"\r\n\r\n") {
            break i;
        }
        if buf.len() > MAX_HEAD {
            return None;
        }
        let n = read_within(s, &mut chunk, deadline)?;
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_string();
    let target = first.next()?;
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let (path, query) = (path.to_string(), query.to_string());
    let headers: Vec<(String, String)> = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())).collect();
    let len = headers.iter().find(|(k, _)| k == "content-length").map_or(Some(0), |(_, v)| v.parse::<usize>().ok())?;
    if len > MAX_BODY {
        return None;
    }
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < len {
        let n = read_within(s, &mut chunk, deadline)?;
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(len);
    Some(Req { method, path, query, headers, body })
}

fn write_response(s: &mut TcpStream, r: &Resp) {
    let reason = match r.status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        _ => "Error",
    };
    let mut head = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n",
        r.status,
        r.ctype,
        r.body.len()
    );
    if let Some(csp) = &r.csp {
        head.push_str(&format!("Content-Security-Policy: {csp}\r\n"));
    }
    head.push_str("\r\n");
    let _ = s.write_all(head.as_bytes());
    let _ = s.write_all(&r.body);
    let _ = s.flush();
}

// ---------- routes ----------

fn handle(sh: &Arc<Shared>, req: &Req) -> Resp {
    if req.header("host") != Some(sh.host.as_str()) {
        return error_resp(403, "host");
    }
    if req.header("origin").is_some_and(|o| o != format!("http://{}", sh.host)) {
        return error_resp(403, "origin");
    }
    if req.method == "GET" && req.path == "/" {
        // the token goes into the page only for the code of the opened address, and only once
        let token = match req.query.strip_prefix("c=") {
            Some(code) if sh.take_boot(code) => sh.token.as_str(),
            _ => "",
        };
        let nonce = random_token();
        let csp = format!("default-src 'none'; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'");
        return Resp { status: 200, ctype: "text/html; charset=utf-8", body: PAGE.replace("__NONCE__", &nonce).replace("__TOKEN__", token).into_bytes(), csp: Some(csp) };
    }
    if !req.path.starts_with("/api/") {
        return error_resp(404, "not found");
    }
    if req.header("x-token") != Some(sh.token.as_str()) {
        return error_resp(403, "token");
    }
    if let Ok(mut seen) = sh.seen.lock() {
        *seen = Instant::now();
    }
    sh.touched.store(true, Ordering::SeqCst);
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/state") => state(sh),
        ("GET", "/api/job") => job_state(sh),
        ("POST", "/api/map") => map_info(sh, &req.json()),
        ("POST", "/api/ls") => list_dir(sh, &req.json()),
        ("POST", "/api/run") => start_job(sh, &req.json()),
        ("POST", "/api/open") => open_result(sh, &req.json()),
        ("POST", "/api/lang") => set_lang(sh, &req.json()),
        ("POST", "/api/quit") => {
            sh.stop.store(true, Ordering::SeqCst);
            json_resp(200, json!({}))
        }
        _ => error_resp(404, "not found"),
    }
}

fn config(sh: &Shared) -> Obj {
    read_config(&sh.config_file).0
}

/// The config to be saved over: an unreadable one is kept next to itself first, as the console does (the copy's path comes
/// back, "" when it could not be made).
fn config_to_save(sh: &Shared) -> (Obj, Option<String>) {
    let (cfg, broken) = read_config(&sh.config_file);
    (cfg, broken.then(|| keep_broken_config(&sh.config_file)))
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("").trim()
}

fn flag_of(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// Everything the page needs to draw itself.
fn state(sh: &Arc<Shared>) -> Resp {
    let cfg = config(sh);
    let t = T::new(sh.lang());
    let base = resolve_settings(&Args::default(), &cfg);
    let (px, valid) = (base.max_texture.to_string(), VALID_TAGS.join(", "));
    let cwd = lossy(&std::env::current_dir().unwrap_or_default());
    let texts: serde_json::Map<String, Value> = LABELS.iter().map(|k| (k.to_string(), json!(t.t(k, &[("px", &px), ("valid", &valid), ("dir", &cwd)])))).collect();
    let preset = |k: &str| {
        let p = apply_preset(&base, k);
        json!({ "dryRun": p.dry_run, "optimize": p.optimize_textures, "compressBsp": p.compress_bsp, "gma": p.gma, "incremental": p.incremental })
    };
    let recent: Vec<Value> = recent_maps(&cfg, 9)
        .iter()
        .map(|m| {
            let dir = resolve(&m.file).parent().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            json!({ "file": m.file, "name": basename(&m.file), "dir": dir, "ago": ago(m.mtime, &t) })
        })
        .collect();
    json_resp(
        200,
        json!({
            "version": VERSION,
            "lang": sh.lang(),
            "t": texts,
            "game": sh.game,
            "initial": sh.initial,
            "cwd": cwd,
            "tags": base.tags,
            "validTags": VALID_TAGS,
            "recent": recent,
            "presets": { "analyse": preset("analyse"), "extract": preset("extract"), "publish": preset("publish"), "update": preset("update") },
        }),
    )
}

fn job_state(sh: &Arc<Shared>) -> Resp {
    let Ok(job) = sh.job.lock() else { return error_resp(500, "state") };
    let log = job.log.lock().map(|l| String::from_utf8_lossy(&l).into_owned()).unwrap_or_default();
    let update = sh.latest.lock().ok().and_then(|l| l.clone()).filter(|v| is_newer(v, VERSION)).map(|v| json!({ "version": v, "url": format!("https://github.com/{REPO}/releases/latest") }));
    json_resp(200, json!({ "running": job.running, "phase": job.phase, "pct": job.pct, "log": log, "error": job.error, "outcome": job.outcome.as_ref().map(|o| &o.json), "update": update }))
}

/// Is this a map we can read, and what is remembered of its workshop details.
fn map_info(sh: &Arc<Shared>, body: &Value) -> Resp {
    let t = T::new(sh.lang());
    let path = str_of(body, "path");
    if let Some(e) = valid_map(t)(path) {
        return json_resp(200, json!({ "error": e }));
    }
    let known = known_publish(&config(sh), &map_key(path));
    let k = |f: &str| known.str(f).unwrap_or("").to_string();
    json_resp(200, json!({ "ok": true, "bsp": is_bsp(path), "key": map_key(path), "publish": { "title": k("title"), "description": k("description"), "icon": k("icon") } }))
}

/// The folders and maps of a folder, for the page's file browser.
fn list_dir(sh: &Arc<Shared>, body: &Value) -> Resp {
    let asked = str_of(body, "dir");
    let start = || {
        let cfg = config(sh);
        recent_maps(&cfg, 1).first().and_then(|m| resolve(&m.file).parent().map(Path::to_path_buf)).or_else(home).unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
    };
    if cfg!(windows) && asked == DRIVES {
        let drives: Vec<Value> = ('A'..='Z').map(|c| format!("{c}:\\")).filter(|d| Path::new(d).exists()).map(|d| json!({ "name": d, "path": d, "dir": true })).collect();
        return json_resp(200, json!({ "dir": "", "parent": null, "up": null, "entries": drives }));
    }
    let dir = if asked.is_empty() { start() } else { resolve(asked) };
    let mut entries: Vec<(bool, String, PathBuf)> = Vec::new();
    let mut failure = Value::Null;
    match std::fs::read_dir(&dir) {
        Ok(rd) => {
            for e in rd.filter_map(Result::ok).take(MAX_ENTRIES * 4) {
                let name = e.file_name().to_string_lossy().into_owned();
                let is_dir = std::fs::metadata(e.path()).is_ok_and(|m| m.is_dir());
                let is_map = !is_dir && [".vmf", ".bsp"].iter().any(|x| name.len() >= 4 && name.as_bytes()[name.len() - 4..].eq_ignore_ascii_case(x.as_bytes()));
                if (is_dir && !name.starts_with('.')) || is_map {
                    entries.push((is_dir, name, e.path()));
                }
            }
        }
        Err(e) => failure = json!(e.to_string()),
    }
    entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));
    entries.truncate(MAX_ENTRIES);
    let up = match dir.parent() {
        Some(p) => json!(lossy(p)),
        None if cfg!(windows) => json!(DRIVES),
        None => Value::Null,
    };
    let list: Vec<Value> = entries.iter().map(|(d, n, p)| json!({ "name": n, "path": lossy(p), "dir": d })).collect();
    json_resp(200, json!({ "dir": lossy(&dir), "up": up, "entries": list, "error": failure }))
}

/// The language of the page and of the messages, remembered in config.json like the console's `--lang`.
fn set_lang(sh: &Arc<Shared>, body: &Value) -> Resp {
    let Some(lang) = LANGS.iter().find(|l| **l == str_of(body, "lang")).copied() else { return error_resp(400, "lang") };
    let (mut cfg, _) = config_to_save(sh);
    cfg.set("lang", J::from(lang));
    save_config(&cfg, &sh.config_file);
    if let Ok(mut l) = sh.lang.lock() {
        *l = lang;
    }
    json_resp(200, json!({}))
}

/// What a run needs, checked before the thread starts so the page gets the reason right away.
struct Prepared {
    job: Job,
    game: String,
    key: String,
    publish: Option<PublishInfo>,
    warning: Option<String>,
}

fn prepare(sh: &Shared, body: &Value) -> Result<Prepared, String> {
    let t = T::new(sh.lang());
    let cfg = config(sh);
    let map = str_of(body, "map");
    if let Some(e) = valid_map(t)(map) {
        return Err(e);
    }
    let game = str_of(body, "game");
    if let Some(e) = valid_game(t)(game) {
        return Err(e);
    }
    let mut s = resolve_settings(&Args::default(), &cfg);
    s.dry_run = flag_of(body, "dryRun");
    s.optimize_textures = flag_of(body, "optimize");
    s.compress_bsp = flag_of(body, "compressBsp");
    s.gma = flag_of(body, "gma") && !s.dry_run;
    s.incremental = flag_of(body, "incremental");
    let extract = if s.dry_run {
        Extract { materials: true, models: true, sounds: true, others: true }
    } else {
        Extract { materials: flag_of(body, "materials"), models: flag_of(body, "models"), sounds: flag_of(body, "sounds"), others: flag_of(body, "others") }
    };
    if !(extract.materials || extract.models || extract.sounds || extract.others) {
        return Err(t.t("gui.nothing", &[]));
    }
    let key = map_key(map);
    // the workshop fields are on the page only for a .gma: what they hold otherwise (left from another map, say) is not used
    let publishing = s.gma && !s.dry_run;
    let given = |k: &str| Some(str_of(body, k)).filter(|v| !v.is_empty()).map(str::to_string);
    let given_pub = |k: &str| given(k).filter(|_| publishing);
    let typed_tags = if publishing { split_list(str_of(body, "tags")) } else { Vec::new() };
    if !typed_tags.is_empty() {
        s.tags = publish::clean_tags(&typed_tags);
    }
    let mut warning = None;
    let mut icon = String::new();
    if let Some(i) = given_pub("icon") {
        let file = resolve(&ui::unquote(&i));
        match check_icon(&file, &t) {
            Some(p) if p.fatal => return Err(p.msg),
            Some(p) => warning = Some(p.msg),
            None => {}
        }
        icon = lossy(&file);
    }
    let description = if publishing { str_of(body, "description").to_string() } else { String::new() };
    let publish = publishing.then(|| PublishInfo { title: given("title").unwrap_or_else(|| key.clone()), description: description.clone(), icon: icon.clone(), tags: s.tags.clone() });
    let (vmf, bsp) = if is_bsp(map) { (None, Some(map.to_string())) } else { (Some(map.to_string()), None) };
    let job = Job {
        vmf,
        bsp,
        out: given("out").map(|o| lossy(&resolve(&ui::unquote(&o)))),
        title: given_pub("title"),
        description: Some(description).filter(|d| !d.is_empty()),
        icon,
        gamepath: resolve(game),
        s,
        extract,
        confirm: false,
        quiet: false,
    };
    Ok(Prepared { job, game: game.to_string(), key, publish, warning })
}

fn start_job(sh: &Arc<Shared>, body: &Value) -> Resp {
    let t = T::new(sh.lang());
    let prep = match prepare(sh, body) {
        Ok(p) => p,
        Err(e) => return error_resp(400, &e),
    };
    let log = {
        let Ok(mut job) = sh.job.lock() else { return error_resp(500, "state") };
        if job.running {
            return error_resp(409, &t.t("gui.busy", &[]));
        }
        job.running = true;
        job.error = None;
        job.outcome = None;
        job.phase.clear();
        job.pct = None;
        if let Ok(mut l) = job.log.lock() {
            l.clear();
        }
        job.log.clone()
    };
    let shared = sh.clone();
    std::thread::spawn(move || {
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_job(&shared, &prep, &log)));
        let Ok(mut job) = shared.job.lock() else { return };
        match ran {
            Ok(Ok(outcome)) => job.outcome = outcome,
            Ok(Err(e)) => job.error = Some(e),
            Err(payload) => {
                let what = payload.downcast_ref::<&str>().map(|m| m.to_string()).or_else(|| payload.downcast_ref::<String>().cloned()).unwrap_or_default();
                job.error = Some(format!("internal error: {what}"));
            }
        }
        job.running = false;
    });
    json_resp(202, json!({}))
}

/// The job: what the console does for the same answers, with its output in the log.
fn run_job(sh: &Arc<Shared>, prep: &Prepared, log: &Arc<Mutex<Vec<u8>>>) -> Result<Option<Outcome>, String> {
    let ui = Ui::new(
        Box::new(std::io::empty()),
        Box::new(LogWriter(log.clone())),
        UiOptions { in_tty: false, out_tty: false, columns: Arc::new(|| Some(100)), colors: Colors { enabled: false } },
    );
    let (cfg, kept) = config_to_save(sh);
    let mut cli = Cli::new(ui, &[], sh.config_file.clone(), cfg, sh.lang());
    if let Some(copy) = kept {
        let t = T::new(sh.lang());
        let note = if copy.is_empty() { String::new() } else { format!(" {}", t.t("cli.configKept", &[("copy", &copy)])) };
        cli.ui.println(&format!("ℹ️  {}{note}", t.t("cli.configBroken", &[("file", &lossy(&sh.config_file))])));
    }
    let shared = sh.clone();
    cli.progress = Some(Arc::new(move |phase, pct| {
        if let Ok(mut job) = shared.job.lock() {
            if let Some(p) = phase {
                job.phase = p.to_string();
                job.pct = None;
            }
            if pct.is_some() {
                job.pct = pct;
            }
        }
    }));
    if let Some(w) = &prep.warning {
        cli.ui.println(&format!("ℹ️  {w}"));
    }
    cli.cfg.set("gamepath", J::from(prep.game.as_str()));
    remember_map(&mut cli.cfg, prep.job.vmf.as_deref().or(prep.job.bsp.as_deref()).unwrap_or(""));
    match &prep.publish {
        Some(info) => cli.store_publish_info(&prep.key, info),
        None => cli.save(),
    }
    let Some(result) = cli.run_map(&prep.job)? else { return Ok(None) };
    let r = &result.sum;
    Ok(Some(Outcome {
        json: json!({ "mapname": r.mapname, "output": r.output_dir, "dryRun": prep.job.s.dry_run, "missing": r.missing.len(), "warnings": r.warnings.len(), "files": r.stats.files, "size": cli.fmt.bytes(r.bytes.total as f64) }),
        report: result.reports.html,
        folder: PathBuf::from(&r.output_dir),
    }))
}

/// Opens the report or the output folder of the last result with the system's default program.
fn open_result(sh: &Arc<Shared>, body: &Value) -> Resp {
    let Ok(job) = sh.job.lock() else { return error_resp(500, "state") };
    let Some(o) = &job.outcome else { return error_resp(404, "no result") };
    let target = match str_of(body, "what") {
        "report" => &o.report,
        "folder" if o.folder.exists() => &o.folder,
        _ => return error_resp(404, "nothing to open"),
    };
    json_resp(200, json!({ "ok": ui::open_path(&lossy(target)) }))
}

// ---------- server ----------

pub struct Gui {
    listener: TcpListener,
    shared: Arc<Shared>,
}

impl Gui {
    /// Listens on a free port of 127.0.0.1. `game` is the folder given on the command line, `initial` the map.
    pub fn bind(config_file: PathBuf, lang: &'static str, game: Option<&str>, initial: &str, idle: Duration) -> std::io::Result<Gui> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let host = format!("127.0.0.1:{}", listener.local_addr()?.port());
        let found = find_game(&read_config(&config_file).0, T::new(lang), game);
        let shared = Shared {
            token: random_token(),
            host,
            config_file,
            lang: Mutex::new(lang),
            latest: Mutex::new(None),
            game: found,
            initial: initial.to_string(),
            idle,
            boot: Mutex::new(Some(random_token())),
            active: AtomicUsize::new(0),
            touched: AtomicBool::new(false),
            seen: Mutex::new(Instant::now()),
            job: Mutex::new(JobState::default()),
            stop: AtomicBool::new(false),
        };
        Ok(Gui { listener, shared: Arc::new(shared) })
    }

    /// Remembers the newest published version (the page shows a notice when it is newer than this one).
    pub fn announce(&self, latest: Option<String>) {
        if let Ok(mut l) = self.shared.latest.lock() {
            *l = latest;
        }
    }

    /// The same single request as the console's update check, in the background.
    pub fn check_updates(&self) {
        let sh = self.shared.clone();
        std::thread::spawn(move || {
            if let Some(v) = check_version() {
                if let Ok(mut l) = sh.latest.lock() {
                    *l = Some(v);
                }
            }
        });
    }

    /// The address to open: it carries a code that the first load of the page trades for the token, once, so what a process
    /// list shows of it is worth nothing afterwards.
    pub fn url(&self) -> String {
        let code = self.shared.boot.lock().ok().and_then(|b| b.clone()).unwrap_or_default();
        format!("http://{}/?c={code}", self.shared.host)
    }

    pub fn host(&self) -> &str {
        &self.shared.host
    }

    pub fn token(&self) -> &str {
        &self.shared.token
    }

    /// Serves until the page asks to quit, or has been silent for `idle` with no job running.
    pub fn serve(self) {
        self.serve_with(|| {});
    }

    /// Same, and `on_open` runs once, when the page has made its first request.
    pub fn serve_with(self, on_open: impl FnOnce()) {
        let sh = self.shared;
        let mut on_open = Some(on_open);
        if self.listener.set_nonblocking(true).is_err() {
            return;
        }
        while !sh.stop.load(Ordering::SeqCst) {
            if sh.touched.load(Ordering::SeqCst) {
                if let Some(f) = on_open.take() {
                    f();
                }
            }
            match self.listener.accept() {
                Ok((mut stream, _)) => {
                    if sh.active.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                        sh.active.fetch_sub(1, Ordering::SeqCst);
                        continue; // dropped: closed at once
                    }
                    let sh = sh.clone();
                    std::thread::spawn(move || {
                        let _ = stream.set_nonblocking(false);
                        if let Some(req) = read_request(&mut stream) {
                            write_response(&mut stream, &handle(&sh, &req));
                        }
                        sh.active.fetch_sub(1, Ordering::SeqCst);
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    let silent = sh.seen.lock().map_or(Duration::ZERO, |s| s.elapsed());
                    if silent > sh.idle && !sh.job.lock().is_ok_and(|j| j.running) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }
}

/// Whether the program should open the interface instead of the console menu: asked with `--gui` alone (a language, a game
/// folder and a map are accepted next to it), or started by a double-click (Windows, no argument, a console that is ours alone).
/// Anything else that was typed, a mistake included, goes to the console, which answers it.
pub fn wanted(args: &Args, argv_empty: bool) -> bool {
    let asked = args.flag("gui") && args.flags.len() == 1 && args.opts.keys().all(|k| ["vmf", "bsp", "lang", "game"].contains(&k.as_str()));
    (asked || (argv_empty && console::alone())) && args.errors.is_empty() && args.no_value.is_empty() && args.two_maps.is_empty()
}

/// `mapscraper --gui`: returns the exit code.
pub fn run(args: &Args, config_file: PathBuf, lang: &'static str) -> i32 {
    let t = T::new(lang);
    let alone = console::alone();
    let initial = args.opt("vmf").or_else(|| args.opt("bsp")).map(|m| lossy(&resolve(m))).unwrap_or_default();
    let gui = match Gui::bind(config_file, lang, args.opt("game"), &initial, IDLE) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("❌ {e}");
            return 1;
        }
    };
    if alone {
        // started from Explorer: the results go to a folder of the user, not next to the program
        if let Some(dir) = home().map(|h| h.join("MapScraper")) {
            if std::fs::create_dir_all(&dir).is_ok() {
                let _ = std::env::set_current_dir(dir);
            }
        }
    }
    if resolve_settings(args, &read_config(&gui.shared.config_file).0).check_updates {
        gui.check_updates();
    }
    ui::open_path(&gui.url());
    eprintln!("{}", t.t("gui.url", &[("url", &gui.url())]));
    if alone {
        // started from Explorer: the console window goes away once the page is open, not before (if the browser cannot
        // be started, the window stays with the address in it)
        gui.serve_with(console::release);
    } else {
        gui.serve();
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use regex::Regex;

    fn all(re: &str, text: &str) -> Vec<String> {
        Regex::new(re).unwrap().captures_iter(text).map(|c| c[1].to_string()).collect()
    }

    #[test]
    fn every_text_of_the_page_is_in_both_catalogs() {
        let used = all(r#"data-t="([^"]+)""#, PAGE);
        assert!(!used.is_empty());
        for key in used.iter().map(String::as_str).chain(LABELS.iter().copied()) {
            assert!(LABELS.contains(&key), "{key} is used by the page but not sent to it");
            for lang in ["en", "fr"] {
                assert_ne!(T::new(lang).t(key, &[]), key, "{key} has no text in {lang}");
            }
        }
    }

    #[test]
    fn every_element_the_script_looks_for_is_in_the_page() {
        let ids = all(r#"\bid="([^"]+)""#, PAGE);
        let script = &PAGE[PAGE.find("<script").unwrap()..];
        for id in all(r#"\$\('([^']+)'\)"#, script) {
            assert!(ids.contains(&id), "the script uses #{id}");
        }
        for k in ["materials", "models", "sounds", "others", "optimize", "compressBsp", "gma", "incremental"] {
            assert!(ids.contains(&format!("c-{k}")), "checkbox c-{k}");
        }
        for k in ["title", "description", "tags", "icon"] {
            assert!(ids.contains(&format!("p-{k}")), "field p-{k}");
        }
        assert!(!PAGE.contains(" style=") && !PAGE.contains(" onclick="), "a CSP with nonces refuses inline attributes");
    }

    #[test]
    fn the_interface_opens_for_gui_alone_and_anything_else_goes_to_the_console() {
        let args = |l: &[&str]| parse_args(&l.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        for ok in [&["--gui"][..], &["--gui", "--lang", "fr"], &["--gui", "--game", "g"], &["--gui", "map.vmf"], &["--lang=fr", "--gui", "--bsp", "m.bsp"]] {
            assert!(wanted(&args(ok), false), "{ok:?}");
        }
        for not in [&["--gui", "--help"][..], &["--gui", "-h"], &["--gui", "--game"], &["--gui", "a.vmf", "b.vmf"], &["--gui", "--install-context-menu"], &["--gui", "--dry-run"], &["--gui", "--out", "x"], &["--gui", "--typo"], &["--dry-run"], &[]] {
            assert!(!wanted(&args(not), false), "{not:?}");
        }
        assert!(!wanted(&args(&[]), true), "no argument is the console, except on a double-click under Windows");
    }

    #[test]
    fn the_token_and_the_nonce_are_not_guessable_and_differ() {
        let (a, b) = (random_token(), random_token());
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
    }
}
