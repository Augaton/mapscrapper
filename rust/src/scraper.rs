//! MapScraper core: resolves every asset a map (VMF and/or compiled BSP) depends on, then copies it to an output folder.
//! Two steps: `plan()` works out what is needed (nothing is written), `execute()` writes the output with progress.
//! Port of src/scraper.js; the algorithms (per-folder listings, caches, queues) are the same so that the output, the
//! order of the lists and the messages are identical.

use crate::bsp::{Bsp, Pak, LUMP_LIGHTING, LUMP_LIGHTING_HDR};
use crate::gma::WorkshopIndex;
use crate::i18n::T;
use crate::keys as K;
use crate::kv;
use crate::mdl::{latin1, parse_mdl, textures_for_skins, vtx_replacement_materials};
use crate::pcf::{parse_pcf, strings_of};
use crate::publish::is_gma_allowed;
use crate::scraper_util::*;
use crate::vpk::{load_stock_index, read_vpk_file, VpkEntry};
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::Instant;

#[path = "scraper_output.rs"]
mod output;
#[path = "scraper_summary.rs"]
mod summary;

pub use crate::scraper_util::{is_safe_rel, norm};
pub use summary::*;

// .dx80.vtx / .sw.vtx are never loaded by Garry's Mod (DX9 only): skipping them saves space.
const MODEL_VARIANTS: [&str; 4] = [".vvd", ".phy", ".ani", ".dx90.vtx"];
pub const BIG_TEXTURE: u64 = 16 * 1024 * 1024;
const CONTENT_DIRS: [&str; 8] = ["materials", "models", "sound", "particles", "scripts", "maps", "scenes", "resource"];
const OUTPUT_ENTRIES: [&str; 14] = ["materials", "models", "sound", "particles", "scripts", "maps", "scenes", "resource", "addon.json", "detail.vbsp", "zipfiles.txt", "cfg", "data", "lua"];
const SKY_SIDES: [&str; 6] = ["up", "dn", "lf", "rt", "ft", "bk"];
const BUMP_KEYS: [&str; 6] = ["bumpmap", "bumpmap2", "normalmap", "normalmap2", "ssbump", "bumpmask"];
pub const STATE_VERSION: u64 = 1;
// The engine strips whatever extension a VMT gives to a texture name, then looks for the .vtf
const TEXTURE_EXTS: [&str; 8] = [".vtf", ".vmt", ".tga", ".psd", ".png", ".jpg", ".jpeg", ".bmp"];
/// Output files are written under this suffix, then renamed (same suffix as optimize): an interrupted run never leaves a
/// truncated file under its real name, which a later --incremental run would otherwise keep.
pub const TMP_SUFFIX: &str = ".mstmp";

fn is_audio_ext(e: &str) -> bool {
    matches!(e, ".wav" | ".mp3" | ".ogg")
}

fn key_set(list: &'static [&'static str], cell: &'static OnceLock<HashSet<&'static str>>) -> &'static HashSet<&'static str> {
    cell.get_or_init(|| list.iter().copied().collect())
}
fn vmt_texture_keys() -> &'static HashSet<&'static str> {
    static C: OnceLock<HashSet<&'static str>> = OnceLock::new();
    key_set(K::VMT_TEXTURE_KEYS, &C)
}
fn vmt_material_keys() -> &'static HashSet<&'static str> {
    static C: OnceLock<HashSet<&'static str>> = OnceLock::new();
    key_set(K::VMT_MATERIAL_KEYS, &C)
}
fn vmf_material_keys() -> &'static HashSet<&'static str> {
    static C: OnceLock<HashSet<&'static str>> = OnceLock::new();
    key_set(K::VMF_MATERIAL_KEYS, &C)
}
fn vmf_texture_keys() -> &'static HashSet<&'static str> {
    static C: OnceLock<HashSet<&'static str>> = OnceLock::new();
    key_set(K::VMF_TEXTURE_KEYS, &C)
}
fn vmf_sound_keys() -> &'static HashSet<&'static str> {
    static C: OnceLock<HashSet<&'static str>> = OnceLock::new();
    key_set(K::VMF_SOUND_KEYS, &C)
}
fn vmf_file_keys() -> &'static HashSet<&'static str> {
    static C: OnceLock<HashSet<&'static str>> = OnceLock::new();
    key_set(K::VMF_FILE_KEYS, &C)
}

/// Case-insensitive (ASCII, like a JS /i regex without /u) "ends with".
fn ends_with_ci(s: &str, suffix: &str) -> bool {
    let (s, x) = (s.as_bytes(), suffix.as_bytes());
    s.len() >= x.len() && s[s.len() - x.len()..].eq_ignore_ascii_case(x)
}

/// The text of a map / script may name an asset anywhere. The run is bounded ({1,260}, Windows MAX_PATH): with a bare "+", a
/// megabyte of path characters without an extension costs a quadratic time in the JS engine.
fn asset_in_text() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?i-u)[\w/\\.\-]{1,260}\.(?:mdl|vmt|vtf|wav|mp3|ogg|pcf)\b").unwrap())
}
fn vmt_or_mdl_in_text() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?i-u)[\w/\\.\-]{1,260}\.(vmt|mdl)").unwrap())
}
const JS_SPACE: &str = r"\t\n\x0B\x0C\r \x{a0}\x{1680}\x{2000}-\x{200a}\x{2028}\x{2029}\x{202f}\x{205f}\x{3000}\x{feff}";
fn skin_input_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(&format!(r#""[^"\r\n]*"[{JS_SPACE}]+"([^"\r\n,\x1b]*)[,\x1b][sS][kK][iI][nN][,\x1b]"#)).unwrap())
}
fn skin_input_prefilter() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"[,\x1b][sS][kK][iI][nN][,\x1b]").unwrap())
}
/// A cubemap made by `buildcubemaps`: the name of the map, then the one of the cubemap.
fn cubemap_re() -> &'static Regex {
    static C: OnceLock<Regex> = OnceLock::new();
    C.get_or_init(|| Regex::new(r"^materials/maps/([^/]+)/(c-?\d+_-?\d+_-?\d+)(?:\.hdr)?\.vtf$").expect("static pattern"))
}

fn has_letter(s: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    s.bytes().any(|b| b.is_ascii_alphabetic()) || (!s.is_ascii() && R.get_or_init(|| Regex::new(r"\p{L}").unwrap()).is_match(s))
}

// ---------- options, callbacks ----------

#[derive(Clone, Copy, Debug)]
pub struct Extract {
    pub materials: bool,
    pub models: bool,
    pub sounds: bool,
    pub others: bool,
}

impl Default for Extract {
    fn default() -> Self {
        Extract { materials: true, models: true, sounds: true, others: true }
    }
}

#[derive(Clone, Debug)]
pub struct ScraperOptions {
    /// e.g. .../GarrysMod/garrysmod
    pub gamepath: PathBuf,
    /// map source (.vmf)
    pub vmf: Option<PathBuf>,
    /// compiled map (.bsp); found automatically in maps/ when only a VMF is given
    pub bsp: Option<PathBuf>,
    /// defaults to ./<mapname>
    pub output_dir: Option<PathBuf>,
    pub extract: Extract,
    /// analyse only
    pub dry_run: bool,
    /// keep the output folder and only copy what changed
    pub incremental: bool,
    /// copy the materials of every model skin (default: only the skins the map uses)
    pub all_skins: bool,
    /// index installed workshop addons (default true)
    pub workshop: bool,
    /// extract files that only exist inside installed workshop addons
    pub from_workshop: bool,
    /// workshop ids (or "all") whose files must NOT be copied (required items instead)
    pub exclude_workshop: Vec<String>,
    /// LZMA-compress the output BSP
    pub compress_bsp: bool,
    /// worker threads of that compression (0 = CPU count - 1, max 8)
    pub threads: usize,
    /// texture optimisation settings applied after the run (for incremental mode); "off" by default
    pub optimize_sig: Option<String>,
    /// where the workshop index / extraction cache live
    pub cache_dir: Option<PathBuf>,
    /// parallel file copies (default 4)
    pub copy_threads: usize,
    /// Pretend this many bytes are free on the output disk (tests of the "disk full" check).
    pub free_space: Option<u64>,
}

impl ScraperOptions {
    pub fn new(gamepath: impl Into<PathBuf>) -> ScraperOptions {
        ScraperOptions {
            gamepath: gamepath.into(),
            vmf: None,
            bsp: None,
            output_dir: None,
            extract: Extract::default(),
            dry_run: false,
            incremental: false,
            all_skins: false,
            workshop: true,
            from_workshop: false,
            exclude_workshop: Vec::new(),
            compress_bsp: false,
            threads: 0,
            optimize_sig: None,
            cache_dir: None,
            copy_threads: 4,
            free_space: None,
        }
    }
}

/// Progress of the copy or of the BSP compression (what the status line shows).
#[derive(Clone, Debug, Default)]
pub struct ProgressEvent {
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub done_files: u64,
    pub total_files: u64,
    pub current: String,
}

pub type StatusFn = Box<dyn Fn(&str) + Send + Sync>;
pub type ProgressFn = Box<dyn Fn(&ProgressEvent) + Send + Sync>;

#[derive(Default)]
pub struct Callbacks {
    /// Name of the phase that starts (already translated).
    pub on_status: Option<StatusFn>,
    /// Progress of the copy, then of the BSP compression. Called from their threads, at most every 80 ms for the copy (and at
    /// the start and the end), once per MiB for the compression.
    pub on_progress: Option<ProgressFn>,
}

// ---------- references ("used by" chains) ----------

/// An entity of the map, as the "used by" chain names it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EntityRef {
    pub cls: String,
    pub id: String,
    pub origin: String,
    pub name: String,
    /// Instance file the entity comes from.
    pub file: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BspWhat {
    TexData,
    StaticProps,
    Pak,
}

/// One link of a "used by" chain.
#[derive(Clone, Debug, PartialEq)]
pub enum ChainRef {
    /// A game-relative file, or `soundscape:x` / `soundscript:x` / `effect:x`.
    Text(String),
    Entity(EntityRef),
    Brush { id: String, ent: Option<EntityRef> },
    Bsp(BspWhat),
    Map,
}

/// Human readable form of one link of a "used by" chain.
pub fn describe_ref(r: &ChainRef, t: &T) -> String {
    match r {
        ChainRef::Text(s) => {
            for kind in ["soundscape", "soundscript", "effect"] {
                if let Some(rest) = s.strip_prefix(kind).and_then(|r| r.strip_prefix(':')) {
                    // (.*)$ : a dot does not match a line terminator
                    if !rest.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
                        return format!("{kind} \"{rest}\"");
                    }
                }
            }
            s.clone()
        }
        ChainRef::Entity(e) => {
            let mut parts = vec![if e.cls.is_empty() { "entity".to_string() } else { e.cls.clone() }];
            if !e.id.is_empty() {
                parts.push(format!("#{}", e.id));
            }
            if !e.name.is_empty() {
                parts.push(format!("\"{}\"", e.name));
            }
            if !e.origin.is_empty() {
                parts.push(format!("{} ({})", t.t("ref.at", &[]), e.origin));
            }
            if let Some(f) = e.file.as_ref().filter(|f| !f.is_empty()) {
                parts.push(format!("[{f}]"));
            }
            parts.join(" ")
        }
        ChainRef::Brush { id, ent } => match ent {
            Some(e) if !e.cls.is_empty() && e.cls != "worldspawn" => format!("{} ({})", t.t("ref.brush", &[("id", id)]), describe_ref(&ChainRef::Entity(e.clone()), t)),
            _ => t.t("ref.brush", &[("id", id)]),
        },
        ChainRef::Bsp(w) => t.t(
            match w {
                BspWhat::StaticProps => "ref.bspStaticProps",
                BspWhat::Pak => "ref.bspPak",
                BspWhat::TexData => "ref.bspTexdata",
            },
            &[],
        ),
        ChainRef::Map => t.t("ref.mapFiles", &[]),
    }
}

pub fn describe_chain(chain: &[ChainRef], t: &T) -> String {
    chain.iter().map(|r| describe_ref(r, t)).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("  \u{2190}  ")
}

/// Internal form of a reference: cheap to clone; entities live in an arena because their fields are filled in after the
/// brushes of the entity were already attributed to them.
#[derive(Clone, Debug)]
enum Ref {
    Str(Rc<str>),
    Entity(usize),
    Brush { id: Rc<str>, ent: Option<usize> },
    Bsp(BspWhat),
    Map,
}

// ---------- directory listings ----------

struct DirEnt {
    name: String,
    dir: bool,
    /// The listing of this folder, once it was needed (index in `Scraper::dirs`).
    child: Option<usize>,
}

struct DirList {
    path: PathBuf,
    /// lower-cased entry name -> entry
    entries: HashMap<String, DirEnt>,
}

/// A loose file found in the search paths, or extracted from a workshop addon.
struct Resolved {
    path: PathBuf,
    size: u64,
    mtime: f64,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum MissingKind {
    Stock,
    Workshop,
    Missing,
}

pub(crate) struct PlanEntry {
    pub key: String,
    pub src: PathBuf,
    pub size: u64,
    pub mtime: f64,
    pub kept: bool,
    pub dest_size: u64,
    pub failed: bool,
}

struct BspPlan {
    rel: String,
    src: PathBuf,
    size: u64,
    dest: PathBuf,
    sig: String,
    kept: bool,
    pack: Vec<(String, PathBuf)>,
}

struct Generated {
    abs: PathBuf,
    content: String,
}

struct PendingModel {
    ent: usize,
    model: String,
    skin: String,
}

#[derive(Clone)]
enum SkinSet {
    All,
    Some(BTreeSet<i32>),
}

/// State of a previous run (the `<output>_state.json` file).
pub(crate) struct PrevState {
    pub optimize_sig: Option<String>,
    pub files: HashMap<String, Option<(f64, f64)>>,
    pub bsp: Option<PrevBsp>,
}

pub(crate) struct PrevBsp {
    pub sig: Option<String>,
    pub packed: Vec<String>,
    pub compression: Option<BspCompression>,
}

struct StockNames {
    soundscript: HashSet<String>,
    soundscape: HashSet<String>,
    effect: HashSet<String>,
}

pub struct Scraper {
    t: T,
    callbacks: Callbacks,
    pub gamepath: PathBuf,
    vmf_path: Option<PathBuf>,
    bsp_path: Option<PathBuf>,
    pub mapname: String,
    pub output_dir: PathBuf,
    state_file: PathBuf,
    extract: Extract,
    dry_run: bool,
    incremental: bool,
    all_skins: bool,
    use_workshop: bool,
    from_workshop: bool,
    exclude_all: bool,
    exclude_ids: HashSet<String>,
    compress_bsp: bool,
    threads: usize,
    optimize_sig: String,
    cache_dir: Option<PathBuf>,
    copy_threads: usize,
    free_space: Option<u64>,

    search_paths: Vec<PathBuf>,
    mount_paths: Vec<PathBuf>,
    stock: Option<HashSet<String>>,
    stock_files: HashMap<String, VpkEntry>,
    stock_names: Option<StockNames>,
    vpk_files: Vec<PathBuf>,
    bsp: Option<Bsp>,
    pak: Option<Pak>,
    workshop: Option<WorkshopIndex>,
    workshop_addons: usize,
    workshop_errors: Vec<String>,
    resolved: Vec<Resolved>,
    resolve_cache: HashMap<String, Option<u32>>,
    dirs: Vec<DirList>,
    search_roots: Vec<usize>,
    plan_list: Vec<PlanEntry>,
    copied: OSet,
    in_bsp: HashSet<String>,
    excluded: HashSet<String>,
    missing: OMap<MissingKind>,
    workshop_providers: OMap<String>,
    warnings: Vec<String>,
    notes: Vec<String>,
    unresolved: Unresolved,
    ws_required: OMap<WsEntry>,
    ws_extracted: OMap<WsEntry>,
    ws_excluded: OMap<WsEntry>,
    ws_duplicate: OMap<WsEntry>,
    /// files taken out of a workshop addon (--from-workshop): never "duplicates" of it
    extracted_keys: HashSet<String>,
    /// referenced paths that tried to leave the game folder (ignored)
    unsafe_paths: OSet,
    /// what first referenced each file: rel -> parent rel | descriptor
    refs: HashMap<String, Ref>,
    cur_ref: Option<Ref>,
    ents: Vec<EntityRef>,

    materials: HashSet<String>,
    material_queue: Vec<(String, bool)>,
    textures: HashSet<String>,
    normal_maps: OSet,
    models: HashSet<String>,
    model_queue: Vec<String>,
    model_done: HashSet<String>,
    model_skins: HashMap<String, SkinSet>,
    pending_models: Vec<PendingModel>,
    skin_targets: HashSet<String>,
    skin_wildcard: bool,
    incomplete_models: Vec<String>,
    waves: OSet,
    sound_scripts: OSet,
    soundscapes: OSet,
    effects: OSet,
    pcfs: OSet,
    /// pcf -> particle systems the map uses in it
    pcf_effects: OMap<OSet>,
    /// pcfs wanted as a whole (manifest, explicit key)
    pcf_whole: HashSet<String>,
    /// rel -> optional
    files: OMap<bool>,
    pack_list: OSet,
    /// files we create in the output dir
    generated: OMap<Generated>,
    packed: Vec<String>,
    /// Cubemaps of a map renamed after buildcubemaps, as `(entry of the pakfile, name under which the game looks for it)`.
    cubemap_copies: Vec<(String, String)>,
    /// The name the map had then.
    cubemap_old: String,
    not_gma_allowed: Vec<String>,
    bsp_info: Option<BspInfo>,
    bsp_plan: Option<BspPlan>,
    bsp_compression: Option<BspCompression>,
    /// previous run, when continuing it (incremental)
    prev_state: Option<PrevState>,
    /// previous run, whatever the mode (for the "what changed" section)
    last_state: Option<PrevState>,
    diff: Option<Diff>,
    plan_info: Option<PlanInfo>,
    planned: bool,
    state_files: Vec<(String, u64, f64)>,
    state_bsp: Option<(String, Vec<String>, Option<BspCompression>)>,
    stats: Stats,
    bytes: Bytes,
    largest: Vec<Largest>,
    timings: Vec<(String, u64)>,
    ms: u64,
    phase_name: Option<String>,
    phase_start: Instant,
}

// ---------- small helpers ----------

pub(crate) fn is_dir(p: &Path) -> bool {
    fs::metadata(p).is_ok_and(|m| m.is_dir())
}
pub(crate) fn is_file(p: &Path) -> bool {
    fs::metadata(p).is_ok_and(|m| m.is_file())
}

pub(crate) fn mtime_ms(md: &fs::Metadata) -> f64 {
    md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0.0, |d| d.as_secs() as f64 * 1e3 + d.subsec_nanos() as f64 / 1e6)
}

/// path.resolve(): absolute and lexically normalised (`.` and `..` folded), no symlink lookups.
pub(crate) fn resolve_path(p: &Path) -> PathBuf {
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

/// Sorted by byte order like libuv's scandir (Node's readdirSync), so the order does not depend on the file system.
fn list_names(dir: &Path) -> Vec<fs::DirEntry> {
    let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<fs::DirEntry> = rd.filter_map(|e| e.ok()).collect();
    v.sort_by(|a, b| a.file_name().as_encoded_bytes().cmp(b.file_name().as_encoded_bytes()));
    v
}

fn category_of(rel: &str) -> usize {
    if rel.starts_with("materials/") {
        if rel.ends_with(".vtf") { 1 } else { 0 }
    } else if rel.starts_with("models/") {
        2
    } else if rel.starts_with("sound/") {
        3
    } else if rel.starts_with("particles/") {
        4
    } else if rel.ends_with(".bsp") {
        5
    } else {
        6
    }
}

/// JS `parseInt(s, 10)` clamped to the i32 range; None for NaN.
fn parse_int(s: &str) -> Option<i64> {
    let s = js_trim(s);
    let (neg, digits) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let n = digits.bytes().take_while(u8::is_ascii_digit).count();
    if n == 0 {
        return None;
    }
    let v = digits[..n].bytes().fold(0i64, |a, d| a.saturating_mul(10).saturating_add((d - b'0') as i64).min(i32::MAX as i64));
    Some(if neg { -v } else { v })
}

fn tally(map: &mut OMap<WsEntry>, id: &str, file: &str, name: &str, bytes: u64) {
    let k = if id.is_empty() { file } else { id };
    if let Some(e) = map.get_mut(k) {
        e.files += 1;
        e.bytes += bytes;
    } else {
        map.set(k, WsEntry { id: id.to_string(), name: name.to_string(), files: 1, bytes });
    }
}

/// Lines the way a JS multiline regex sees them: terminated by \n, \r, U+2028 or U+2029.
fn for_each_line<'a>(text: &'a str, mut f: impl FnMut(&'a str) -> Result<(), String>) -> Result<(), String> {
    let b = text.as_bytes();
    let (mut start, mut i) = (0, 0);
    while i < b.len() {
        let skip = match b[i] {
            b'\n' | b'\r' => 1,
            0xE2 if b.get(i + 1) == Some(&0x80) && matches!(b.get(i + 2), Some(0xA8 | 0xA9)) => 3,
            _ => 0,
        };
        if skip == 0 {
            i += 1;
            continue;
        }
        f(&text[start..i])?;
        i += skip;
        start = i;
    }
    f(&text[start..])
}

enum Line<'a> {
    Pair(&'a str, &'a str),
    Name(&'a str, bool),
    Open,
    Close,
}

/// One line of a VMF: `"key" "value"` | `blockname [{]` | `{` | `}` (what the JS line regex accepted), else None.
fn parse_line(l: &str) -> Option<Line<'_>> {
    let s = l.trim_matches([' ', '\t']);
    let first = *s.as_bytes().first()?;
    if first == b'"' {
        let rest = &s[1..];
        let q = rest.find('"')?;
        let (key, after) = (&rest[..q], &rest[q + 1..]);
        let a2 = after.trim_start_matches([' ', '\t']);
        if a2.len() == after.len() || !a2.starts_with('"') {
            return None;
        }
        let r2 = &a2[1..];
        let q2 = r2.find('"')?;
        return if q2 + 1 == r2.len() { Some(Line::Pair(key, &r2[..q2])) } else { None };
    }
    if first == b'{' {
        return if s.len() == 1 { Some(Line::Open) } else { None };
    }
    if first == b'}' {
        return if s.len() == 1 { Some(Line::Close) } else { None };
    }
    if first == b'_' || first.is_ascii_alphabetic() {
        let n = s.bytes().take_while(|&c| c == b'_' || c.is_ascii_alphanumeric()).count();
        let rest = s[n..].trim_start_matches([' ', '\t']);
        return match rest {
            "" => Some(Line::Name(&s[..n], false)),
            "{" => Some(Line::Name(&s[..n], true)),
            _ => None,
        };
    }
    None
}

struct VmfEnt {
    depth: usize,
    pairs: Vec<(String, String)>,
    ent: usize,
}

/// Context needed to follow `func_instance` entities.
struct InstanceCtx<'a> {
    vmf_dir: &'a Path,
    depth: usize,
    seen: &'a mut HashSet<String>,
}

impl Scraper {
    pub fn new(o: ScraperOptions, t: T, callbacks: Callbacks) -> Result<Scraper, String> {
        if o.vmf.is_none() && o.bsp.is_none() {
            return Err(t.t("error.needMap", &[]));
        }
        let gamepath = resolve_path(&o.gamepath);
        let vmf_path = o.vmf.as_deref().map(resolve_path);
        let bsp_path = o.bsp.as_deref().map(resolve_path);
        let main = vmf_path.as_ref().or(bsp_path.as_ref()).cloned().unwrap_or_default();
        let base = main.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let ext = extname(&base);
        let mapname = base[..base.len() - ext.len()].to_lowercase();
        let output_dir = resolve_path(&o.output_dir.clone().unwrap_or_else(|| PathBuf::from(&mapname)));
        let mut state_file = output_dir.as_os_str().to_owned();
        state_file.push("_state.json");
        let ex: Vec<String> = o.exclude_workshop.iter().map(|s| js_trim(s).to_lowercase()).filter(|s| !s.is_empty()).collect();
        let optimize_sig = o.optimize_sig.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| "off".to_string());
        Ok(Scraper {
            t,
            callbacks,
            gamepath,
            vmf_path,
            bsp_path,
            mapname,
            output_dir,
            state_file: PathBuf::from(state_file),
            extract: o.extract,
            dry_run: o.dry_run,
            incremental: o.incremental,
            all_skins: o.all_skins,
            use_workshop: o.workshop,
            from_workshop: o.from_workshop,
            exclude_all: ex.iter().any(|s| s == "all"),
            exclude_ids: ex.into_iter().collect(),
            compress_bsp: o.compress_bsp,
            threads: o.threads,
            optimize_sig,
            cache_dir: o.cache_dir,
            copy_threads: if o.copy_threads > 0 { o.copy_threads } else { 4 },
            free_space: o.free_space,
            search_paths: Vec::new(),
            mount_paths: Vec::new(),
            stock: None,
            stock_files: HashMap::new(),
            stock_names: None,
            vpk_files: Vec::new(),
            bsp: None,
            pak: None,
            workshop: None,
            workshop_addons: 0,
            workshop_errors: Vec::new(),
            resolved: Vec::new(),
            resolve_cache: HashMap::new(),
            dirs: Vec::new(),
            search_roots: Vec::new(),
            plan_list: Vec::new(),
            copied: OSet::new(),
            in_bsp: HashSet::new(),
            excluded: HashSet::new(),
            missing: OMap::new(),
            workshop_providers: OMap::new(),
            warnings: Vec::new(),
            notes: Vec::new(),
            unresolved: Unresolved::default(),
            ws_required: OMap::new(),
            ws_extracted: OMap::new(),
            ws_excluded: OMap::new(),
            ws_duplicate: OMap::new(),
            extracted_keys: HashSet::new(),
            unsafe_paths: OSet::new(),
            refs: HashMap::new(),
            cur_ref: None,
            ents: Vec::new(),
            materials: HashSet::new(),
            material_queue: Vec::new(),
            textures: HashSet::new(),
            normal_maps: OSet::new(),
            models: HashSet::new(),
            model_queue: Vec::new(),
            model_done: HashSet::new(),
            model_skins: HashMap::new(),
            pending_models: Vec::new(),
            skin_targets: HashSet::new(),
            skin_wildcard: false,
            incomplete_models: Vec::new(),
            waves: OSet::new(),
            sound_scripts: OSet::new(),
            soundscapes: OSet::new(),
            effects: OSet::new(),
            pcfs: OSet::new(),
            pcf_effects: OMap::new(),
            pcf_whole: HashSet::new(),
            files: OMap::new(),
            pack_list: OSet::new(),
            generated: OMap::new(),
            packed: Vec::new(),
            cubemap_copies: Vec::new(),
            cubemap_old: String::new(),
            not_gma_allowed: Vec::new(),
            bsp_info: None,
            bsp_plan: None,
            bsp_compression: None,
            prev_state: None,
            last_state: None,
            diff: None,
            plan_info: None,
            planned: false,
            state_files: Vec::new(),
            state_bsp: None,
            stats: Stats::default(),
            bytes: Bytes::default(),
            largest: Vec::new(),
            timings: Vec::new(),
            ms: 0,
            phase_name: None,
            phase_start: Instant::now(),
        })
    }

    // ---------- helpers ----------

    /// Start a named phase (shown to the user, and timed for the report).
    fn phase(&mut self, key: Option<&str>) {
        if let Some(name) = self.phase_name.take() {
            self.timings.push((name, self.phase_start.elapsed().as_millis() as u64));
        }
        self.phase_start = Instant::now();
        if let Some(k) = key {
            let name = self.t.t(k, &[]);
            if let Some(cb) = &self.callbacks.on_status {
                cb(&name);
            }
            self.phase_name = Some(name);
        }
    }

    // Every message goes through clean(): some variables are raw text from the map (an instance file name, ...).
    fn warn(&mut self, key: &str, vars: &[(&str, &str)]) {
        let msg = clean(&self.t.t(key, vars)).into_owned();
        self.warnings.push(msg);
    }

    fn note(&mut self, key: &str, vars: &[(&str, &str)]) {
        let msg = clean(&self.t.t(key, vars)).into_owned();
        if !self.notes.contains(&msg) {
            self.notes.push(msg);
        }
    }

    /// Remember what first referenced a file (or a soundscape / soundscript / particle name).
    fn add_ref(&mut self, key: &str) {
        if let Some(cur) = &self.cur_ref {
            if !self.refs.contains_key(key) {
                self.refs.insert(key.to_string(), cur.clone());
            }
        }
    }

    fn set_ref_str(&mut self, s: &str) {
        self.cur_ref = Some(Ref::Str(Rc::from(s)));
    }

    fn new_entity(&mut self, cls: &str, file: Option<String>) -> usize {
        self.ents.push(EntityRef { cls: cls.to_string(), file, ..EntityRef::default() });
        self.ents.len() - 1
    }

    /// Chain of referrers, from the direct one up to the entity / brush / lump it all started from.
    fn chain_of(&self, key: &str) -> Vec<ChainRef> {
        let mut chain = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        seen.insert(key.to_string());
        let mut cur = self.refs.get(key);
        while let Some(r) = cur {
            if chain.len() >= 8 {
                break;
            }
            chain.push(self.chain_ref(r));
            let Ref::Str(s) = r else { break };
            if !seen.insert(s.to_string()) {
                break;
            }
            cur = self.refs.get(&**s);
        }
        chain
    }

    fn chain_ref(&self, r: &Ref) -> ChainRef {
        match r {
            Ref::Str(s) => ChainRef::Text(s.to_string()),
            Ref::Entity(i) => ChainRef::Entity(self.ents[*i].clone()),
            Ref::Brush { id, ent } => ChainRef::Brush { id: id.to_string(), ent: ent.map(|i| self.ents[i].clone()) },
            Ref::Bsp(w) => ChainRef::Bsp(*w),
            Ref::Map => ChainRef::Map,
        }
    }

    fn init_search_paths(&mut self) {
        let mut found: Vec<PathBuf> = Vec::new();
        let add = |p: PathBuf, found: &mut Vec<PathBuf>| {
            if is_dir(&p) {
                let low = p.to_string_lossy().to_lowercase();
                if !found.iter().any(|s| s.to_string_lossy().to_lowercase() == low) {
                    found.push(p);
                }
            }
        };
        add(self.gamepath.clone(), &mut found);
        let addons = self.gamepath.join("addons");
        if is_dir(&addons) {
            for e in list_names(&addons) {
                let p = addons.join(e.file_name());
                if is_dir(&p) && CONTENT_DIRS.iter().any(|c| is_dir(&p.join(c))) {
                    add(p, &mut found);
                }
            }
        }
        if let Ok(text) = fs::read(self.gamepath.join("cfg").join("mount.cfg")) {
            if let Ok(nodes) = kv::parse(&String::from_utf8_lossy(&text)) {
                let mut mounts = Vec::new();
                kv::walk(&nodes, &mut |n| {
                    if !n.value.is_empty() && is_dir(Path::new(&n.value)) {
                        mounts.push(PathBuf::from(&n.value));
                    }
                });
                for m in mounts {
                    self.mount_paths.push(m.clone());
                    add(m, &mut found);
                }
            }
        }
        add(self.gamepath.join("download"), &mut found);
        self.search_paths = found;
    }

    fn load_stock(&mut self) {
        let base = self.gamepath.parent().map(Path::to_path_buf).unwrap_or_default();
        let mut dirs = vec![self.gamepath.clone(), base.join("sourceengine"), base.join("platform"), base.join("hl2")];
        dirs.extend(self.mount_paths.iter().cloned());
        let idx = load_stock_index(&dirs);
        self.stock = Some(idx.set);
        self.stock_files = idx.readable;
        self.vpk_files = idx.files;
    }

    fn load_workshop(&mut self) {
        if !self.use_workshop {
            return;
        }
        let mut ix = WorkshopIndex::new(&self.gamepath, self.cache_dir.clone());
        ix.build();
        self.workshop_addons = ix.addons.len();
        self.workshop = if ix.addons.is_empty() { None } else { Some(ix) };
        if (!self.exclude_ids.is_empty() || self.from_workshop) && self.workshop.is_none() {
            self.warn("warn.noWorkshop", &[]);
        }
    }

    fn is_stock(&self, rel: &str) -> bool {
        self.stock.as_ref().is_some_and(|s| s.contains(&*norm_cow(rel)))
    }

    /// Is this soundscript / soundscape / particle system defined by the game itself (inside its VPKs)? Built on first use.
    fn is_stock_name(&mut self, kind: &str, name: &str) -> bool {
        if self.stock_names.is_none() {
            let mut names = StockNames { soundscript: HashSet::new(), soundscape: HashSet::new(), effect: HashSet::new() };
            for (rel, entry) in &self.stock_files {
                let scapes = rel.starts_with("scripts/soundscapes") && rel.ends_with(".txt") && !rel.ends_with("manifest.txt");
                // Garry's Mod keeps its soundscripts in scripts/sounds/, other Source games in scripts/game_sounds_*.txt
                let sounds = !scapes && is_stock_sounds_script(rel);
                let pcf = rel.ends_with(".pcf");
                if !sounds && !scapes && !pcf {
                    continue;
                }
                let Some(buf) = read_vpk_file(entry) else { continue };
                if pcf {
                    if let Some(p) = parse_pcf(&buf) {
                        names.effect.extend(p.system_names);
                    }
                    continue;
                }
                // an unreadable stock script is ignored
                if let Ok(nodes) = kv::parse(&latin1(&buf)) {
                    for n in nodes.iter().filter(|n| n.children.is_some()) {
                        (if sounds { &mut names.soundscript } else { &mut names.soundscape }).insert(n.key.clone());
                    }
                }
            }
            self.stock_names = Some(names);
        }
        let n = self.stock_names.as_ref().unwrap();
        let set = match kind {
            "soundscript" => &n.soundscript,
            "soundscape" => &n.soundscape,
            _ => &n.effect,
        };
        set.contains(&name.to_lowercase())
    }

    // ---------- file lookup ----------

    /// Index in `self.dirs` of the (lazily read) listing of a folder.
    fn load_dir(&mut self, path: PathBuf) -> usize {
        let mut entries: HashMap<String, DirEnt> = HashMap::new();
        for e in list_names(&path) {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(ft) = e.file_type() else { continue };
            // a link (junction / symlink) to a folder counts as a folder, like when the OS follows it
            let dir = if ft.is_symlink() { is_dir(&path.join(&name)) } else { ft.is_dir() };
            entries.insert(name.to_lowercase(), DirEnt { name, dir, child: None });
        }
        self.dirs.push(DirList { path, entries });
        self.dirs.len() - 1
    }

    /// Absolute path of a loose file (search paths, then - if enabled - extracted from an installed workshop addon).
    /// The index returned points into `self.resolved`.
    fn resolve(&mut self, rel: &str) -> Option<u32> {
        let key = norm_cow(rel);
        let key: &str = &key;
        if let Some(&c) = self.resolve_cache.get(key) {
            return c;
        }
        if !is_safe_rel(key) {
            // "../" tricks: never leave the search paths
            self.unsafe_paths.add(key);
            self.resolve_cache.insert(key.to_string(), None);
            return None;
        }
        let mut found = self.find_loose(key);
        if found.is_none() && self.from_workshop && self.workshop.is_some() && !self.is_stock(key) {
            let hit = self.workshop.as_mut().and_then(|w| w.extract(key));
            if let Some(hit) = hit {
                if let Ok(md) = fs::metadata(&hit.path) {
                    self.extracted_keys.insert(key.to_string());
                    let (id, file, name) = {
                        let a = self.workshop.as_ref().map(|w| &w.addons[hit.addon]);
                        a.map(|a| (a.id.clone(), a.file.clone(), a.name.clone())).unwrap_or_default()
                    };
                    tally(&mut self.ws_extracted, &id, &file, &name, md.len());
                    self.resolved.push(Resolved { path: hit.path, size: md.len(), mtime: mtime_ms(&md) });
                    found = Some(self.resolved.len() as u32 - 1);
                }
            }
        }
        self.resolve_cache.insert(key.to_string(), found);
        found
    }

    /// Walk down one cached listing per level: a search path (100+ addons) that lacks a folder costs nothing, instead of one
    /// failing readdir per lookup. Names are matched case-insensitively and keep their real spelling.
    fn find_loose(&mut self, key: &str) -> Option<u32> {
        let (dir_part, last) = match key.rfind('/') {
            Some(i) => (&key[..i], &key[i + 1..]),
            None => ("", key),
        };
        for sp in 0..self.search_paths.len() {
            if self.search_roots.len() <= sp {
                let id = self.load_dir(self.search_paths[sp].clone());
                self.search_roots.push(id);
            }
            let mut node = self.search_roots[sp];
            let mut ok = true;
            if !dir_part.is_empty() {
                for seg in dir_part.split('/') {
                    let step = match self.dirs[node].entries.get(seg) {
                        Some(e) if e.dir => Some((e.child, self.dirs[node].path.join(&e.name))),
                        _ => None,
                    };
                    let Some((child, full)) = step else {
                        ok = false;
                        break;
                    };
                    node = match child {
                        Some(c) => c,
                        None => {
                            let c = self.load_dir(full);
                            if let Some(e) = self.dirs[node].entries.get_mut(seg) {
                                e.child = Some(c);
                            }
                            c
                        }
                    };
                }
            }
            if !ok {
                continue;
            }
            let Some(hit) = self.dirs[node].entries.get(last) else { continue };
            if hit.dir {
                continue;
            }
            let full = self.dirs[node].path.join(&hit.name);
            if let Ok(md) = fs::metadata(&full) {
                if md.is_file() {
                    // keep the stat: copy() needs size + mtime
                    self.resolved.push(Resolved { path: full, size: md.len(), mtime: mtime_ms(&md) });
                    return Some(self.resolved.len() as u32 - 1);
                }
            }
        }
        None
    }

    fn exists(&mut self, rel: &str) -> bool {
        let key = norm_cow(rel);
        self.pak.as_ref().is_some_and(|p| p.has(&key)) || self.resolve(&key).is_some()
    }

    /// File content: the BSP pakfile wins over loose files, exactly like in game.
    fn read_buffer(&mut self, rel: &str) -> Option<Vec<u8>> {
        let key = norm_cow(rel);
        if let Some(p) = &self.pak {
            if p.has(&key) {
                if let Some(b) = p.read(&key) {
                    return Some(b);
                }
            }
        }
        let i = self.resolve(&key)?;
        fs::read(&self.resolved[i as usize].path).ok()
    }

    fn read(&mut self, rel: &str) -> Option<String> {
        self.read_buffer(rel).map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    fn read_latin1(&mut self, rel: &str) -> Option<String> {
        self.read_buffer(rel).map(|b| latin1(&b))
    }

    /// Make a game-relative file part of the output (planned now, written by execute()).
    /// Returns true when the file is available: planned, already in the BSP, or provided by an excluded workshop item.
    fn copy(&mut self, rel: &str, optional: bool) -> bool {
        let key = norm_cow(rel);
        let key: &str = &key;
        if self.copied.has(key) || self.in_bsp.contains(key) || self.excluded.contains(key) {
            return true;
        }
        if self.missing.has(key) {
            return false;
        }
        if self.pak.as_ref().is_some_and(|p| p.has(key)) {
            self.in_bsp.insert(key.to_string());
            self.stats.in_bsp += 1;
            return true;
        }
        let Some(ri) = self.resolve(key) else {
            if !optional {
                let kind = self.classify_missing(key);
                self.missing.set(key, kind);
            }
            return false;
        };
        let (src, size, mtime) = {
            let r = &self.resolved[ri as usize];
            (r.path.clone(), r.size, r.mtime)
        };
        if let Some(w) = &self.workshop {
            if self.exclude_all || !self.exclude_ids.is_empty() {
                let by = w.by_path.get(key).and_then(|h| h.iter().map(|&(ai, _)| &w.addons[ai]).find(|a| self.exclude_all || self.exclude_ids.contains(&a.id)));
                if let Some(a) = by {
                    let (id, file, name) = (a.id.clone(), a.file.clone(), a.name.clone());
                    self.excluded.insert(key.to_string());
                    tally(&mut self.ws_excluded, &id, &file, &name, size);
                    return true;
                }
            }
        }
        if let Some(w) = &self.workshop {
            if !self.extracted_keys.contains(key) {
                // shipped although an installed workshop item holds the same file (name and size): worth an --exclude-workshop
                let twin = w.by_path.get(key).and_then(|h| h.iter().find(|&&(ai, fi)| w.addons[ai].files[fi].size == size));
                if let Some(&(ai, _)) = twin {
                    let a = &w.addons[ai];
                    let (id, file, name) = (a.id.clone(), a.file.clone(), a.name.clone());
                    tally(&mut self.ws_duplicate, &id, &file, &name, size);
                }
            }
        }
        self.plan_list.push(PlanEntry { key: key.to_string(), src, size, mtime, kept: false, dest_size: 0, failed: false });
        self.copied.add(key);
        self.stats.files += 1;
        true
    }

    fn classify_missing(&mut self, key: &str) -> MissingKind {
        if self.is_stock(key) {
            return MissingKind::Stock;
        }
        if let Some(w) = &self.workshop {
            if let Some(&(ai, fi)) = w.by_path.get(key).and_then(|h| h.first()) {
                // the size is what the item holds: how much the required item stands for
                let a = &w.addons[ai];
                let (id, file, name, size) = (a.id.clone(), a.file.clone(), a.name.clone(), a.files[fi].size);
                tally(&mut self.ws_required, &id, &file, &name, size);
                self.workshop_providers.set(key, format!("{} {}", id, name));
                return MissingKind::Workshop;
            }
        }
        MissingKind::Missing
    }

    /// Size bookkeeping per category + top-N largest files.
    fn account(&mut self, rel: &str, size: u64) {
        let b = &mut self.bytes;
        *[&mut b.materials, &mut b.textures, &mut b.models, &mut b.sounds, &mut b.particles, &mut b.bsp, &mut b.other][category_of(rel)] += size;
        b.total += size;
        let l = &mut self.largest;
        if l.len() < 25 || size > l[l.len() - 1].size {
            l.push(Largest { rel: rel.to_string(), size });
            l.sort_by_key(|a| std::cmp::Reverse(a.size));
            if l.len() > 25 {
                l.pop();
            }
        }
    }

    /// List files (game-relative, lowercased) matching `pred` (given the lowercased name) inside `rel_dir` across all search paths.
    fn list_files(&self, rel_dir: &str, pred: impl Fn(&str) -> bool) -> Vec<String> {
        let mut out = OSet::new();
        for sp in &self.search_paths {
            let d = sp.join(rel_dir);
            if !is_dir(&d) {
                continue;
            }
            for e in list_names(&d) {
                let k = e.file_name().to_string_lossy().to_lowercase();
                if pred(&k) && !out.has(&k) {
                    out.add(&k);
                }
            }
        }
        out.iter().map(|k| format!("{rel_dir}/{k}")).collect()
    }

    // ---------- VMF ----------

    /// Entities whose skin can be changed by map logic ("target,Skin,n" outputs) must keep every skin.
    fn scan_skin_inputs(&mut self, text: &str) {
        if !skin_input_prefilter().is_match(text) {
            return;
        }
        for m in skin_input_re().captures_iter(text) {
            let t = js_trim(&m[1]).to_lowercase();
            if t.is_empty() || t.contains('*') || t.starts_with('!') {
                self.skin_wildcard = true;
            } else {
                self.skin_targets.insert(t);
            }
        }
    }

    /// Register the model of one entity together with the skin it uses.
    fn add_entity_model(&mut self, classname: &str, model: &str, skin: &str, targetname: &str) {
        if model.is_empty() || !ends_with_ci(js_trim(model), ".mdl") {
            return;
        }
        let dynamic = classname != "prop_static" && (self.skin_wildcard || (!targetname.is_empty() && self.skin_targets.contains(&js_trim(targetname).to_lowercase())));
        let n = parse_int(skin);
        let skin = if dynamic { None } else { Some(n.filter(|&n| n >= 0).unwrap_or(0) as i32) };
        self.add_model(model, skin);
    }

    /// Classify the key-values of one entity; its model waits until every Skin input of the map is known.
    fn finish_entity(&mut self, ent: usize, pairs: &[(String, String)], mut inst: Option<&mut InstanceCtx>) -> Result<(), String> {
        for (key, value) in pairs {
            match key.as_str() {
                "classname" => self.ents[ent].cls = slice_utf16(&clean(value).to_lowercase(), 80),
                "id" | "hammerid" => {
                    if self.ents[ent].id.is_empty() {
                        self.ents[ent].id = slice_utf16(&clean(value), 20);
                    }
                }
                "origin" => self.ents[ent].origin = slice_utf16(&clean(value), 60),
                "targetname" => self.ents[ent].name = slice_utf16(&clean(value), 80),
                _ => {}
            }
        }
        let (mut model, mut skin) = (String::new(), String::new());
        for (key, value) in pairs {
            self.cur_ref = Some(Ref::Entity(ent));
            if key == "file" && ends_with_ci(value, ".vmf") {
                if let Some(ctx) = inst.as_deref_mut() {
                    self.on_instance(value, ctx)?;
                    continue;
                }
            }
            if key == "model" && ends_with_ci(js_trim(value), ".mdl") {
                model = value.clone(); // needs the skin: see flush_entity_models
                continue;
            }
            if key == "skin" {
                skin = value.clone();
            }
            self.classify(key, value);
        }
        self.cur_ref = None;
        if !model.is_empty() {
            self.pending_models.push(PendingModel { ent, model, skin });
        }
        Ok(())
    }

    fn on_instance(&mut self, value: &str, ctx: &mut InstanceCtx) -> Result<(), String> {
        match self.find_instance(value, ctx.vmf_dir) {
            Some(inst) => {
                self.stats.instances += 1;
                self.load_vmf(&inst, ctx.depth + 1, ctx.seen)
            }
            None => {
                self.warn("warn.instanceNotFound", &[("file", value)]);
                Ok(())
            }
        }
    }

    fn flush_entity_models(&mut self) {
        for p in std::mem::take(&mut self.pending_models) {
            self.cur_ref = Some(Ref::Entity(p.ent));
            let (cls, name) = (self.ents[p.ent].cls.clone(), self.ents[p.ent].name.clone());
            self.add_entity_model(&cls, &p.model, &p.skin, &name);
        }
        self.cur_ref = None;
    }

    fn load_vmf(&mut self, file: &Path, depth: usize, seen: &mut HashSet<String>) -> Result<(), String> {
        let abs = resolve_path(file);
        let k = abs.to_string_lossy().to_lowercase();
        if seen.contains(&k) || depth > 16 {
            return Ok(());
        }
        seen.insert(k);
        let content = String::from_utf8_lossy(&fs::read(&abs).map_err(|e| format!("{e}, open '{}'", abs.display()))?).into_owned();
        self.scan_skin_inputs(&content);
        let vmf_dir = abs.parent().map(Path::to_path_buf).unwrap_or_default();
        let base_name = abs.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut stack: Vec<String> = Vec::new();
        let mut pending_name = String::new();
        let mut ent: Option<VmfEnt> = None;
        let mut solid_id = String::new();
        for_each_line(&content, |l| {
            let Some(line) = parse_line(l) else { return Ok(()) };
            match line {
                Line::Pair(key, value) => {
                    let key = key.to_lowercase();
                    if let Some(e) = &mut ent {
                        if stack.len() == e.depth {
                            e.pairs.push((key, value.to_string())); // own key of an entity / the world
                            return Ok(());
                        }
                    }
                    let block = stack.last().map(String::as_str);
                    if block == Some("solid") && key == "id" {
                        solid_id = value.to_string();
                        return Ok(());
                    }
                    let ent_idx = ent.as_ref().map(|e| e.ent);
                    self.cur_ref = if block == Some("side") && key == "material" { Some(Ref::Brush { id: Rc::from(solid_id.as_str()), ent: ent_idx }) } else { ent_idx.map(Ref::Entity) };
                    self.classify(&key, value);
                    self.cur_ref = None;
                }
                Line::Name(name, brace) => {
                    pending_name = name.to_lowercase();
                    if brace {
                        self.open_block(&mut stack, &mut pending_name, &mut ent, depth, &base_name);
                    }
                }
                Line::Open => self.open_block(&mut stack, &mut pending_name, &mut ent, depth, &base_name),
                Line::Close => {
                    let closed = stack.pop();
                    if closed.as_deref() == Some("solid") {
                        solid_id.clear();
                    }
                    if ent.as_ref().is_some_and(|e| stack.len() < e.depth) {
                        let done = ent.take().unwrap();
                        let mut ctx = InstanceCtx { vmf_dir: &vmf_dir, depth, seen: &mut *seen };
                        self.finish_entity(done.ent, &done.pairs, Some(&mut ctx))?;
                    }
                }
            }
            Ok(())
        })?;
        if depth == 0 {
            self.flush_entity_models();
        }
        Ok(())
    }

    fn open_block(&mut self, stack: &mut Vec<String>, pending_name: &mut String, ent: &mut Option<VmfEnt>, depth: usize, base_name: &str) {
        stack.push(std::mem::take(pending_name));
        let top = stack.last().map(String::as_str);
        if ent.is_none() && (top == Some("entity") || top == Some("world")) {
            let idx = self.new_entity(if top == Some("world") { "worldspawn" } else { "" }, (depth > 0).then(|| base_name.to_string()));
            *ent = Some(VmfEnt { depth: stack.len(), pairs: Vec::new(), ent: idx });
        }
    }

    fn find_instance(&self, value: &str, vmf_dir: &Path) -> Option<PathBuf> {
        let rel = value.replace('\\', "/");
        let base = self.gamepath.parent().map(Path::to_path_buf).unwrap_or_default();
        [vmf_dir.join(&rel), self.gamepath.join("maps").join(&rel), self.gamepath.join("mapsrc").join(&rel), self.gamepath.join(&rel), base.join("sdk_content").join("maps").join(&rel)]
            .into_iter()
            .find(|p| is_file(p))
    }

    // ---------- BSP ----------

    fn open_bsp(&mut self) {
        if self.bsp_path.is_none() {
            self.bsp_path = self.resolve_loose(&format!("maps/{}.bsp", self.mapname));
        }
        let Some(path) = self.bsp_path.clone() else { return };
        let opened = Bsp::open(&path).and_then(|b| b.pak().map(|p| (b, p)));
        match opened {
            Ok((b, p)) => {
                self.bsp = Some(b);
                self.pak = Some(p);
            }
            Err(e) => {
                self.warn("warn.cannotRead", &[("file", &path.to_string_lossy()), ("error", &e)]);
                self.bsp = None;
                self.pak = None;
            }
        }
    }

    /// Like resolve() but never goes through the workshop (used before the index is needed).
    fn resolve_loose(&self, rel: &str) -> Option<PathBuf> {
        let key = norm(rel);
        if !is_safe_rel(&key) {
            return None;
        }
        self.search_paths.iter().map(|sp| sp.join(&key)).find(|p| is_file(p))
    }

    fn load_bsp(&mut self) -> Result<(), String> {
        let Some(bsp) = self.bsp.take() else { return Ok(()) };
        let r = self.load_bsp_from(&bsp);
        self.bsp = Some(bsp);
        r
    }

    fn load_bsp_from(&mut self, bsp: &Bsp) -> Result<(), String> {
        let before_materials = self.material_queue.len();
        let (before_models, before_sounds) = (self.models.len(), self.waves.len() + self.sound_scripts.len());
        self.scan_skin_inputs(bsp.entity_text()?);
        for pairs in bsp.entities()? {
            let e = self.new_entity("", None);
            self.finish_entity(e, &pairs, None)?;
        }
        self.flush_entity_models();
        self.cur_ref = Some(Ref::Bsp(BspWhat::TexData));
        for name in bsp.texdata_strings()? {
            self.add_material(&name, false);
        }
        self.cur_ref = Some(Ref::Bsp(BspWhat::StaticProps));
        for (model, skins) in bsp.static_props()? {
            if skins.is_empty() {
                self.add_model(&model, Some(0));
            }
            for s in skins {
                self.add_model(&model, Some(s));
            }
        }
        self.cur_ref = Some(Ref::Bsp(BspWhat::Pak));
        let pak_names: Vec<String> = self.pak.as_ref().map(|p| p.names().filter(|n| n.starts_with("materials/") && n.ends_with(".vmt")).map(String::from).collect()).unwrap_or_default();
        for name in pak_names {
            self.add_material(&name, false);
        }
        self.cur_ref = None;
        let only_materials = self.material_queue[before_materials..].iter().filter(|(m, _)| !m.starts_with("maps/")).count();
        let bsp_path = self.bsp_path.clone().unwrap_or_default();
        let has_vmf = self.vmf_path.is_some();
        let only = has_vmf.then(|| OnlyInBsp { materials: only_materials as u64, models: (self.models.len() - before_models) as u64, sounds: (self.waves.len() + self.sound_scripts.len() - before_sounds) as u64 });
        let older = match &self.vmf_path {
            Some(v) => {
                let m = |p: &Path| fs::metadata(p).map(|m| mtime_ms(&m)).map_err(|e| e.to_string());
                m(&bsp_path)? < m(v)?
            }
            None => false,
        };
        self.bsp_info = Some(BspInfo {
            file: bsp_path.to_string_lossy().into_owned(),
            version: bsp.version,
            compressed: bsp.is_compressed()?,
            pak_files: self.pak.as_ref().map_or(0, |p| p.size()) as u64,
            only_in_bsp: only.clone(),
            older_than_vmf: older,
        });
        if let Some(d) = only {
            if d.materials > 0 || d.models > 0 || d.sounds > 0 {
                self.note("note.bspOnly", &[("materials", &d.materials.to_string()), ("models", &d.models.to_string()), ("sounds", &d.sounds.to_string())]);
            }
        }
        self.check_bsp(bsp);
        if older {
            self.note("note.bspOlder", &[]);
        }
        Ok(())
    }

    /// What is easily forgotten between the compile and the publication, and that only shows once in game.
    fn check_bsp(&mut self, bsp: &Bsp) {
        let empty = |i: usize| bsp.lumps[i].len <= 0;
        if empty(LUMP_LIGHTING) && empty(LUMP_LIGHTING_HDR) {
            self.note("note.noLighting", &[]);
        }
        // buildcubemaps stores the cubemaps in the pakfile under the name the map had then, and the game looks under its current one
        // (a damaged lump only costs this check, not the analysis)
        let needed: HashSet<String> = bsp.cubemap_names().unwrap_or_default().into_iter().collect();
        let mut built: BTreeMap<&str, HashSet<&str>> = BTreeMap::new();
        let names: Vec<&str> = self.pak.iter().flat_map(|p| p.names()).collect();
        for n in &names {
            if let Some((_, [dir, cube])) = cubemap_re().captures(n).map(|c| c.extract()) {
                if needed.contains(cube) {
                    built.entry(dir).or_default().insert(cube);
                }
            }
        }
        if built.is_empty() {
            if !needed.is_empty() {
                self.note("note.noCubemaps", &[]);
            }
            return;
        }
        let present = built.remove(self.mapname.as_str()).unwrap_or_default();
        let lacking = |cubes: &HashSet<&str>| cubes.iter().filter(|c| !present.contains(*c)).count();
        // renamed more than once: the name that has the most of what is missing
        let Some((old, cubes)) = built.iter().max_by_key(|(_, cubes)| lacking(cubes)).filter(|(_, cubes)| lacking(cubes) > 0) else { return };
        let (from, to) = (format!("materials/maps/{old}/"), format!("materials/maps/{}/", self.mapname));
        let has: HashSet<&str> = names.iter().copied().collect();
        self.cubemap_copies = names
            .iter()
            .filter_map(|n| {
                let file = n.strip_prefix(&from)?;
                let cube = file.strip_suffix(".vtf")?;
                let cube = cube.strip_suffix(".hdr").unwrap_or(cube);
                let second = format!("{to}{file}");
                (cube == "cubemapdefault" || cubes.contains(cube)).then_some(())?;
                (!has.contains(second.as_str())).then(|| (n.to_string(), second))
            })
            .collect();
        self.cubemap_old = old.to_string();
    }

    // ---------- classification ----------

    fn classify(&mut self, key: &str, value: &str) {
        let v = js_trim(value);
        if v.is_empty() {
            return;
        }
        match key {
            "skyname" => return self.add_skybox(v),
            "effect_name" => return self.add_effect(v),
            "soundscape" => return self.add_soundscape(v),
            "code" => return self.scan_text(v), // lua_run
            _ => {}
        }
        let ext = extname(v).to_lowercase();
        match ext.as_str() {
            ".mdl" => return self.add_model(v, None),
            ".vmt" | ".spr" => return self.add_material(v, false),
            ".vtf" => return self.add_texture(v),
            ".pcf" => return self.add_pcf(v),
            ".vcd" => {
                let scenes = v.len() > 6 && v.is_char_boundary(6) && v[..6].eq_ignore_ascii_case("scenes") && matches!(v.as_bytes()[6], b'/' | b'\\');
                return self.add_file(&if scenes { v.to_string() } else { format!("scenes/{v}") }, false);
            }
            e if is_audio_ext(e) => return self.add_wave(v),
            _ => {}
        }
        if key == "detailvbsp" && norm_cow(v) == "detail.vbsp" {
            return; // stock default
        }
        if matches!(ext.as_str(), ".raw" | ".txt" | ".vbsp" | ".nut") {
            return self.add_file(v, !vmf_file_keys().contains(key));
        }
        if vmf_material_keys().contains(key) {
            return self.add_material(v, false);
        }
        if vmf_texture_keys().contains(key) {
            self.add_texture(v);
            return self.add_material(v, true);
        }
        if vmf_sound_keys().contains(key) {
            return self.add_soundscript(v);
        }
        // I/O connections: "target,Input,parameter,delay,refire" (',' or ESC separated) may carry an asset path
        if v.contains([',', '\x1b']) {
            for part in v.split([',', '\x1b']) {
                let p = js_trim(part);
                if [".mdl", ".vmt", ".vtf", ".wav", ".mp3", ".ogg", ".pcf"].iter().any(|e| ends_with_ci(p, e)) {
                    self.classify("", p);
                }
            }
        }
    }

    fn scan_text(&mut self, text: &str) {
        for m in asset_in_text().find_iter(text) {
            self.classify("", m.as_str());
        }
    }

    // ---------- materials / textures ----------

    fn clean_material_name(&mut self, v: &str, exts: &[&str]) -> Option<String> {
        let n = norm_cow(v);
        let mut m: &str = n.strip_prefix("materials/").unwrap_or(&n);
        for e in exts {
            if let Some(s) = m.strip_suffix(e) {
                m = s;
                break;
            }
        }
        if m.is_empty() || !has_letter(m) || m.starts_with("_rt_") || m == "env_cubemap" {
            return None;
        }
        if !K::is_safe(m) {
            self.unsafe_paths.add(&format!("materials/{m}")); // reported, never silently dropped
            return None;
        }
        Some(m.to_string())
    }

    fn add_material(&mut self, v: &str, optional: bool) {
        if !self.extract.materials {
            return;
        }
        let Some(m) = self.clean_material_name(v, &[".vmt", ".spr", ".vtf"]) else { return };
        self.add_ref(&format!("materials/{m}.vmt"));
        if self.materials.contains(&m) {
            return;
        }
        self.materials.insert(m.clone());
        self.material_queue.push((m, optional));
    }

    fn process_material(&mut self, m: &str, optional: bool) {
        let rel = format!("materials/{m}.vmt");
        if !self.copy(&rel, optional) {
            return;
        }
        if self.copied.has(&rel) {
            self.stats.materials += 1;
        }
        let nodes = self.read(&rel).and_then(|t| kv::parse(&t).ok());
        let Some(nodes) = nodes else {
            self.warn("warn.vmtParse", &[("file", &rel)]);
            return;
        };
        self.set_ref_str(&rel);
        for (key, values) in kv::flatten(&nodes) {
            let after = &key[key.rfind('?').map_or(0, |i| i + 1)..]; // "srgb?$basetexture", "hdr?$envmap": conditional keys
            let k = after.strip_prefix(['$', '%']).unwrap_or(after);
            if vmt_texture_keys().contains(k) {
                for val in &values {
                    self.add_texture(val);
                    if BUMP_KEYS.contains(&k) {
                        if let Some(t) = self.clean_material_name(val, &TEXTURE_EXTS) {
                            self.normal_maps.add(&format!("materials/{t}.vtf"));
                        }
                    }
                }
            } else if vmt_material_keys().contains(k) {
                for val in &values {
                    self.add_material(val, false);
                }
            }
        }
        self.cur_ref = None;
    }

    fn add_texture(&mut self, v: &str) {
        if !self.extract.materials {
            return;
        }
        let Some(t) = self.clean_material_name(v, &TEXTURE_EXTS) else { return };
        let vtf = format!("materials/{t}.vtf");
        self.add_ref(&vtf);
        if self.textures.contains(&t) {
            return;
        }
        self.textures.insert(t.clone());
        if self.copy(&vtf, false) && self.copied.has(&vtf) {
            self.stats.textures += 1;
        }
        self.copy(&format!("materials/{t}.hdr.vtf"), true);
    }

    fn add_skybox(&mut self, name: &str) {
        let n = norm(name);
        if n.is_empty() {
            return;
        }
        if !K::is_safe(&n) {
            self.unsafe_paths.add(&format!("materials/skybox/{n}"));
            return;
        }
        for side in SKY_SIDES {
            self.add_material(&format!("skybox/{n}{side}"), false);
            self.add_material(&format!("skybox/{n}_hdr{side}"), true);
        }
    }

    // ---------- models ----------

    /// `skin`: skin index used by this reference; None = unknown (keep every skin)
    fn add_model(&mut self, v: &str, skin: Option<i32>) {
        if !self.extract.models {
            return;
        }
        let m = norm_cow(v);
        if !m.ends_with(".mdl") {
            return;
        }
        if !K::is_safe(&m) {
            self.unsafe_paths.add(&m);
            return;
        }
        self.add_ref(&m);
        let before: i64 = match self.model_skins.get(&*m) {
            Some(SkinSet::All) => -1,
            Some(SkinSet::Some(s)) => s.len() as i64,
            None => 0,
        };
        let all = skin.is_none_or(|s| s < 0) || self.all_skins;
        let entry = self.model_skins.entry(m.to_string()).or_insert_with(|| SkinSet::Some(BTreeSet::new()));
        if all {
            *entry = SkinSet::All;
        } else if let (SkinSet::Some(set), Some(s)) = (&mut *entry, skin) {
            set.insert(s);
        }
        let grew = match entry {
            SkinSet::All => before != -1,
            SkinSet::Some(s) => s.len() as i64 != before,
        };
        if self.models.insert(m.to_string()) {
            self.model_queue.push(m.to_string());
        } else if grew && self.model_done.contains(&*m) {
            self.model_queue.push(m.to_string()); // wider skin set: look at the materials again
        }
    }

    fn process_model(&mut self, m: &str) {
        let first = self.model_done.insert(m.to_string());
        if !self.copy(m, false) {
            return;
        }
        let base = &m[..m.len() - 4];
        if first {
            if self.copied.has(m) {
                self.stats.models += 1;
            }
            for ext in MODEL_VARIANTS {
                self.copy(&format!("{base}{ext}"), true);
            }
            let have = |s: &Scraper, ext: &str| {
                let k = format!("{base}{ext}");
                s.copied.has(&k) || s.in_bsp.contains(&k) || s.excluded.contains(&k)
            };
            if !have(self, ".dx90.vtx") {
                for alt in [".vtx", ".dx80.vtx", ".sw.vtx"] {
                    if self.copy(&format!("{base}{alt}"), true) {
                        break;
                    }
                }
            }
            let any_vtx = [".dx90.vtx", ".vtx", ".dx80.vtx", ".sw.vtx"].iter().any(|e| have(self, e));
            if !have(self, ".vvd") || !any_vtx {
                self.incomplete_models.push(m.to_string());
            }
        }

        let info = match self.read_buffer(m) {
            Some(buf) => parse_mdl(&buf),
            None => {
                self.warn("warn.cannotRead", &[("file", m), ("error", "cannot read the file")]);
                return;
            }
        };
        let Some(info) = info else {
            if first {
                self.warn("warn.mdlOld", &[("file", m)]);
            }
            return;
        };

        self.set_ref_str(m);
        for inc in &info.include_models {
            let lower = inc.len() >= 7 && inc.is_char_boundary(7) && inc[..7].eq_ignore_ascii_case("models/");
            self.add_model(&if lower { inc.clone() } else { format!("models/{inc}") }, None);
        }
        if first && !info.keyvalues.is_empty() {
            self.scan_text(&info.keyvalues); // gib / break models and sounds declared in $keyvalues
        }
        if self.extract.materials {
            let all_idx: Vec<i32> = (0..info.skins.len() as i32).collect();
            let used: Option<Vec<i32>> = match self.model_skins.get(m) {
                Some(SkinSet::Some(s)) => Some(s.iter().copied().collect()),
                _ => None,
            };
            // unknown skin (it can change in game): every skin family, but still only the slots the meshes use
            let mut keep = if self.all_skins { None } else { textures_for_skins(&info, Some(used.as_deref().unwrap_or(&all_idx))) };
            let dirs: Vec<&str> = if info.texture_dirs.is_empty() { vec![""] } else { info.texture_dirs.iter().map(String::as_str).collect() };
            if let (true, Some(keep)) = (first, keep.as_mut()) {
                // materials the lower LODs swap in are not in any skin row
                if let Some(vtx) = self.read_buffer(&format!("{base}.dx90.vtx")) {
                    for name in vtx_replacement_materials(&vtx) {
                        let want = basename(&norm_cow(&name)).to_string();
                        if let Some(idx) = info.textures.iter().position(|x| x.to_lowercase() == want) {
                            keep.insert(idx);
                        }
                    }
                }
            }
            for (i, tex) in info.textures.iter().enumerate() {
                if tex.is_empty() {
                    continue;
                }
                if keep.as_ref().is_some_and(|k| !k.contains(&i)) {
                    if first {
                        self.stats.skin_pruned += 1;
                    }
                    continue;
                }
                let mut candidates: Vec<String> = Vec::new();
                for d in &dirs {
                    let c = norm(&format!("{d}/{tex}"));
                    if !candidates.contains(&c) {
                        candidates.push(c);
                    }
                }
                let c = norm(tex);
                if !candidates.contains(&c) {
                    candidates.push(c);
                }
                let mut found = None;
                for c in &candidates {
                    if self.exists(&format!("materials/{c}.vmt")) {
                        found = Some(c.clone());
                        break;
                    }
                }
                if found.is_none() {
                    found = candidates.iter().find(|c| self.is_stock(&format!("materials/{c}.vmt"))).cloned();
                }
                let found = found.unwrap_or_else(|| candidates[0].clone());
                self.add_material(&found, false);
            }
        }
        self.cur_ref = None;
    }

    // ---------- sounds ----------

    fn add_wave(&mut self, v: &str) {
        if !self.extract.sounds {
            return;
        }
        let n = norm_cow(v);
        let s = n.trim_start_matches(|c: char| !matches!(c, 'a'..='z' | '0'..='9' | '_' | '/' | '.')); // strip ^*#@)( ... prefixes
        let s = s.strip_prefix("sound/").unwrap_or(s);
        if s.is_empty() || !is_audio_ext(extname(s)) {
            return;
        }
        self.add_ref(&format!("sound/{s}"));
        self.waves.add(s);
    }

    fn add_soundscript(&mut self, v: &str) {
        if !self.extract.sounds {
            return;
        }
        let s = js_trim(v);
        if s.is_empty() || s.bytes().all(|c| c.is_ascii_digit() || c == b'.' || c == b'-') {
            return;
        }
        if is_audio_ext(&extname(s).to_lowercase()) {
            return self.add_wave(s);
        }
        if !s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-')) {
            return; // free text (game_text "message", etc.)
        }
        let low = s.to_lowercase();
        self.add_ref(&format!("soundscript:{low}"));
        self.sound_scripts.add(&low);
    }

    fn add_soundscape(&mut self, v: &str) {
        if !self.extract.sounds {
            return;
        }
        let s = js_trim(&clean(v)).to_lowercase(); // printed in the console and the reports: no terminal escape sequences
        if s.is_empty() {
            return;
        }
        self.add_ref(&format!("soundscape:{s}"));
        self.soundscapes.add(&s);
    }

    fn build_soundscript_index(&mut self) -> HashMap<String, (String, Vec<String>)> {
        let mut index: HashMap<String, (String, Vec<String>)> = HashMap::new();
        let mut files = OSet::new();
        files.add(&format!("maps/{}_level_sounds.txt", self.mapname));
        for f in self.list_files("scripts", |k| k.starts_with("game_sounds") && k.ends_with(".txt")) {
            files.add(&f);
        }
        if let Some(manifest) = self.read("scripts/game_sounds_manifest.txt").filter(|m| !m.is_empty()) {
            if let Ok(nodes) = kv::parse(&manifest) {
                kv::walk(&nodes, &mut |n| {
                    if n.key == "precache_file" && !n.value.is_empty() {
                        files.add(&norm(&n.value));
                    }
                });
            }
        }
        for f in files.to_vec() {
            let Some(text) = self.read(&f).filter(|t| !t.is_empty()) else { continue };
            let Ok(nodes) = kv::parse(&text) else { continue };
            for n in &nodes {
                let Some(children) = &n.children else { continue };
                if index.contains_key(&n.key) {
                    continue;
                }
                let mut waves = Vec::new();
                kv::walk(children, &mut |w| {
                    if w.key == "wave" && !w.value.is_empty() {
                        waves.push(w.value.clone());
                    }
                });
                index.insert(n.key.clone(), (f.clone(), waves));
            }
        }
        index
    }

    fn resolve_soundscripts(&mut self) {
        if self.sound_scripts.is_empty() {
            return;
        }
        let index = self.build_soundscript_index();
        let level_sounds = format!("maps/{}_level_sounds.txt", self.mapname);
        for name in self.sound_scripts.to_vec() {
            let Some((file, waves)) = index.get(&name) else {
                if self.is_stock_name("soundscript", &name) {
                    self.missing.set(&format!("soundscript:{name}"), MissingKind::Stock);
                } else {
                    self.unresolved.soundscripts.push(name);
                }
                continue;
            };
            self.set_ref_str(&format!("soundscript:{name}"));
            for w in waves {
                self.add_wave(w);
            }
            if *file != level_sounds {
                self.add_file(file, true);
                let map = self.mapname.clone();
                self.note("note.soundscriptFile", &[("name", &name), ("file", file), ("map", &map)]);
            }
        }
        self.cur_ref = None;
    }

    #[allow(clippy::type_complexity)]
    fn build_soundscape_index(&mut self) -> HashMap<String, (String, Vec<String>, Vec<String>)> {
        let mut index: HashMap<String, (String, Vec<String>, Vec<String>)> = HashMap::new();
        let mut files = self.list_files("scripts", |k| k.starts_with("soundscapes") && k.ends_with(".txt"));
        let own = format!("scripts/soundscapes_{}.txt", self.mapname);
        if self.pak.as_ref().is_some_and(|p| p.has(&own)) && !files.contains(&own) {
            files.insert(0, own);
        }
        for f in files {
            if f.ends_with("soundscapes_manifest.txt") {
                continue;
            }
            let Some(text) = self.read(&f).filter(|t| !t.is_empty()) else { continue };
            let Ok(nodes) = kv::parse(&text) else { continue };
            for n in &nodes {
                let Some(children) = &n.children else { continue };
                if index.contains_key(&n.key) {
                    continue;
                }
                let (mut waves, mut subs) = (Vec::new(), Vec::new());
                kv::walk(children, &mut |w| {
                    if w.key == "wave" && !w.value.is_empty() {
                        waves.push(w.value.clone());
                    }
                    if w.key == "playsoundscape" {
                        if let Some(c) = &w.children {
                            for c in c.iter().filter(|c| c.key == "name" && !c.value.is_empty()) {
                                subs.push(c.value.to_lowercase());
                            }
                        }
                    }
                });
                index.insert(n.key.clone(), (f.clone(), waves, subs));
            }
        }
        index
    }

    fn resolve_soundscapes(&mut self) {
        if self.soundscapes.is_empty() {
            return;
        }
        let index = self.build_soundscape_index();
        let map_file = format!("scripts/soundscapes_{}.txt", self.mapname);
        let mut visited: HashSet<String> = HashSet::new();
        // The JS recursed; an explicit stack gives the same order without a depth limit a hostile chain of soundscapes could hit.
        for root in self.soundscapes.to_vec() {
            let mut stack: Vec<(String, usize)> = vec![(root, usize::MAX)];
            while let Some((name, next)) = stack.pop() {
                if next == usize::MAX {
                    if !visited.insert(name.clone()) {
                        continue;
                    }
                    let Some((file, waves, _)) = index.get(&name) else {
                        if self.is_stock_name("soundscape", &name) {
                            self.missing.set(&format!("soundscape:{name}"), MissingKind::Stock);
                        } else {
                            self.unresolved.soundscapes.push(name);
                        }
                        continue;
                    };
                    self.set_ref_str(&format!("soundscape:{name}"));
                    for w in waves {
                        self.add_wave(w);
                    }
                    if *file != map_file {
                        self.add_file(file, true);
                        self.note("note.soundscapeFile", &[("name", &name), ("file", file), ("mapFile", &map_file)]);
                    }
                    stack.push((name, 0));
                    continue;
                }
                let subs = &index[&name].2;
                let Some(s) = subs.get(next) else { continue };
                self.set_ref_str(&format!("soundscape:{name}"));
                self.add_ref(&format!("soundscape:{s}"));
                stack.push((name.clone(), next + 1));
                stack.push((s.clone(), usize::MAX));
            }
        }
        self.cur_ref = None;
    }

    // ---------- particles ----------

    fn add_effect(&mut self, v: &str) {
        if !self.extract.others {
            return;
        }
        let n = js_trim(&clean(v)).to_lowercase();
        if n.is_empty() {
            return;
        }
        self.add_ref(&format!("effect:{n}"));
        self.effects.add(&n);
    }

    fn add_pcf(&mut self, v: &str) {
        if !self.extract.others {
            return;
        }
        let p = norm_cow(v);
        if !p.ends_with(".pcf") {
            return;
        }
        let key = if p.starts_with("particles/") { p.to_string() } else { format!("particles/{p}") };
        self.add_ref(&key);
        self.pcfs.add(&key);
        // reached through one particle effect -> only that system matters; listed by a manifest / a key -> the whole file
        let effect = match &self.cur_ref {
            Some(Ref::Str(s)) => s.strip_prefix("effect:").map(String::from),
            _ => None,
        };
        match effect {
            Some(e) => {
                if !self.pcf_effects.has(&key) {
                    self.pcf_effects.set(&key, OSet::new());
                }
                self.pcf_effects.get_mut(&key).unwrap().add(&e);
            }
            None => {
                self.pcf_whole.insert(key);
            }
        }
    }

    fn read_manifest_pcfs(&mut self, rel: &str) -> Option<OSet> {
        let text = self.read(rel).filter(|t| !t.is_empty())?;
        let mut set = OSet::new();
        if let Ok(nodes) = kv::parse(&text) {
            kv::walk(&nodes, &mut |n| {
                if n.key == "file" && !n.value.is_empty() {
                    let f = norm(&n.value);
                    set.add(f.strip_prefix('!').unwrap_or(&f));
                }
            });
        }
        Some(set)
    }

    fn process_particles(&mut self) {
        let map_manifest = format!("maps/{}_particles.txt", self.mapname);
        let map_pcfs = self.read_manifest_pcfs(&map_manifest);
        let global_pcfs = self.read_manifest_pcfs("particles/particles_manifest.txt").unwrap_or_default();
        if let Some(mp) = &map_pcfs {
            self.cur_ref = Some(Ref::Map);
            self.add_file(&map_manifest, false);
            self.pack_list.add(&map_manifest);
            self.set_ref_str(&map_manifest);
            for p in mp.to_vec() {
                self.add_pcf(&p);
            }
            self.cur_ref = None;
        }

        if !self.effects.is_empty() {
            let mut pool = OSet::new();
            for p in map_pcfs.iter().flat_map(|m| m.iter()) {
                pool.add(p);
            }
            for p in self.list_files("particles", |k| k.ends_with(".pcf")) {
                pool.add(&p);
            }
            let pool = pool.to_vec();
            let mut cache: HashMap<String, Option<String>> = HashMap::new();
            for eff in self.effects.to_vec() {
                let needle = format!("\0{eff}\0");
                let mut pcf = None;
                for p in &pool {
                    if !cache.contains_key(p) {
                        let t = self.read_latin1(p).filter(|t| !t.is_empty()).map(|t| js_lower_latin1(&t));
                        cache.insert(p.clone(), t);
                    }
                    if cache[p].as_ref().is_some_and(|t| t.contains(&needle)) {
                        pcf = Some(p.clone());
                        break;
                    }
                }
                let Some(pcf) = pcf else {
                    if self.is_stock_name("effect", &eff) {
                        self.missing.set(&format!("effect:{eff}"), MissingKind::Stock);
                    } else {
                        self.unresolved.effects.push(eff);
                    }
                    continue;
                };
                if global_pcfs.has(&pcf) && !map_pcfs.as_ref().is_some_and(|m| m.has(&pcf)) {
                    continue; // stock effect, precached by default
                }
                self.set_ref_str(&format!("effect:{eff}"));
                self.add_pcf(&pcf);
                self.cur_ref = None;
                if map_pcfs.as_ref().is_some_and(|m| !m.has(&pcf)) {
                    self.note("note.particleNotListed", &[("effect", &eff), ("pcf", &pcf), ("manifest", &map_manifest)]);
                }
            }
        }

        let mut copied_pcfs: Vec<String> = Vec::new();
        for pcf in self.pcfs.to_vec() {
            if global_pcfs.has(&pcf) && self.is_stock_loose(&pcf) {
                continue; // shipped with the game
            }
            if !self.copy(&pcf, false) {
                continue;
            }
            self.stats.particles += 1;
            copied_pcfs.push(pcf.clone());
            // A .pcf holds dozens of particle systems: follow only the ones the map uses (and their children) when we know them.
            let Some(raw) = self.read_buffer(&pcf) else { continue };
            let wanted = if self.pcf_whole.contains(&pcf) { None } else { self.pcf_effects.get(&pcf).map(OSet::to_vec) };
            let parsed = wanted.as_ref().and_then(|_| parse_pcf(&raw));
            let text = match (&parsed, &wanted) {
                (Some(p), Some(w)) => strings_of(p, w).join("\n"),
                _ => latin1(&raw),
            };
            if let (Some(_), Some(w)) = (&parsed, &wanted) {
                self.stats.pcf_systems += w.len() as u64;
            }
            self.set_ref_str(&pcf);
            for m in vmt_or_mdl_in_text().captures_iter(&text) {
                if m[1].eq_ignore_ascii_case("vmt") {
                    self.add_material(&m[0], false);
                } else {
                    self.add_model(&m[0], None);
                }
            }
            self.cur_ref = None;
        }

        // No per-map manifest: generate one so the custom particle files get precached.
        if map_pcfs.is_none() && !copied_pcfs.is_empty() {
            let body: String = copied_pcfs.iter().map(|p| format!("\t\"file\"\t\"{p}\"\n")).collect();
            let content = format!("particles_manifest\n{{\n{body}}}\n");
            self.generated.set(&map_manifest, Generated { abs: self.output_dir.join(&map_manifest), content });
            self.copied.add(&map_manifest);
            self.stats.files += 1;
            self.pack_list.add(&map_manifest);
            self.note("note.manifestGenerated", &[("manifest", &map_manifest), ("pcfs", &copied_pcfs.join(", "))]);
        }
    }

    /// Heuristic: a file listed in the global particles manifest that lives in the game dir itself is stock.
    fn is_stock_loose(&mut self, rel: &str) -> bool {
        let Some(i) = self.resolve(rel) else { return false };
        let low = self.resolved[i as usize].path.to_string_lossy().to_lowercase();
        let sep = std::path::MAIN_SEPARATOR;
        let game = format!("{}{}", self.gamepath.to_string_lossy().to_lowercase(), sep);
        low.starts_with(&game) && !low.contains(&format!("{sep}addons{sep}")) && !low.contains(&format!("{sep}download{sep}"))
    }

    // ---------- other files ----------

    fn add_file(&mut self, v: &str, optional: bool) {
        let f = norm_cow(v);
        if f.is_empty() || f.contains("..") {
            return;
        }
        self.add_ref(&f);
        let new = match self.files.get(&f) {
            None => optional,
            Some(&prev) => prev && optional,
        };
        self.files.set(&f, new);
    }

    fn process_map_files(&mut self) {
        let m = self.mapname.clone();
        let mut optional_files = vec![
            format!("maps/{m}.nav"),
            format!("maps/{m}.ain"),
            format!("maps/graphs/{m}.ain"),
            format!("maps/thumb/{m}.png"),
            format!("maps/{m}.txt"),
            format!("maps/{m}_commentary.txt"),
            format!("resource/overviews/{m}.txt"),
            format!("materials/vgui/maps/menu_thumb_{m}.vmt"),
            format!("materials/vgui/maps/menu_thumb_{m}.vtf"),
        ];
        let prefix = format!("{m}_l_");
        optional_files.extend(self.list_files("maps", |k| {
            k.strip_prefix(&prefix).and_then(|r| r.strip_suffix(".lmp")).is_some_and(|d| !d.is_empty() && d.bytes().all(|c| c.is_ascii_digit()))
        }));
        for f in optional_files {
            self.copy(&f, true);
        }
        for f in [format!("maps/{m}_level_sounds.txt"), format!("scripts/soundscapes_{m}.txt")] {
            if self.copy(&f, true) && self.copied.has(&f) {
                self.pack_list.add(&f);
            }
        }
    }

    // ---------- main ----------

    fn drain(&mut self) {
        let (mut mi, mut ti) = (0, 0);
        while mi < self.model_queue.len() || ti < self.material_queue.len() {
            while mi < self.model_queue.len() {
                let m = self.model_queue[mi].clone();
                mi += 1;
                self.process_model(&m);
            }
            while ti < self.material_queue.len() {
                let (m, o) = self.material_queue[ti].clone();
                ti += 1;
                self.process_material(&m, o);
            }
        }
    }

    /// Step 1: work out everything the map needs. Nothing is written. `fmt` formats byte counts for error messages.
    pub fn plan(&mut self, fmt: &dyn Fn(u64) -> String) -> Result<PlanInfo, String> {
        let t0 = Instant::now();
        let r = self.plan_inner(fmt);
        self.phase(None);
        self.bsp = None;
        if let Some(w) = &mut self.workshop {
            w.close();
        }
        self.ms += t0.elapsed().as_millis() as u64;
        r?;
        self.planned = true;
        Ok(self.plan_info.clone().unwrap())
    }

    fn plan_inner(&mut self, fmt: &dyn Fn(u64) -> String) -> Result<(), String> {
        if let Some(v) = &self.vmf_path {
            if !is_file(v) {
                return Err(self.t.t("error.vmfNotFound", &[("file", &v.to_string_lossy())]));
            }
        }
        if let Some(b) = &self.bsp_path {
            if !is_file(b) {
                return Err(self.t.t("error.bspNotFound", &[("file", &b.to_string_lossy())]));
            }
        }
        if !is_dir(&self.gamepath.join("materials")) {
            return Err(self.t.t("error.invalidGame", &[("dir", &self.gamepath.to_string_lossy())]));
        }
        self.check_output()?;
        self.phase(Some("phase.indexing"));
        self.init_search_paths();
        self.load_stock();
        self.load_workshop();

        self.open_bsp();
        if let Some(v) = self.vmf_path.clone() {
            self.phase(Some("phase.vmf"));
            self.load_vmf(&v, 0, &mut HashSet::new())?;
        }
        if self.bsp.is_some() {
            self.phase(Some("phase.bsp"));
            self.load_bsp()?;
        }

        if self.extract.others {
            self.phase(Some("phase.particles"));
            self.process_particles();
        }
        if self.extract.sounds {
            self.phase(Some("phase.sounds"));
            self.resolve_soundscripts();
            self.resolve_soundscapes();
        }

        // scripts the map points to may name more assets (models of a custom detail .vbsp, sounds of a vehicle script...)
        // (a script may add files to the list while it is walked: they get visited too, like in a JS Map iteration)
        let mut fi = 0;
        while fi < self.files.len() {
            let f = self.files.nth(fi).0.to_string();
            fi += 1;
            if !(f.ends_with(".vbsp") || f.ends_with(".txt")) || self.is_stock(&f) {
                continue;
            }
            if let Some(text) = self.read_latin1(&f).filter(|t| !t.is_empty() && t.chars().count() < (1 << 20)) {
                self.set_ref_str(&f);
                self.scan_text(&text);
                self.cur_ref = None;
            }
        }

        self.phase(Some("phase.assets"));
        self.drain();

        if self.extract.sounds {
            self.phase(Some("phase.soundFiles"));
            for w in self.waves.to_vec() {
                let rel = format!("sound/{w}");
                if self.copy(&rel, false) && self.copied.has(&rel) {
                    self.stats.sounds += 1;
                }
            }
        }

        self.phase(Some("phase.others"));
        for (f, optional) in self.files.iter().map(|(k, v)| (k.to_string(), *v)).collect::<Vec<_>>() {
            self.copy(&f, optional);
        }
        if self.extract.others {
            self.cur_ref = Some(Ref::Map);
            self.process_map_files();
            self.cur_ref = None;
            self.plan_bsp();
        }
        if !self.unsafe_paths.is_empty() {
            let files = self.unsafe_paths.iter().take(5).collect::<Vec<_>>().join(", ");
            let count = self.unsafe_paths.len().to_string();
            self.warn("warn.unsafePaths", &[("count", &count), ("files", &files)]);
        }
        if let Some(p) = &self.pak {
            let damaged = p.damaged();
            if !damaged.is_empty() {
                let files = damaged.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
                self.warn("warn.pakDamaged", &[("count", &damaged.len().to_string()), ("files", &files)]);
            }
        }
        self.finalize_plan(fmt)?;
        if let Some(w) = &self.workshop {
            self.workshop_errors = w.errors.clone();
        }
        Ok(())
    }

    /// Step 2: write the output folder (or, for a dry run, just finish the bookkeeping). Returns the summary.
    pub fn execute(&mut self) -> Result<Summary, String> {
        if !self.planned {
            self.plan(&default_fmt)?;
        }
        let t0 = Instant::now();
        let r = self.execute_inner();
        self.phase(None);
        self.ms += t0.elapsed().as_millis() as u64;
        r?;
        Ok(self.summary())
    }

    pub fn run(&mut self) -> Result<Summary, String> {
        self.plan(&default_fmt)?;
        self.execute()
    }
}

/// Default byte formatter of the error messages: whole megabytes.
pub fn default_fmt(n: u64) -> String {
    format!("{} MB", (n as f64 / 1048576.0 + 0.5).floor())
}

/// `scripts/sounds/*.txt` or `scripts/*(game_sounds|npc_sounds|level_sounds)*.txt`
fn is_stock_sounds_script(rel: &str) -> bool {
    let Some(inner) = rel.strip_prefix("scripts/").and_then(|r| r.strip_suffix(".txt")) else { return false };
    if let Some(r) = inner.strip_prefix("sounds/") {
        return !r.is_empty();
    }
    !inner.contains('/') && ["game_sounds", "npc_sounds", "level_sounds"].iter().any(|s| inner.contains(s))
}

/// `toLowerCase()` of a latin1 string: ASCII and the Latin-1 capitals (U+00C0..U+00DE except the multiplication sign).
fn js_lower_latin1(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'A'..='Z' | '\u{c0}'..='\u{d6}' | '\u{d8}'..='\u{de}' => char::from_u32(c as u32 + 32).unwrap_or(c),
            _ => c,
        })
        .collect()
}

#[cfg(test)]
#[path = "scraper_tests.rs"]
mod tests;
