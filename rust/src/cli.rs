//! The pure half of the command line (main.js): argument parsing, settings, config file, recent maps. Nothing here
//! prints or asks anything, so all of it is tested directly (rust/tests/cli.rs).
use crate::i18n::{T, LANGS};
use crate::paths;
use crate::publish::{clean_tags, read_jpeg_size};
use crate::scraper::resolve_path;
use crate::scraper_util::{basename, extname, J};
use crate::ui::{js_parse_int, js_trim};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

/// Where the releases come from: the update check and its link.
pub const REPO: &str = "Augaton/mapscrapper";
pub const LATEST_URL: &str = "https://raw.githubusercontent.com/Augaton/mapscrapper/main/package.json";
pub const GIB: u64 = 1_073_741_824;
/// "Current limit is around 4GB": Garry's Mod wiki, Steam Workshop Rules (it was 2 GB in 2020).
pub const WORKSHOP_LIMIT: u64 = 4 * GIB;
/// A workshop item that already provides less than this is not worth a suggestion.
pub const DUPLICATE_MIN: u64 = 20 * 1_048_576;

/// Settings that can be preset in config.json ("defaults") and overridden on the command line: (setting, flag).
pub const FLAG_OF: [(&str, &str); 10] = [
    ("optimizeTextures", "optimize-textures"),
    ("keepNormals", "keep-normals"),
    ("incremental", "incremental"),
    ("allSkins", "all-skins"),
    ("compressBsp", "compress-bsp"),
    ("workshop", "workshop"),
    ("fromWorkshop", "from-workshop"),
    ("gma", "gma"),
    ("openReport", "open"),
    ("checkUpdates", "check-updates"),
];
const VALUE_OPTS: [&str; 16] = ["game", "vmf", "bsp", "out", "max-texture", "optimize", "gma-from", "threads", "exclude-workshop", "split-mb", "title", "description", "icon", "json", "tags", "lang"];
/// Every other --flag is refused: a typo (--dryrun, --optimise-textures) must never run a different job than asked.
const BOOL_FLAGS: [&str; 16] = [
    "help", "h", "all", "materials", "models", "sounds", "publish", "dry-run", "watch", "strict", "yes", "no-wait", "save-defaults", "install-context-menu", "uninstall-context-menu", "gui",
];
pub const PRESETS: [&str; 6] = ["analyse", "extract", "publish", "update", "watch", "custom"];

fn is_bool_flag(name: &str) -> bool {
    BOOL_FLAGS.contains(&name) || FLAG_OF.iter().any(|(_, f)| name == *f || name.strip_prefix("no-") == Some(f))
}

fn ends_with_ci(s: &str, ext: &str) -> bool {
    s.len() >= ext.len() && s.as_bytes()[s.len() - ext.len()..].eq_ignore_ascii_case(ext.as_bytes())
}

// ---------- args ----------

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Args {
    pub flags: HashSet<String>,
    pub opts: BTreeMap<String, String>,
    /// Unknown tokens / flags.
    pub errors: Vec<String>,
    /// Value options given without a value.
    pub no_value: Vec<String>,
    /// A second .vmf (or .bsp) after one was already given, by --vmf / --bsp or dropped on the exe.
    pub two_maps: Vec<String>,
}

impl Args {
    pub fn flag(&self, name: &str) -> bool {
        self.flags.contains(name)
    }
    /// The option's value when it is non-empty (a JS truthy test: `--out=` counts as not given).
    pub fn opt(&self, name: &str) -> Option<&str> {
        self.opts.get(name).map(String::as_str).filter(|v| !v.is_empty())
    }
}

/// Accepts "--opt value" and "--opt=value".
pub fn parse_args(argv: &[String]) -> Args {
    let mut a = Args::default();
    let mut i = 0;
    while i < argv.len() {
        let tok = &argv[i];
        if let Some(rest) = tok.strip_prefix("--") {
            let eq = tok.find('=').filter(|e| *e > 0);
            let name = match eq {
                Some(e) => &tok[2..e],
                None => rest,
            };
            if VALUE_OPTS.contains(&name) {
                let value = match eq {
                    Some(e) => Some(&tok[e + 1..]),
                    None => argv.get(i + 1).map(String::as_str),
                };
                match value {
                    Some(v) if !(eq.is_none() && v.starts_with("--")) => {
                        if (name == "vmf" || name == "bsp") && a.opts.contains_key(name) {
                            a.two_maps.push(format!("{}  /  {}", a.opts[name], v)); // never keep one silently
                        } else {
                            a.opts.insert(name.to_string(), v.to_string());
                        }
                        if eq.is_none() {
                            i += 1;
                        }
                    }
                    _ => a.no_value.push(format!("--{name}")),
                }
            } else if eq.is_none() && is_bool_flag(name) {
                a.flags.insert(name.to_string());
            } else {
                a.errors.push(tok.clone());
            }
        } else if ends_with_ci(tok, ".vmf") || ends_with_ci(tok, ".bsp") {
            // drag & drop
            let name = if ends_with_ci(tok, ".vmf") { "vmf" } else { "bsp" };
            if a.opts.contains_key(name) {
                a.two_maps.push(format!("{}  /  {}", a.opts[name], tok));
            } else {
                a.opts.insert(name.to_string(), tok.clone());
            }
        } else {
            a.errors.push(tok.clone());
        }
        i += 1;
    }
    a
}

// ---------- JSON objects that keep their key order ----------

/// A JSON object whose keys stay where they were: config.json is hand-editable and keys we do not know must survive.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Obj(pub Vec<(String, J)>);

impl Obj {
    pub fn get(&self, key: &str) -> Option<&J> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    /// Like `obj[key] = value`: an existing key keeps its place.
    pub fn set(&mut self, key: &str, value: J) {
        match self.0.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = value,
            None => self.0.push((key.to_string(), value)),
        }
    }
    pub fn str(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(J::as_str)
    }
    pub fn to_j(&self) -> J {
        J::Obj(self.0.clone())
    }
    fn from_j(j: Option<&J>) -> Obj {
        match j {
            Some(J::Obj(o)) => Obj(o.clone()),
            _ => Obj::default(),
        }
    }
}

/// JS truthiness of a JSON value.
pub fn truthy(v: Option<&J>) -> bool {
    match v {
        None | Some(J::Null) => false,
        Some(J::Bool(b)) => *b,
        Some(J::Int(n)) => *n != 0,
        Some(J::Num(n)) => *n != 0.0 && !n.is_nan(),
        Some(J::Str(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

fn whole(v: Option<&J>) -> Option<u64> {
    match v {
        Some(J::Int(n)) if *n >= 0 => Some(*n as u64),
        Some(J::Num(n)) if n.is_finite() && *n >= 0.0 => Some(*n as u64),
        _ => None,
    }
}

fn strings(v: Option<&J>) -> Vec<String> {
    match v {
        Some(J::Arr(a)) => a
            .iter()
            .filter_map(|x| match x {
                J::Str(s) => Some(s.clone()),
                J::Int(n) => Some(n.to_string()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// `{...DEFAULTS}` as the JSON the config file holds.
pub fn defaults_obj() -> Obj {
    let f = |b: bool| J::Bool(b);
    Obj(vec![
        ("optimizeTextures".into(), f(false)),
        ("maxTexture".into(), J::Int(2048)),
        ("keepNormals".into(), f(false)),
        ("threads".into(), J::Int(0)),
        ("incremental".into(), f(false)),
        ("allSkins".into(), f(false)),
        ("compressBsp".into(), f(false)),
        ("workshop".into(), f(true)),
        ("fromWorkshop".into(), f(false)),
        ("excludeWorkshop".into(), J::Arr(vec![])),
        ("gma".into(), f(false)),
        ("splitMb".into(), J::Int(0)),
        ("tags".into(), J::Arr(vec![J::from("roleplay")])),
        ("openReport".into(), f(true)),
        ("checkUpdates".into(), f(true)),
    ])
}

/// `{...DEFAULTS, ...(cfg.defaults || {})}`: the saved defaults on top of the built-in ones, unknown keys kept.
pub fn merged_defaults(cfg: &Obj) -> Obj {
    let mut d = defaults_obj();
    for (k, v) in Obj::from_j(cfg.get("defaults")).0 {
        d.set(&k, v);
    }
    d
}

// ---------- settings ----------

/// Effective settings of a run.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub optimize_textures: bool,
    pub max_texture: u64,
    pub keep_normals: bool,
    pub threads: u64,
    pub incremental: bool,
    pub all_skins: bool,
    pub compress_bsp: bool,
    pub workshop: bool,
    pub from_workshop: bool,
    pub exclude_workshop: Vec<String>,
    pub gma: bool,
    pub split_mb: u64,
    pub tags: Vec<String>,
    pub open_report: bool,
    pub check_updates: bool,
    pub dry_run: bool,
    pub watch: bool,
}

impl Settings {
    /// From the merged defaults. A hand-edited value of the wrong type falls back to the built-in default.
    fn from_obj(d: &Obj) -> Settings {
        let b = |k: &str| truthy(d.get(k));
        let n = |k: &str, def: u64| whole(d.get(k)).unwrap_or(def);
        Settings {
            optimize_textures: b("optimizeTextures"),
            max_texture: n("maxTexture", 2048),
            keep_normals: b("keepNormals"),
            threads: n("threads", 0),
            incremental: b("incremental"),
            all_skins: b("allSkins"),
            compress_bsp: b("compressBsp"),
            workshop: b("workshop"),
            from_workshop: b("fromWorkshop"),
            exclude_workshop: strings(d.get("excludeWorkshop")),
            gma: b("gma"),
            split_mb: n("splitMb", 0),
            tags: Vec::new(),
            open_report: b("openReport"),
            check_updates: b("checkUpdates"),
            dry_run: false,
            watch: false,
        }
    }

    fn flag_mut(&mut self, key: &str) -> &mut bool {
        match key {
            "optimizeTextures" => &mut self.optimize_textures,
            "keepNormals" => &mut self.keep_normals,
            "incremental" => &mut self.incremental,
            "allSkins" => &mut self.all_skins,
            "compressBsp" => &mut self.compress_bsp,
            "workshop" => &mut self.workshop,
            "fromWorkshop" => &mut self.from_workshop,
            "gma" => &mut self.gma,
            "openReport" => &mut self.open_report,
            _ => &mut self.check_updates,
        }
    }

    /// What --save-defaults writes: the DEFAULTS keys only, in their order.
    pub fn to_defaults(&self) -> Obj {
        let f = J::Bool;
        let strs = |l: &[String]| J::Arr(l.iter().map(|s| J::from(s.as_str())).collect());
        Obj(vec![
            ("optimizeTextures".into(), f(self.optimize_textures)),
            ("maxTexture".into(), J::from(self.max_texture)),
            ("keepNormals".into(), f(self.keep_normals)),
            ("threads".into(), J::from(self.threads)),
            ("incremental".into(), f(self.incremental)),
            ("allSkins".into(), f(self.all_skins)),
            ("compressBsp".into(), f(self.compress_bsp)),
            ("workshop".into(), f(self.workshop)),
            ("fromWorkshop".into(), f(self.from_workshop)),
            ("excludeWorkshop".into(), strs(&self.exclude_workshop)),
            ("gma".into(), f(self.gma)),
            ("splitMb".into(), J::from(self.split_mb)),
            ("tags".into(), strs(&self.tags)),
            ("openReport".into(), f(self.open_report)),
            ("checkUpdates".into(), f(self.check_updates)),
        ])
    }
}

/// Splits a list typed by a human: commas, semicolons and spaces, empty pieces dropped.
pub fn split_list(s: &str) -> Vec<String> {
    s.split([',', ';', ' ']).filter(|x| !x.is_empty()).map(str::to_string).collect()
}

/// `parseInt(v, 10)` kept only when it is a whole number >= 0.
pub fn whole_int(v: &str, default: u64) -> u64 {
    js_parse_int(v).filter(|n| *n >= 0).map_or(default, |n| n as u64)
}

/// Effective settings: defaults < config.json < command line.
pub fn resolve_settings(args: &Args, cfg: &Obj) -> Settings {
    let d = merged_defaults(cfg);
    let mut s = Settings::from_obj(&d);
    let mut tags = strings(d.get("tags"));
    for (key, flag) in FLAG_OF {
        if args.flag(flag) {
            *s.flag_mut(key) = true;
        }
        if args.flag(&format!("no-{flag}")) {
            *s.flag_mut(key) = false;
        }
    }
    if let Some(v) = args.opts.get("max-texture") {
        s.max_texture = whole_int(v, s.max_texture);
    }
    if let Some(v) = args.opts.get("threads") {
        s.threads = whole_int(v, s.threads);
    }
    if let Some(v) = args.opts.get("split-mb") {
        s.split_mb = whole_int(v, s.split_mb);
    }
    if let Some(v) = args.opts.get("exclude-workshop") {
        s.exclude_workshop = split_list(v);
    }
    if let Some(v) = args.opts.get("tags") {
        tags = split_list(v);
    }
    s.tags = clean_tags(&tags);
    s
}

/// Options a start-menu entry switches on, on top of the saved defaults.
pub fn apply_preset(s: &Settings, preset: &str) -> Settings {
    let mut out = Settings { dry_run: false, watch: false, ..s.clone() };
    if preset == "analyse" {
        out.dry_run = true;
    }
    if preset == "publish" {
        out.optimize_textures = true;
        out.compress_bsp = true;
        out.gma = true;
    }
    if preset == "update" || preset == "watch" {
        out.incremental = true;
    }
    if preset == "watch" {
        out.watch = true;
        out.gma = false;
        out.compress_bsp = false; // a minute more after every compile, for a map that is not published yet
    }
    out
}

pub fn pick_lang(args: &Args, cfg: &Obj) -> &'static str {
    let wanted = args.opt("lang").map(str::to_string).or_else(|| cfg.str("lang").filter(|l| !l.is_empty()).map(str::to_string)).unwrap_or_default().to_lowercase();
    LANGS.iter().find(|l| **l == wanted).copied().unwrap_or_else(crate::i18n::detect_lang)
}

/// Should we show the start menu? Only for a human: a terminal, and nothing but (at most) a dropped file.
pub fn wants_menu(args: &Args, is_tty: bool) -> bool {
    is_tty && args.flags.is_empty() && args.opts.keys().all(|k| ["vmf", "bsp", "lang", "game"].contains(&k.as_str()))
}

// ---------- config ----------

pub fn config_path() -> PathBuf {
    match std::env::var_os("MAPSCRAPER_CONFIG").filter(|v| !v.is_empty()) {
        Some(p) => PathBuf::from(p),
        None => paths::config_file(),
    }
}

/// `broken`: the file exists but is not a JSON object. It is hand-editable, and the program rewrites it at every start,
/// so a typo must not silently wipe the language, the recent maps and the publication details.
pub fn read_config(file: &Path) -> (Obj, bool) {
    let Ok(bytes) = std::fs::read(file) else { return (Obj::default(), false) }; // no file yet
    let text = String::from_utf8_lossy(&bytes);
    if js_trim(&text).is_empty() {
        return (Obj::default(), false);
    }
    match J::parse(&text) {
        Some(J::Obj(o)) => (Obj(o), false),
        _ => (Obj::default(), true),
    }
}

/// Keeps the unreadable config next to itself before the defaults overwrite it. The copy's path, or "" when it could not be made.
pub fn keep_broken_config(file: &Path) -> String {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let mut copy = file.as_os_str().to_owned();
    copy.push(format!(".broken-{ms}"));
    let copy = PathBuf::from(copy);
    if std::fs::copy(file, &copy).is_ok() { copy.to_string_lossy().into_owned() } else { String::new() }
}

pub fn save_config(cfg: &Obj, file: &Path) {
    let _ = (|| -> std::io::Result<()> {
        if let Some(dir) = file.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        let mut tmp = file.as_os_str().to_owned();
        tmp.push(".tmp");
        std::fs::write(&tmp, cfg.to_j().pretty())?; // atomic: never a half-written config
        std::fs::rename(&tmp, file)
    })();
}

// ---------- recent maps ----------

pub fn resolve(p: &str) -> PathBuf {
    resolve_path(Path::new(p))
}

fn lossy(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Lower-cased name without extension: a .bsp and the .vmf it was compiled from share it.
pub fn map_key(file: &str) -> String {
    let b = basename(file);
    b[..b.len() - extname(b).len()].to_lowercase()
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecentMap {
    pub file: String,
    /// Milliseconds since the epoch.
    pub mtime: f64,
}

fn mtime_ms(m: &std::fs::Metadata) -> f64 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

/// Files of `dir` with this extension and their mtime, in the order readdir gives them (sorted by name, like libuv).
fn files_with_ext(dir: &Path, ext: &str) -> Vec<(PathBuf, f64)> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut names: Vec<std::ffi::OsString> = rd.filter_map(|e| e.ok()).map(|e| e.file_name()).collect();
    names.sort_by(|a, b| a.as_encoded_bytes().cmp(b.as_encoded_bytes()));
    names
        .into_iter()
        .filter(|n| ends_with_ci(&n.to_string_lossy(), ext))
        .filter_map(|n| {
            let p = dir.join(n);
            std::fs::metadata(&p).ok().filter(|m| m.is_file()).map(|m| (p, mtime_ms(&m)))
        })
        .collect()
}

/// Most recently used maps first, then the newest VMFs of the folders they live in, then (what room is left, 5 at most) the
/// newest compiled maps of the game folder: a map that only exists as a .bsp has no VMF to be listed.
pub fn recent_maps(cfg: &Obj, limit: usize) -> Vec<RecentMap> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<RecentMap> = Vec::new();
    let mut push = |file: &Path, out: &mut Vec<RecentMap>| {
        let abs = resolve_path(file);
        let key = lossy(&abs).to_lowercase();
        if seen.contains(&key) {
            return;
        }
        let Some(m) = std::fs::metadata(file).ok().filter(|m| m.is_file()) else { return };
        seen.insert(key);
        out.push(RecentMap { file: lossy(&abs), mtime: mtime_ms(&m) });
    };
    let recent = strings(cfg.get("recent"));
    for f in &recent {
        push(Path::new(f), &mut out);
    }
    let mut dirs: Vec<PathBuf> = Vec::new();
    for f in &recent {
        let d = resolve(f).parent().map(Path::to_path_buf).unwrap_or_default();
        if !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    let mut siblings: Vec<(PathBuf, f64)> = dirs.iter().flat_map(|d| files_with_ext(d, ".vmf")).collect();
    siblings.sort_by(|a, b| b.1.total_cmp(&a.1)); // stable, like Array.prototype.sort
    for (file, _) in &siblings {
        if out.len() >= limit {
            break;
        }
        push(file, &mut out);
    }
    if let Some(game) = cfg.str("gamepath").filter(|g| !g.is_empty()) {
        if out.len() < limit {
            let listed: HashSet<String> = out.iter().map(|m| map_key(&m.file)).collect(); // a .bsp whose .vmf is listed is picked up through the VMF
            let mut bsps: Vec<(PathBuf, f64)> = files_with_ext(&resolve(game).join("maps"), ".bsp").into_iter().filter(|(p, _)| !listed.contains(&map_key(&lossy(p)))).collect();
            bsps.sort_by(|a, b| b.1.total_cmp(&a.1));
            for (file, _) in bsps.iter().take(5) {
                if out.len() >= limit {
                    break;
                }
                push(file, &mut out);
            }
        }
    }
    out.truncate(limit);
    out
}

pub fn remember_map(cfg: &mut Obj, file: &str) {
    let abs = lossy(&resolve(file));
    let key = abs.to_lowercase();
    let mut list = vec![abs];
    list.extend(strings(cfg.get("recent")).into_iter().filter(|f| lossy(&resolve(f)).to_lowercase() != key));
    list.truncate(10);
    cfg.set("recent", J::Arr(list.iter().map(|f| J::from(f.as_str())).collect()));
}

/// What changed in the list of missing files between two runs of a watched map: (added, fixed).
pub fn diff_missing(before: &[String], after: &[String]) -> (Vec<String>, Vec<String>) {
    let was: HashSet<&String> = before.iter().collect();
    let is: HashSet<&String> = after.iter().collect();
    let uniq = |l: &[String], not_in: &HashSet<&String>| {
        let mut seen: HashSet<&String> = HashSet::new();
        l.iter().filter(|f| !not_in.contains(f) && seen.insert(f)).cloned().collect::<Vec<String>>()
    };
    (uniq(after, &was), uniq(before, &is))
}

/// Problem with a workshop icon file. A wrong size only warns (the workshop may still take it).
#[derive(Debug, Clone, PartialEq)]
pub struct IconProblem {
    pub fatal: bool,
    pub msg: String,
}

pub fn check_icon(file: &Path, t: &T) -> Option<IconProblem> {
    let f = lossy(file);
    if !std::fs::metadata(file).is_ok_and(|m| m.is_file()) {
        return Some(IconProblem { fatal: true, msg: t.t("icon.missing", &[("file", &f)]) });
    }
    let Some((w, h)) = read_jpeg_size(file) else { return Some(IconProblem { fatal: true, msg: t.t("icon.notJpeg", &[("file", &f)]) }) };
    if w != 512 || h != 512 {
        return Some(IconProblem { fatal: false, msg: t.t("icon.badSize", &[("file", &f), ("w", &w.to_string()), ("h", &h.to_string())]) });
    }
    None
}

/// The archives the workshop would refuse for their size (strictly above the limit).
pub fn too_big<T: Clone>(archives: &[T], size_of: impl Fn(&T) -> u64, limit: u64) -> Vec<T> {
    archives.iter().filter(|a| size_of(a) > limit).cloned().collect()
}

// ---------- update check ----------

/// `a > b` for dotted versions ("2.10.0" > "2.9.1").
pub fn is_newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> { v.split('.').map(|x| x.parse::<u64>().unwrap_or(0)).collect() };
    let (pa, pb) = (parts(a), parts(b));
    for i in 0..pa.len().max(pb.len()) {
        let (x, y) = (pa.get(i).copied().unwrap_or(0), pb.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

/// Only ever print something that looks like a version: digits and dots, at most 4 groups.
pub fn looks_like_version(v: &str) -> bool {
    let groups: Vec<&str> = v.split('.').collect();
    groups.len() <= 4 && groups.iter().all(|g| !g.is_empty() && g.bytes().all(|b| b.is_ascii_digit()))
}

/// The latest published version (package.json on the main branch), or None offline / on any problem. 3 s limit.
pub fn check_version() -> Option<String> {
    if std::env::var_os("MAPSCRAPER_OFFLINE").is_some_and(|v| !v.is_empty()) {
        return None;
    }
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(3))).build().into();
    let mut res = agent.get(LATEST_URL).call().ok()?;
    let text = res.body_mut().read_to_string().ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let v = v.get("version").and_then(|v| v.as_str()).unwrap_or("").to_string();
    looks_like_version(&v).then_some(v)
}
