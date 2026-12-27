//! The running half of the command line (main.js): output, steps (optimise, .gma, one full pass on a map), watch mode,
//! start menu, settings menu, and the main flow with its exit codes.
use crate::cli::*;
use crate::i18n::{T, LANGS};
use crate::optimize::{self, OptimizeResult};
use crate::publish::{self, BuildParams, BuildResult, VALID_TAGS};
use crate::report::{self, Reports};
use crate::scraper::{describe_chain, Callbacks, Extract, ProgressEvent, Scraper, ScraperOptions, Summary};
use crate::scraper_util::{basename, extname, js_number, J};
use crate::ui::{self, Choice, Fmt, SharedOut, Status, Ui};
use crate::{steam, watch, winshell};
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// From this size on, the summary says that an uncompressed BSP can be compressed.
const BIG_BSP: u64 = 8 << 20;

// The figlet "Standard" rendering of "MapScraper" (figlet is a JS library: rendered once, kept as text).
const BANNER: [&str; 6] = [
    r#"  __  __            ____                                 "#,
    r#" |  \/  | __ _ _ __/ ___|  ___ _ __ __ _ _ __   ___ _ __ "#,
    r#" | |\/| |/ _` | '_ \___ \ / __| '__/ _` | '_ \ / _ \ '__|"#,
    r#" | |  | | (_| | |_) |__) | (__| | | (_| | |_) |  __/ |   "#,
    r#" |_|  |_|\__,_| .__/____/ \___|_|  \__,_| .__/ \___|_|   "#,
    r#"              |_|                       |_|              "#,
];

/// What a front end other than the console wants to know of a run: the step that starts, and how far it is (0 to 100).
pub type ProgressHook = Arc<dyn Fn(Option<&str>, Option<u32>) + Send + Sync>;

/// One run of the program: the console, the language, the config and what was typed.
pub struct Cli {
    pub ui: Ui,
    pub t: T,
    pub fmt: Fmt,
    pub cfg: Obj,
    pub args: Args,
    pub config_file: PathBuf,
    /// Exit code (process.exitCode): 0, 1 error, 2 --strict.
    pub exit: i32,
    /// Told of every step and of its progress, in addition to what the console shows (the graphical interface uses it).
    pub progress: Option<ProgressHook>,
    latest: Arc<Mutex<Option<String>>>,
    update_shown: bool,
}

/// Everything one pass on a map needs.
#[derive(Clone)]
pub struct Job {
    pub vmf: Option<String>,
    pub bsp: Option<String>,
    pub out: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub icon: String,
    pub gamepath: PathBuf,
    pub s: Settings,
    pub extract: Extract,
    pub confirm: bool,
    pub quiet: bool,
}

/// What the workshop archive needs besides the files.
pub struct GmaInfo {
    pub title: String,
    pub description: Option<String>,
    pub icon: String,
    pub gamepath: String,
    pub tags: Vec<String>,
}

/// The answers of the publication questions.
pub(crate) struct PublishInfo {
    pub title: String,
    pub description: String,
    pub icon: String,
    pub tags: Vec<String>,
}

/// What config.json remembers of the workshop details of a map ("publish", per map key).
pub(crate) fn known_publish(cfg: &Obj, key: &str) -> Obj {
    match cfg.get("publish") {
        Some(J::Obj(p)) => match p.iter().find(|(k, _)| k == key) {
            Some((_, J::Obj(k))) => Obj(k.clone()),
            _ => Obj::default(),
        },
        _ => Obj::default(),
    }
}

pub struct RunResult {
    pub sum: Summary,
    pub reports: Reports,
}

fn lossy(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn write_shared(out: &SharedOut, s: &str) {
    if let Ok(mut w) = out.lock() {
        let _ = w.write_all(s.as_bytes());
        let _ = w.flush();
    }
}

/// `new Date().toLocaleTimeString(lang)`: local time, 12 h with AM/PM in English. The standard library has no local time
/// zone, so the system tool is asked (UTC if it cannot be).
fn clock_now(lang: &str) -> String {
    use std::process::{Command, Stdio};
    let asked = if cfg!(windows) {
        Command::new(crate::winshell::system_path(&["System32", "WindowsPowerShell", "v1.0", "powershell.exe"])).args(["-NoProfile", "-Command", "Get-Date -Format HH:mm:ss"]).stdin(Stdio::null()).stderr(Stdio::null()).output()
    } else {
        Command::new("date").arg("+%H:%M:%S").stdin(Stdio::null()).stderr(Stdio::null()).output()
    };
    let text = asked.ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    let mut it = text.split(':').filter_map(|x| x.parse::<u64>().ok());
    let (h, m, s) = match (it.next(), it.next(), it.next()) {
        (Some(h), Some(m), Some(s)) if h < 24 => (h, m, s),
        _ => {
            let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            ((secs / 3600) % 24, (secs / 60) % 60, secs % 60)
        }
    };
    if lang == "fr" {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{}:{m:02}:{s:02} {}", if h % 12 == 0 { 12 } else { h % 12 }, if h < 12 { "AM" } else { "PM" })
    }
}

pub(crate) fn valid_map(t: T) -> impl Fn(&str) -> Option<String> {
    move |p| if (p.to_lowercase().ends_with(".vmf") || p.to_lowercase().ends_with(".bsp")) && Path::new(p).exists() { None } else { Some(t.t("map.invalid", &[])) }
}

pub(crate) fn valid_game(t: T) -> impl Fn(&str) -> Option<String> {
    move |p| if !p.is_empty() && Path::new(p).join("materials").exists() { None } else { Some(t.t("game.invalid", &[])) }
}

pub(crate) fn is_bsp(p: &str) -> bool {
    p.len() >= 4 && p.as_bytes()[p.len() - 4..].eq_ignore_ascii_case(b".bsp")
}

pub(crate) fn ago(ms: f64, t: &T) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() * 1000.0);
    let min = ((now - ms) / 60000.0 + 0.5).floor().max(1.0);
    if min < 60.0 {
        t.t("map.ago.minutes", &[("n", &(min as i64).to_string())])
    } else if min < 48.0 * 60.0 {
        t.t("map.ago.hours", &[("n", &((min / 60.0 + 0.5).floor() as i64).to_string())])
    } else {
        t.t("map.ago.days", &[("n", &((min / 1440.0 + 0.5).floor() as i64).to_string())])
    }
}

pub(crate) fn arr(l: &[String]) -> J {
    J::Arr(l.iter().map(|s| J::from(s.as_str())).collect())
}

impl Cli {
    pub fn new(ui: Ui, argv: &[String], config_file: PathBuf, cfg: Obj, lang: &str) -> Cli {
        Cli {
            ui,
            t: T::new(lang),
            fmt: ui::make_fmt(lang),
            cfg,
            args: parse_args(argv),
            config_file,
            exit: 0,
            progress: None,
            latest: Arc::new(Mutex::new(None)),
            update_shown: false,
        }
    }

    fn log(&self, s: &str) {
        self.ui.println(s);
    }

    fn b(&self, n: u64) -> String {
        self.fmt.bytes(n as f64)
    }

    pub(crate) fn save(&self) {
        save_config(&self.cfg, &self.config_file);
    }

    fn usage(&self) {
        let tags = VALID_TAGS.join(", ");
        self.log(&self.t.t("usage", &[("config", &lossy(&self.config_file)), ("tags", &tags)]));
    }

    // ---------- output ----------

    fn print_sizes(&self, r: &Summary, will_optimize: bool, will_compress: bool) {
        let (t, c) = (&self.t, self.ui.colors);
        let b = &r.bytes;
        let cats: Vec<String> = [("textures", "🖼️ ", b.textures), ("models", "📐", b.models), ("materials", "🧱", b.materials), ("sounds", "🔊", b.sounds), ("bsp", "🗺️ ", b.bsp), ("particles", "✨", b.particles), ("other", "📄", b.other)]
            .iter()
            .filter(|(_, _, n)| *n > 0)
            .map(|(name, icon, n)| format!("{icon} {name} {}", c.white(&self.b(*n))))
            .collect();
        self.log(&format!("\n  💾 {} {}  {}", c.white(&t.t("sum.total", &[])), c.green(&self.b(b.total)), c.gray(&cats.join("  ·  "))));
        if !r.largest.is_empty() {
            self.log(&format!("  {}", c.gray(&t.t("sum.largest", &[]))));
            for f in r.largest.iter().take(5) {
                self.log(&c.gray(&format!("   {:>10}  {}", self.b(f.size), f.rel)));
            }
        }
        if !r.big_textures.is_empty() && !will_optimize {
            let sum: u64 = r.big_textures.iter().map(|f| f.size).sum();
            self.log(&format!("\n{}", c.yellow(&t.t("sum.bigTextures", &[("n", &r.big_textures.len().to_string()), ("size", &self.b(sum))]))));
        }
        if !will_compress && b.bsp >= BIG_BSP && r.bsp.as_ref().is_some_and(|i| !i.compressed) {
            self.log(&format!("\n{}", c.yellow(&t.t("sum.bigBsp", &[("size", &self.b(b.bsp))]))));
        }
    }

    fn addon_line(&self, a: &crate::scraper::WsEntry) -> String {
        let size = if a.bytes > 0 { format!("{:>10}", self.b(a.bytes)) } else { " ".repeat(10) };
        let link = if a.id.is_empty() { "(local .gma)".to_string() } else { format!("https://steamcommunity.com/sharedfiles/filedetails/?id={}", a.id) };
        format!("{:>6} {} {}  {}  {}", a.files, self.t.t("sum.filesWord", &[]), size, link, a.name)
    }

    fn print_summary(&self, r: &Summary, will_optimize: bool, will_compress: bool) {
        let (t, c) = (&self.t, self.ui.colors);
        let s = &r.stats;
        let n = |v: u64| v.to_string();
        self.log(&format!(
            "\n{} {}\n",
            c.green(&t.t(if r.dry_run { "sum.dryDone" } else { "sum.done" }, &[])),
            c.gray(&format!("{} → {}", t.t("sum.in", &[("time", &self.fmt.duration(r.ms as f64))]), r.output_dir))
        ));
        let referenced = |k: u64| c.gray(&format!("({})", t.t("sum.referenced", &[("n", &n(k))])));
        self.log(&format!("  🧱 {} {} {}", c.green(&n(s.materials)), c.white(&t.t("sum.materials", &[])), referenced(r.referenced.materials)));
        self.log(&format!("  🖼️  {} {} {}", c.green(&n(s.textures)), c.white(&t.t("sum.textures", &[])), referenced(r.referenced.textures)));
        let pruned = if s.skin_pruned > 0 { format!(", {}", t.t("sum.skinPruned", &[("n", &n(s.skin_pruned))])) } else { String::new() };
        self.log(&format!("  📐 {} {} {}", c.green(&n(s.models)), c.white(&t.t("sum.models", &[])), c.gray(&format!("({}{})", t.t("sum.referenced", &[("n", &n(r.referenced.models))]), pruned))));
        let detail = t.t("sum.soundDetail", &[("sounds", &n(r.referenced.sounds)), ("soundscapes", &n(r.referenced.soundscapes)), ("soundscripts", &n(r.referenced.soundscripts))]);
        self.log(&format!("  🔊 {} {} {}", c.green(&n(s.sounds)), c.white(&t.t("sum.sounds", &[])), c.gray(&format!("({detail})"))));
        self.log(&format!("  ✨ {} {} {}", c.green(&n(s.particles)), c.white(&t.t("sum.particles", &[])), c.gray(&format!("({})", t.t("sum.effects", &[("n", &n(r.referenced.effects))])))));
        if s.instances > 0 {
            self.log(&format!("  🧩 {} {}", c.green(&n(s.instances)), c.white(&t.t("sum.instances", &[]))));
        }
        if let Some(bsp) = &r.bsp {
            let tag = if bsp.compressed { t.t("sum.bspCompressedTag", &[]) } else { String::new() };
            let mut d = t.t("sum.bspDetail", &[("version", &bsp.version.to_string()), ("compressed", &tag), ("pak", &n(bsp.pak_files))]);
            if s.in_bsp > 0 {
                d.push_str(&format!(", {}", t.t("sum.inBsp", &[("n", &n(s.in_bsp))])));
            }
            self.log(&format!("  🗺️  {} {}", c.white(&t.t("sum.bspRead", &[])), c.gray(&d)));
        }
        let inc = if r.incremental { c.gray(&format!(" ({})", t.t("sum.incremental", &[("written", &n(s.written)), ("kept", &n(s.kept)), ("stale", &n(s.stale))]))) } else { String::new() };
        self.log(&format!("  📦 {} {}{}", c.green(&n(s.files)), c.white(&t.t("sum.files", &[])), inc));
        if !r.packed.is_empty() {
            let more = if r.packed.len() > 5 { c.gray(" …") } else { String::new() };
            self.log(&format!("  🗜️  {} {} {}{}", c.green(&r.packed.len().to_string()), c.white(&t.t("sum.packed", &[])), c.gray(&r.packed.iter().take(5).cloned().collect::<Vec<_>>().join(", ")), more));
        }
        if let Some(bc) = &r.bsp_compression {
            self.log(&format!("  🗜️  {} {} → {} {}", c.white(&t.t("sum.bspCompressed", &[])), self.b(bc.before), c.green(&self.b(bc.after)), c.gray(&format!("({})", bc.tool))));
        }
        if !r.stock.is_empty() {
            self.log(&format!("  💿 {}", c.gray(&t.t("sum.stock", &[("n", &r.stock.len().to_string())]))));
        }
        self.print_sizes(r, will_optimize, will_compress);

        if let Some(d) = r.diff.as_ref().filter(|d| !d.added.is_empty() || !d.removed.is_empty() || !d.changed.is_empty()) {
            let vars = [("added", n(d.added.len() as u64)), ("addedSize", self.b(d.added_bytes)), ("removed", n(d.removed.len() as u64)), ("removedSize", self.b(d.removed_bytes)), ("changed", n(d.changed.len() as u64))];
            let vars: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (*k, v.as_str())).collect();
            self.log(&format!("\n{}", c.white(&t.t("sum.diff", &vars))));
        }
        let w = &r.workshop;
        if !w.excluded.is_empty() {
            self.log(&format!("\n{}", c.green(&t.t("sum.excluded", &[]))));
            for a in &w.excluded {
                self.log(&c.gray(&format!("  {}", self.addon_line(a))));
            }
        }
        if !w.extracted.is_empty() {
            self.log(&format!("\n{}", c.green(&t.t("sum.extracted", &[]))));
            for a in &w.extracted {
                self.log(&c.gray(&format!("  {}", self.addon_line(a))));
            }
        }
        if !w.required.is_empty() {
            self.log(&format!("\n{}", c.yellow(&t.t("sum.required", &[("n", &r.workshop_missing.len().to_string())]))));
            for a in &w.required {
                self.log(&c.gray(&format!("  {}", self.addon_line(a))));
            }
        }
        // biggest first; local .gma have no id to exclude
        let twins: Vec<_> = w.duplicates.iter().filter(|a| !a.id.is_empty() && a.bytes >= DUPLICATE_MIN).take(3).collect();
        if !twins.is_empty() {
            let total: u64 = twins.iter().map(|a| a.bytes).sum();
            self.log(&format!("\n{}", c.yellow(&t.t("sum.duplicates", &[("size", &self.b(total))]))));
            for a in twins {
                self.log(&c.gray(&format!("  {}   → --exclude-workshop {}", self.addon_line(a), a.id)));
            }
        }
        if !r.missing.is_empty() {
            self.log(&format!("\n{}", c.yellow(&t.t("sum.missing", &[("n", &r.missing.len().to_string())]))));
            for m in r.missing.iter().take(8) {
                self.log(&format!("   {} {}", c.gray("-"), c.white(m)));
                let chain = describe_chain(r.missing_refs.iter().find(|(k, _)| k == m).map_or(&[][..], |(_, v)| v.as_slice()), t);
                if !chain.is_empty() {
                    self.log(&c.gray(&format!("       {} {}", t.t("sum.usedBy", &[]), chain)));
                }
            }
            if r.missing.len() > 8 {
                self.log(&c.gray(&format!("   {}", t.t("sum.missingMore", &[("n", &(r.missing.len() - 8).to_string())]))));
            }
        }
        if !r.incomplete_models.is_empty() {
            let more = if r.incomplete_models.len() > 4 { c.gray(" …") } else { String::new() };
            self.log(&format!("\n{} {}{}", c.yellow(&t.t("sum.incomplete", &[("n", &r.incomplete_models.len().to_string())])), c.gray(&r.incomplete_models.iter().take(4).cloned().collect::<Vec<_>>().join(", ")), more));
        }
        let un = &r.unresolved;
        let un_count = un.soundscripts.len() + un.soundscapes.len() + un.effects.len();
        if un_count > 0 {
            self.log(&format!("\n{}", c.yellow(&t.t("sum.unresolved", &[("n", &un_count.to_string())]))));
            let cut = |l: &[String]| format!("{}{}", l.iter().take(12).cloned().collect::<Vec<_>>().join(", "), if l.len() > 12 { " …" } else { "" });
            if !un.effects.is_empty() {
                self.log(&c.gray(&format!("   {} : {}", t.t("sum.unresolved.effects", &[]), cut(&un.effects))));
            }
            if !un.soundscapes.is_empty() {
                self.log(&c.gray(&format!("   {} : {}", t.t("sum.unresolved.soundscapes", &[]), cut(&un.soundscapes))));
            }
            if !un.soundscripts.is_empty() {
                self.log(&c.gray(&format!("   {} : {}", t.t("sum.unresolved.soundscripts", &[]), cut(&un.soundscripts))));
            }
        }
        for note in &r.notes {
            self.log(&format!("\n{}", c.yellow(&format!("ℹ️  {note}"))));
        }
        for w in &r.warnings {
            self.log(&format!("\n{}", c.red(&format!("❌ {w}"))));
        }
    }

    // ---------- steps ----------

    fn run_optimize(&self, dir: &Path, s: &Settings, normal_maps: Option<HashSet<String>>) -> OptimizeResult {
        let (t, c, fmt) = (self.t, self.ui.colors, self.fmt);
        let status = self.ui.create_status(&t, fmt);
        let o = optimize::Options { max_size: s.max_texture as usize, keep_normals: s.keep_normals, normal_maps, threads: s.threads as usize, ..Default::default() };
        let res = optimize::optimize_textures(dir, &o, &mut |i, n, f| {
            let msg = t.t("opt.progress", &[("done", &i.to_string()), ("total", &n.to_string()), ("file", f)]);
            if let Some(h) = &self.progress {
                h(Some(&msg), Some((i * 100).checked_div(n).unwrap_or(100).min(100) as u32));
            }
            status.phase(&msg, true)
        });
        status.stop();
        let pct = if res.before > 0 { ((res.saved as f64 / res.before as f64) * 100.0 + 0.5).floor() as i64 } else { 0 };
        self.log(&format!("\n{} {}", c.green(&t.t("opt.done", &[])), c.gray(&t.t("opt.threads", &[("time", &fmt.duration(res.ms as f64)), ("threads", &res.threads.to_string())]))));
        self.log(&format!(
            "  {} {} {} → {}  {}",
            c.green(&res.converted.len().to_string()),
            c.white(&t.t("opt.reencoded", &[])),
            self.b(res.before),
            self.b(res.after),
            c.green(&format!("(-{}, -{pct}%)", self.b(res.saved)))
        ));
        if res.lossless > 0 {
            self.log(&c.gray(&format!("  {}", t.t("opt.lossless", &[("n", &res.lossless.to_string()), ("size", &self.b(res.lossless_saved))]))));
        }
        if res.untouched > 0 {
            self.log(&c.gray(&format!("  {}", t.t("opt.untouched", &[("n", &res.untouched.to_string())]))));
        }
        if res.kept_normals > 0 || res.capped_normals > 0 {
            self.log(&c.gray(&format!("  {}", t.t("opt.normals", &[("kept", &res.kept_normals.to_string()), ("capped", &res.capped_normals.to_string())]))));
        }
        for cv in res.converted.iter().take(5) {
            self.log(&c.gray(&format!("   {:>10} → {:>10}  {}  ({} → {})", self.b(cv.before), self.b(cv.after), cv.rel, cv.from, cv.to)));
        }
        if !res.skipped.is_empty() {
            let mut reasons: Vec<(&str, usize)> = Vec::new(); // insertion order, like the JS object
            for x in &res.skipped {
                match reasons.iter_mut().find(|(k, _)| *k == x.reason) {
                    Some(r) => r.1 += 1,
                    None => reasons.push((&x.reason, 1)),
                }
            }
            let list: Vec<String> = reasons.iter().map(|(k, n)| format!("{n}× {k}")).collect();
            self.log(&c.gray(&format!("  {} {}", t.t("opt.skipped", &[]), list.join(", "))));
        }
        res
    }

    fn run_gma(&self, dir: &Path, s: &Settings, g: &GmaInfo) -> Result<BuildResult, String> {
        let (t, c, fmt) = (self.t, self.ui.colors, self.fmt);
        let GmaInfo { title, description, icon, gamepath, tags } = g;
        let (title, description, icon, gamepath) = (title.as_str(), description.as_deref(), icon.as_str(), gamepath.as_str());
        let status = self.ui.create_status(&t, fmt);
        let p = BuildParams { dir, out_base: dir, title, description, tags: tags.as_slice(), split_bytes: s.split_mb * 1_048_576, timestamp: None };
        let res = publish::build_gmas(
            &p,
            Some(&mut |part, parts, done, total, _file| {
                let percent = if total > 0 { ((done as f64 / total as f64) * 100.0 + 0.5).floor() as i64 } else { 100 };
                let part = if parts > 1 { format!("{part}/{parts} ") } else { String::new() };
                let msg = t.t("gma.progress", &[("part", &part), ("percent", &percent.to_string())]);
                if let Some(h) = &self.progress {
                    h(Some(&msg), Some(percent.clamp(0, 100) as u32));
                }
                status.phase(&msg, true);
            }),
        );
        status.stop();
        let res = res?;
        self.log(&format!("\n{}", c.green(&t.t("gma.done", &[]))));
        for a in &res.archives {
            self.log(&format!("  {} {}", c.white(&lossy(&a.file)), c.gray(&format!("({}, {} {})", self.b(a.size), a.count, t.t("sum.filesWord", &[])))));
        }
        for a in res.archives.iter().filter(|a| a.size > WORKSHOP_LIMIT) {
            let name = a.file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            self.log(&c.yellow(&format!("  {}", t.t("gma.tooBig", &[("file", &name), ("size", &self.b(a.size)), ("limit", &self.b(WORKSHOP_LIMIT))]))));
        }
        let parent = Path::new(gamepath).parent().filter(|p| !p.as_os_str().is_empty()).map(Path::to_path_buf).unwrap_or_default();
        let gmpublish = lossy(&parent.join("bin").join(if cfg!(windows) { "gmpublish.exe" } else { "gmpublish_linux" }));
        self.log(&c.gray(&format!("  {}", t.t("gma.publish", &[]))));
        let icon = if icon.is_empty() { "icon.jpg" } else { icon };
        for a in &res.archives {
            self.log(&c.gray(&format!("   \"{}\" create -icon \"{}\" -addon \"{}\"", gmpublish, icon, lossy(&a.file))));
        }
        self.log(&c.gray(&format!("  {}", t.t("gma.update", &[]))));
        for a in &res.archives {
            self.log(&c.gray(&format!("   \"{}\" update -id <id> -addon \"{}\" -changes \"...\"", gmpublish, lossy(&a.file))));
        }
        Ok(res)
    }

    /// One full pass on a map: plan, (confirm), copy, optimise, package, report. None when the user cancelled.
    pub fn run_map(&mut self, job: &Job) -> Result<Option<RunResult>, String> {
        let (t, c, fmt) = (self.t, self.ui.colors, self.fmt);
        let s = &job.s;
        let quiet = job.quiet;
        let optimize_sig = if s.optimize_textures { format!("{}{}", s.max_texture, if s.keep_normals { "|keep-normals" } else { "" }) } else { "off".to_string() };
        let status = Arc::new(Mutex::new(Arc::new(self.ui.create_status(&t, fmt)))); // replaced by a new one for each step
        let mut o = ScraperOptions::new(&job.gamepath);
        o.vmf = job.vmf.as_ref().map(PathBuf::from);
        o.bsp = job.bsp.as_ref().map(PathBuf::from);
        o.output_dir = job.out.as_ref().filter(|o| !o.is_empty()).map(PathBuf::from);
        o.extract = job.extract;
        o.dry_run = s.dry_run;
        o.incremental = s.incremental;
        o.all_skins = s.all_skins;
        o.workshop = s.workshop;
        o.from_workshop = s.from_workshop;
        o.exclude_workshop = s.exclude_workshop.clone();
        o.compress_bsp = s.compress_bsp;
        o.threads = s.threads as usize;
        o.optimize_sig = Some(optimize_sig);
        let (st1, st2) = (status.clone(), status.clone());
        let (h1, h2) = (self.progress.clone(), self.progress.clone());
        let callbacks = Callbacks {
            on_status: Some(Box::new(move |m| {
                if let Some(h) = &h1 {
                    h(Some(m), None);
                }
                if let Ok(s) = st1.lock() {
                    s.phase(m, quiet)
                }
            })),
            on_progress: Some(Box::new(move |p: &ProgressEvent| {
                if let Some(h) = h2.as_ref().filter(|_| p.total_bytes > 0) {
                    h(None, Some((p.done_bytes.saturating_mul(100) / p.total_bytes).min(100) as u32));
                }
                if !quiet {
                    if let Ok(s) = st2.lock() {
                        s.progress(ui::Progress { done_bytes: p.done_bytes, total_bytes: p.total_bytes, current: p.current.clone() })
                    }
                }
            })),
        };
        let stop = |status: &Arc<Mutex<Arc<Status>>>| {
            if let Ok(s) = status.lock() {
                s.stop()
            }
        };
        let planned = Scraper::new(o, t, callbacks).and_then(|mut sc| sc.plan(&|n| fmt.bytes(n as f64)).map(|p| (sc, p)));
        stop(&status);
        let (mut scraper, plan) = planned?;
        if !s.dry_run && !quiet {
            let free = plan.free.map_or(f64::INFINITY, |f| f as f64);
            self.log(&format!(
                "\n{}",
                c.white(&t.t("plan.summary", &[("files", &plan.write_files.to_string()), ("size", &self.b(plan.write_bytes)), ("kept", &plan.kept_files.to_string()), ("free", &fmt.bytes(free))]))
            ));
            self.log(&c.gray(&format!("   {}", t.t("plan.dir", &[("dir", &lossy(scraper.output_dir()))]))));
            if job.confirm && plan.write_bytes >= GIB && !self.ui.ask_yn(&t.t("ask.continue", &[]), Some(true), &t)? {
                self.log(&c.gray(&t.t("plan.cancelled", &[])));
                return Ok(None);
            }
        }
        if let Ok(mut st) = status.lock() {
            *st = Arc::new(self.ui.create_status(&t, fmt));
        }
        let result = scraper.execute();
        stop(&status);
        let result = result?;
        if !quiet {
            self.print_summary(&result, s.optimize_textures && !s.dry_run, s.compress_bsp);
        }

        let (mut opt_res, mut gma_res) = (None, None);
        if !s.dry_run {
            if s.optimize_textures && job.extract.materials {
                let normals: HashSet<String> = result.normal_maps.iter().cloned().collect();
                let out_dir = PathBuf::from(&result.output_dir);
                opt_res = Some(if quiet {
                    let o = optimize::Options { max_size: s.max_texture as usize, keep_normals: s.keep_normals, normal_maps: Some(normals), threads: s.threads as usize, ..Default::default() };
                    optimize::optimize_textures(&out_dir, &o, &mut |_, _, _| {})
                } else {
                    self.run_optimize(&out_dir, s, Some(normals))
                });
            }
            let title = job.title.clone().filter(|x| !x.is_empty()).unwrap_or_else(|| result.mapname.clone());
            if job.extract.others {
                publish::write_addon_json(Path::new(&result.output_dir), &title, job.description.as_deref(), &s.tags, &result.not_gma_allowed)?;
            }
            if s.gma {
                gma_res = Some(self.run_gma(Path::new(&result.output_dir), s, &GmaInfo { title: title.clone(), description: job.description.clone(), icon: job.icon.clone(), gamepath: lossy(&job.gamepath), tags: s.tags.clone() })?);
            }
        }
        let extras = report::Extras { opt_res: opt_res.as_ref(), gma_res: gma_res.as_ref(), t, fmt, version: VERSION };
        let reports = report::write_reports(&result, &extras)?;
        Ok(Some(RunResult { sum: result, reports }))
    }

    /// Re-runs the (incremental) extraction every time the VMF / BSP changes. Never returns: Ctrl+C ends it.
    fn watch_map(&mut self, job: &Job, first: &RunResult) -> Result<(), String> {
        let (t, c, fmt) = (self.t, self.ui.colors, self.fmt);
        let main = job.vmf.as_deref().or(job.bsp.as_deref()).unwrap_or("");
        let main_base = basename(main);
        let bsp_file = first
            .sum
            .bsp
            .as_ref()
            .map(|b| b.file.clone())
            .filter(|f| !f.is_empty())
            .or_else(|| job.bsp.clone())
            .unwrap_or_else(|| lossy(&job.gamepath.join("maps").join(format!("{}.bsp", &main_base[..main_base.len() - extname(main_base).len()]))));
        let mut files: Vec<String> = Vec::new();
        for f in [job.vmf.clone(), Some(bsp_file)].into_iter().flatten() {
            if !f.is_empty() && !files.contains(&f) {
                files.push(f);
            }
        }
        let names: Vec<&str> = files.iter().map(|f| basename(f)).collect();
        self.log(&format!("\n{}", c.white(&t.t("watch.start", &[("files", &names.join(" + "))]))));
        self.ui.close_prompts();
        let mut known: Vec<String> = first.sum.missing.clone();

        let (req_tx, req_rx) = mpsc::channel::<()>();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let out = self.ui.out();
        let detect_out = out.clone();
        let lang = t.lang();
        let _watcher = watch::watch_files(
            files.iter().map(PathBuf::from).collect(),
            move || {
                // the run happens on the main thread; the watcher waits for it like the JS awaited its callback
                req_tx.send(()).map_err(|e| e.to_string())?;
                let _ = done_rx.recv();
                Ok(())
            },
            watch::WatchOptions {
                on_detect: Some(Box::new(move || {
                    let line = format!("{} {}\n", c.gray(&format!("[{}]", clock_now(lang))), c.gray(&T::new(lang).t("watch.changed", &[])));
                    write_shared(&detect_out, &line);
                })),
                on_error: Some(Box::new(move |e| eprintln!("{} {}", c.gray(&format!("[{}]", clock_now(lang))), c.red(&format!("❌ {e}"))))),
                ..Default::default()
            },
        );
        let list = |this: &Cli, r: &Summary, names: &[String]| {
            for m in names.iter().take(5) {
                let chain = describe_chain(r.missing_refs.iter().find(|(k, _)| k == m).map_or(&[][..], |(_, v)| v.as_slice()), &t);
                let chain = if chain.is_empty() { String::new() } else { c.gray(&format!("   {} {}", t.t("sum.usedBy", &[]), chain)) };
                this.log(&format!("   {} {}{}", c.gray("-"), c.white(m), chain));
            }
            if names.len() > 5 {
                this.log(&c.gray(&format!("   … +{}", names.len() - 5)));
            }
        };
        let cycle_job = Job { quiet: true, confirm: false, ..job.clone() };
        while req_rx.recv().is_ok() {
            match self.run_map(&cycle_job) {
                Ok(Some(r)) => {
                    let r = r.sum;
                    let warn = if r.missing.is_empty() { String::new() } else { c.yellow(&format!("  ⚠️ {}", r.missing.len())) };
                    let vars = [("written", r.stats.written.to_string()), ("stale", r.stats.stale.to_string()), ("size", self.b(r.bytes.total)), ("time", fmt.duration(r.ms as f64))];
                    let vars: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (*k, v.as_str())).collect();
                    self.log(&format!("{} {}{}", c.gray(&format!("[{}]", clock_now(lang))), t.t("watch.line", &vars), warn));
                    let (added, fixed) = diff_missing(&known, &r.missing);
                    known = r.missing.clone();
                    if !added.is_empty() {
                        self.log(&c.yellow(&format!("   {}", t.t("watch.newMissing", &[("n", &added.len().to_string())]))));
                        list(self, &r, &added);
                    }
                    if !fixed.is_empty() {
                        self.log(&c.green(&format!("   {}", t.t("watch.fixed", &[("n", &fixed.len().to_string())]))));
                        for m in fixed.iter().take(5) {
                            self.log(&c.gray(&format!("   - {m}")));
                        }
                        if fixed.len() > 5 {
                            self.log(&c.gray(&format!("   … +{}", fixed.len() - 5)));
                        }
                    }
                }
                Ok(None) => {}
                Err(e) => eprintln!("{} {}", c.gray(&format!("[{}]", clock_now(lang))), c.red(&format!("❌ {e}"))),
            }
            let _ = done_tx.send(());
        }
        Ok(())
    }

    // ---------- interactive ----------

    fn choose_map(&mut self) -> Result<String, String> {
        let t = self.t;
        let maps = recent_maps(&self.cfg, 9);
        if !maps.is_empty() {
            let mut options: Vec<Choice<String>> = maps
                .iter()
                .map(|m| {
                    let dir = resolve(&m.file).parent().map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).unwrap_or_default();
                    Choice { label: basename(&m.file).to_string(), hint: Some(format!("{dir}, {}", ago(m.mtime, &t))), value: m.file.clone() }
                })
                .collect();
            options.push(Choice { label: t.t("map.other", &[]), hint: None, value: String::new() });
            let picked = self.ui.choose(&t.t("map.choose", &[]), &options, Some(&maps[0].file), None, &t)?;
            if let Some(p) = picked.filter(|p| !p.is_empty()) {
                return Ok(p);
            }
        }
        self.ui.ask_until(&t.t("map.ask", &[]), valid_map(t), &t)
    }

    fn choose_action(&mut self, map_name: &str) -> Result<Option<String>, String> {
        let t = self.t;
        let mut options: Vec<Choice<String>> = PRESETS.iter().map(|k| Choice { label: t.t(&format!("menu.{k}"), &[]), hint: Some(t.t(&format!("menu.{k}.hint"), &[])), value: k.to_string() }).collect();
        if map_name.is_empty() {
            options.push(Choice { label: t.t("menu.optimize", &[]), hint: None, value: "optimize".into() });
            options.push(Choice { label: t.t("menu.settings", &[]), hint: None, value: "settings".into() });
        }
        let title = if map_name.is_empty() { t.t("menu.title", &[]) } else { t.t("menu.titleFor", &[("map", map_name)]) };
        self.ui.choose(&title, &options, Some(&"extract".to_string()), Some(&t.t("menu.quit", &[])), &t)
    }

    fn custom_options(&mut self, s: &Settings) -> Result<(Settings, Extract), String> {
        let t = self.t;
        let mut out = Settings { dry_run: false, watch: false, ..s.clone() };
        let all = self.ui.ask_yn(&t.t("ask.everything", &[]), Some(true), &t)?;
        let extract = if all {
            Extract { materials: true, models: true, sounds: true, others: true }
        } else {
            let materials = self.ui.ask_yn(&t.t("ask.materials", &[]), None, &t)?;
            let models = self.ui.ask_yn(&t.t("ask.models", &[]), None, &t)?;
            let sounds = self.ui.ask_yn(&t.t("ask.sounds", &[]), None, &t)?;
            let others = self.ui.ask_yn(&t.t("ask.others", &[]), None, &t)?;
            Extract { materials, models, sounds, others }
        };
        out.incremental = self.ui.ask_yn(&t.t("ask.incremental", &[]), Some(s.incremental), &t)?;
        out.optimize_textures = self.ui.ask_yn(&t.t("ask.optimize", &[("px", &s.max_texture.to_string())]), Some(s.optimize_textures), &t)?;
        out.compress_bsp = self.ui.ask_yn(&t.t("ask.compressBsp", &[]), Some(s.compress_bsp), &t)?;
        out.gma = self.ui.ask_yn(&t.t("ask.gma", &[]), Some(s.gma), &t)?;
        Ok((out, extract))
    }

    /// Workshop details of a map that is about to become a .gma: title, description, tags, icon. Remembered per map in
    /// config.json ("publish"), so the next publication is Enter four times.
    fn ask_publish_info(&mut self, job: &Job) -> Result<PublishInfo, String> {
        let (t, c) = (self.t, self.ui.colors);
        let key = map_key(job.vmf.as_deref().or(job.bsp.as_deref()).unwrap_or(""));
        let known = known_publish(&self.cfg, &key);
        let kstr = |k: &str| known.str(k).unwrap_or("").to_string();
        let none = |v: String| if v == "-" { String::new() } else { v };
        let title = self.ui.ask_default(&t.t("pub.title", &[]), &if kstr("title").is_empty() { key.clone() } else { kstr("title") }, &t);
        let description = none(self.ui.ask_default(&t.t("pub.description", &[]), &kstr("description"), &t));
        let valid = VALID_TAGS.join(", ");
        let typed = self.ui.ask_default(&t.t("pub.tags", &[("valid", &valid)]), &job.s.tags.join(","), &t);
        let tags = publish::clean_tags(&split_list(&typed));
        self.log(&c.gray(&format!("   {}", tags.join(", "))));
        let known_icon = kstr("icon");
        let offered = if !known_icon.is_empty() && !check_icon(Path::new(&known_icon), &t).is_some_and(|p| p.fatal) { known_icon } else { String::new() };
        let mut icon;
        loop {
            icon = none(ui::unquote(&self.ui.ask_default(&t.t("pub.icon", &[]), &offered, &t)));
            let problem = if icon.is_empty() { None } else { check_icon(&resolve(&icon), &t) };
            if let Some(p) = &problem {
                self.log(&if p.fatal { c.red(&format!("  {}", p.msg)) } else { c.yellow(&format!("  {}", p.msg)) });
            }
            if !problem.is_some_and(|p| p.fatal) {
                break;
            }
        }
        if !icon.is_empty() {
            icon = lossy(&resolve(&icon));
        }
        let info = PublishInfo { title, description, icon, tags };
        self.store_publish_info(&key, &info);
        Ok(info)
    }

    /// Remembers the workshop details of a map (config.json "publish", per map) and its tags as the new default.
    pub(crate) fn store_publish_info(&mut self, key: &str, info: &PublishInfo) {
        let mut store = match self.cfg.get("publish") {
            Some(J::Obj(p)) => Obj(p.clone()),
            _ => Obj::default(),
        };
        store.set(key, J::obj([("title", info.title.as_str().into()), ("description", info.description.as_str().into()), ("icon", info.icon.as_str().into())]));
        self.cfg.set("publish", store.to_j());
        let mut d = merged_defaults(&self.cfg);
        d.set("tags", arr(&info.tags));
        self.cfg.set("defaults", d.to_j());
        self.save();
    }

    fn toggle_context_menu(&self, install: bool) -> bool {
        let (t, c) = (self.t, self.ui.colors);
        if !winshell::supported() {
            self.log(&c.yellow(&t.t("shell.windowsOnly", &[])));
            return false;
        }
        let r = if install { winshell::install(&t.t("shell.label", &[]), winshell::BASE, &winshell::launch_command()) } else { winshell::uninstall(winshell::BASE) };
        match r {
            Ok(()) => {
                self.log(&c.green(&t.t(if install { "shell.installed" } else { "shell.removed" }, &[])));
                true
            }
            Err(e) => {
                self.log(&c.red(&t.t("shell.failed", &[("error", &e)])));
                false
            }
        }
    }

    fn settings_menu(&mut self) -> Result<(), String> {
        loop {
            let t = self.t;
            let mut d = merged_defaults(&self.cfg);
            let yn = |v: Option<&J>| if truthy(v) { t.t("cli.yes", &[]) } else { t.t("cli.no", &[]) };
            let num = |v: Option<&J>, zero: String| match v {
                Some(J::Int(n)) if *n != 0 => n.to_string(),
                Some(J::Num(n)) if *n != 0.0 && !n.is_nan() => js_number(*n),
                Some(J::Str(s)) if !s.is_empty() => s.clone(),
                _ => zero,
            };
            let installed = winshell::supported() && winshell::installed_command(winshell::BASE).is_some_and(|c| !c.is_empty());
            let tags = publish::clean_tags(&match d.get("tags") {
                Some(J::Arr(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect::<Vec<_>>(),
                _ => Vec::new(),
            });
            let excl: Vec<String> = match d.get("excludeWorkshop") {
                Some(J::Arr(a)) => a.iter().map(|x| x.as_str().map(str::to_string).unwrap_or_else(|| x.compact())).collect(),
                _ => Vec::new(),
            };
            let none = t.t("cli.none", &[]);
            let rows: Vec<(&str, &str, String)> = vec![
                ("lang", "settings.lang", if t.lang() == "fr" { "Français".into() } else { "English".into() }),
                ("optimizeTextures", "settings.optimize", yn(d.get("optimizeTextures"))),
                ("keepNormals", "settings.keepNormals", yn(d.get("keepNormals"))),
                ("maxTexture", "settings.maxTexture", num(d.get("maxTexture"), "∞".into())),
                ("compressBsp", "settings.compressBsp", yn(d.get("compressBsp"))),
                ("incremental", "settings.incremental", yn(d.get("incremental"))),
                ("gma", "settings.gma", yn(d.get("gma"))),
                ("splitMb", "settings.splitMb", num(d.get("splitMb"), none.clone())),
                ("tags", "settings.tags", tags.join(", ")),
                ("allSkins", "settings.allSkins", yn(d.get("allSkins"))),
                ("workshop", "settings.workshop", yn(d.get("workshop"))),
                ("fromWorkshop", "settings.fromWorkshop", yn(d.get("fromWorkshop"))),
                ("excludeWorkshop", "settings.exclude", if excl.is_empty() { none.clone() } else { excl.join(", ") }),
                ("threads", "settings.threads", num(d.get("threads"), t.t("settings.auto", &[]))),
                ("openReport", "settings.openReport", yn(d.get("openReport"))),
                ("checkUpdates", "settings.checkUpdates", yn(d.get("checkUpdates"))),
                ("contextMenu", "settings.contextMenu", if installed { t.t("settings.installed", &[]) } else { t.t("settings.notInstalled", &[]) }),
                ("game", "settings.game", self.cfg.str("gamepath").filter(|g| !g.is_empty()).map_or(none, str::to_string)),
            ];
            let options: Vec<Choice<String>> = rows.iter().map(|(value, key, shown)| Choice { label: format!("{} : {}", t.t(key, &[]), shown), hint: None, value: value.to_string() }).collect();
            let Some(pick) = self.ui.choose(&t.t("settings.title", &[]), &options, None, Some("←"), &t)? else { return Ok(()) };
            match pick.as_str() {
                "lang" => {
                    let lang = if t.lang() == "fr" { "en" } else { "fr" };
                    self.cfg.set("lang", J::from(lang));
                    self.t = T::new(lang);
                    self.fmt = ui::make_fmt(lang);
                }
                "maxTexture" | "splitMb" | "threads" => {
                    let key = format!("settings.ask{}{}", pick[..1].to_uppercase(), &pick[1..]);
                    let answer = self.ui.ask(&t.t(&key, &[]), &t)?;
                    if let Some(n) = ui::js_parse_int(&answer).filter(|n| *n >= 0) {
                        d.set(&pick, J::Int(n));
                    }
                }
                "tags" => {
                    let a = self.ui.ask(&t.t("settings.askTags", &[("valid", &VALID_TAGS.join(", "))]), &t)?;
                    d.set("tags", arr(&publish::clean_tags(&split_list(&a))));
                }
                "excludeWorkshop" => {
                    let a = self.ui.ask(&t.t("settings.askExclude", &[]), &t)?;
                    d.set("excludeWorkshop", arr(&split_list(&a).iter().map(|x| ui::js_trim(x).to_string()).filter(|x| !x.is_empty()).collect::<Vec<_>>()));
                }
                "contextMenu" => {
                    self.toggle_context_menu(!installed);
                }
                "game" => {
                    let p = self.ui.ask_until(&t.t("game.ask", &[]), valid_game(t), &t)?;
                    self.cfg.set("gamepath", J::from(lossy(&resolve(&p))));
                }
                other => {
                    let v = !truthy(d.get(other));
                    d.set(other, J::Bool(v));
                }
            }
            self.cfg.set("defaults", d.to_j());
            self.save();
            self.log(&self.ui.colors.gray(&format!("  {}", self.t.t("settings.saved", &[]))));
        }
    }

    // ---------- main ----------

    fn show_update(&mut self) {
        let latest = self.latest.lock().ok().and_then(|l| l.clone());
        let Some(latest) = latest.filter(|l| !self.update_shown && is_newer(l, VERSION)) else { return };
        self.update_shown = true;
        let c = self.ui.colors;
        self.log(&format!("\n{} {} {}", c.gray("-"), c.red(&self.t.t("cli.outdated", &[])), c.gray(&format!("{} · https://github.com/{REPO}/releases/latest", self.t.t("cli.latest", &[("version", &latest)])))));
    }

    fn end(&mut self) {
        self.show_update();
        if !self.args.flag("no-wait") && self.ui.is_tty_in() {
            let t = self.t;
            self.ui.wait_for_exit(&t);
        } else {
            self.ui.close_prompts();
        }
    }

    fn resolve_game_path(&mut self) -> Result<PathBuf, String> {
        let (t, c) = (self.t, self.ui.colors);
        let check = valid_game(t);
        if let Some(g) = self.args.opt("game") {
            if check(g).is_some() {
                return Err(t.t("cli.missingGame", &[]));
            }
            return Ok(resolve(g));
        }
        if let Some(g) = self.cfg.str("gamepath").filter(|g| !g.is_empty() && check(g).is_none()) {
            return Ok(resolve(g));
        }
        if let Some(found) = steam::detect_game_path_auto() {
            self.log(&format!("{} {} {}", c.gray("-"), c.green(&t.t("game.detected", &[])), c.white(&lossy(&found))));
            return Ok(found);
        }
        let p = self.ui.ask_until(&t.t("game.ask", &[]), check, &t)?;
        Ok(resolve(&p))
    }

    fn optimize_folder(&mut self, dir: &Path, s: &Settings) -> Result<(), String> {
        let (t, c, fmt) = (self.t, self.ui.colors, self.fmt);
        if !dir.exists() {
            return Err(t.t("cli.folderNotFound", &[("dir", &lossy(dir))]));
        }
        let px = if s.max_texture > 0 { s.max_texture.to_string() } else { "∞".to_string() };
        let normals = if s.keep_normals { t.t("opt.normalsKept", &[]) } else { String::new() };
        self.log(&format!("{} {}", c.gray("-"), c.white(&t.t("opt.header", &[("dir", &lossy(dir)), ("px", &px), ("normals", &normals)]))));
        let res = self.run_optimize(dir, s, None);
        let mut report = dir.as_os_str().to_owned();
        report.push("_optimize_report.txt");
        let report = PathBuf::from(report);
        let mut lines = vec![format!("{}: {} -> {}", t.t("rep.optimisation", &[]), fmt.bytes(res.before as f64), fmt.bytes(res.after as f64))];
        lines.extend(res.converted.iter().map(|cv| format!("{:>10} -> {:>10}  {}  ({} -> {})", self.b(cv.before), self.b(cv.after), cv.rel, cv.from, cv.to)));
        lines.push(String::new());
        lines.push(t.t("rep.optSkipped", &[]));
        lines.extend(res.skipped.iter().map(|x| format!("{:>10}  {}  ({})", self.b(x.size), x.rel, x.reason)));
        std::fs::write(&report, format!("{}\n", lines.join("\n"))).map_err(|e| e.to_string())?;
        self.log(&format!("\n{} {}", c.gray(&t.t("sum.report", &[])), c.white(&lossy(&report))));
        Ok(())
    }

    /// Everything main() does. An `Err` is printed by the caller with exit code 1.
    pub fn main_flow(&mut self, broken: bool) -> Result<(), String> {
        let c = self.ui.colors;
        let tty = self.ui.is_tty_in();
        if self.args.flag("help") || self.args.flag("h") {
            self.usage();
            return Ok(());
        }
        let t = self.t;
        if !self.args.errors.is_empty() {
            return Err(t.t("cli.unknownArg", &[("args", &self.args.errors.join(" "))]));
        }
        if !self.args.no_value.is_empty() {
            return Err(t.t("cli.missingValue", &[("opts", &self.args.no_value.join(" "))]));
        }
        if !self.args.two_maps.is_empty() {
            return Err(t.t("cli.twoMaps", &[("maps", &self.args.two_maps.join(" ; "))]));
        }
        if self.args.flag("watch") && self.args.flag("gma") {
            return Err(t.t("cli.watchGma", &[]));
        }
        if self.args.flag("install-context-menu") || self.args.flag("uninstall-context-menu") {
            if !self.toggle_context_menu(self.args.flag("install-context-menu")) {
                self.exit = 1;
            }
            return Ok(());
        }
        if broken {
            // the defaults are about to be saved over it: keep what the user wrote
            let copy = keep_broken_config(&self.config_file);
            let kept = if copy.is_empty() { String::new() } else { format!(" {}", t.t("cli.configKept", &[("copy", &copy)])) };
            self.log(&c.yellow(&format!("ℹ️  {}{}", t.t("cli.configBroken", &[("file", &lossy(&self.config_file))]), kept)));
        }
        let mut s = resolve_settings(&self.args, &self.cfg);

        let icon_arg = self.args.opt("icon").map(|i| lossy(&resolve(&ui::unquote(i)))).unwrap_or_default();
        if let Some(dir) = self.args.opt("optimize").map(|d| resolve(&ui::unquote(d))) {
            self.optimize_folder(&dir, &s)?;
            self.end();
            return Ok(());
        }

        // A folder this tool wrote (addon.json inside), possibly changed since (a protected BSP put in maps/): pack it as it is.
        if let Some(dir) = self.args.opt("gma-from").map(|d| resolve(&ui::unquote(d))) {
            let meta = std::fs::read(dir.join("addon.json")).ok().and_then(|b| J::parse(&String::from_utf8_lossy(&b))).ok_or_else(|| t.t("cli.folderNotFound", &[("dir", &lossy(&dir))]))?;
            let meta_str = |k: &str| meta.get(k).and_then(J::as_str).filter(|v| !v.is_empty()).map(str::to_string);
            let title = self.args.opt("title").map(str::to_string).or_else(|| meta_str("title")).unwrap_or_else(|| basename(&lossy(&dir)).to_string());
            let description = self.args.opt("description").map(str::to_string).or_else(|| meta_str("description"));
            let tags = if self.args.opt("tags").is_some() {
                s.tags.clone()
            } else {
                match meta.get("tags") {
                    Some(J::Arr(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
                    _ => Vec::new(),
                }
            };
            let gamepath = self.cfg.str("gamepath").unwrap_or("").to_string();
            self.run_gma(&dir, &s, &GmaInfo { title, description, icon: icon_arg, gamepath, tags })?;
            self.end();
            return Ok(());
        }

        self.log(&c.green(&BANNER.join("\n")));
        self.log(&format!("{} {} {}", c.gray(&t.t("cli.madeBy", &[])), c.white("SpySpaille"), c.gray("❤️")));
        if s.check_updates {
            let slot = self.latest.clone();
            std::thread::spawn(move || {
                let v = check_version();
                if let Ok(mut l) = slot.lock() {
                    *l = v;
                }
            });
        }
        self.log(&format!("{} {} {}\n", c.gray("-"), c.green(&t.t("cli.version", &[])), c.white(VERSION)));

        let (mut vmf, mut bsp) = (self.args.opt("vmf").map(str::to_string), self.args.opt("bsp").map(str::to_string));
        let valid = valid_map(t);
        for f in [&vmf, &bsp].into_iter().flatten() {
            if valid(f).is_some() {
                return Err(t.t("cli.invalidMap", &[("file", f)]));
            }
        }
        let icon_file = icon_arg;
        let icon_problem = if icon_file.is_empty() { None } else { check_icon(Path::new(&icon_file), &t) };
        if let Some(p) = &icon_problem {
            if p.fatal {
                return Err(p.msg.clone());
            }
            self.log(&c.yellow(&format!("ℹ️  {}", p.msg)));
        }
        let gamepath = self.resolve_game_path()?;
        self.cfg.set("gamepath", J::from(lossy(&gamepath)));
        self.cfg.set("defaults", merged_defaults(&self.cfg).to_j());
        if self.args.flag("save-defaults") {
            self.cfg.set("defaults", s.to_defaults().to_j());
        }
        if let Some(l) = self.args.opt("lang").map(str::to_lowercase).filter(|l| LANGS.contains(&l.as_str())) {
            self.cfg.set("lang", J::from(l));
        }
        self.save();

        #[allow(unused_assignments)]
        let (mut extract, mut interactive, mut action) = (Extract::default(), false, String::new());
        let direct = vmf.is_some() || bsp.is_some();
        if direct && !wants_menu(&self.args, tty) {
            // scripted: the flags decide everything
            let a = &self.args;
            let all = a.flag("all") || !["materials", "models", "sounds", "publish"].iter().any(|f| a.flag(f));
            extract = Extract { materials: all || a.flag("materials"), models: all || a.flag("models"), sounds: all || a.flag("sounds"), others: all || a.flag("publish") };
            s.dry_run = a.flag("dry-run");
            s.watch = a.flag("watch");
            if s.watch {
                s.incremental = true; // same as the "watch" menu entry: no .gma rebuilt after every compile
                s.gma = false;
            }
        } else {
            // a human: start menu (also after a drag & drop, where no option can be typed)
            interactive = true;
            loop {
                let name = if direct { basename(vmf.as_deref().or(bsp.as_deref()).unwrap_or("")).to_string() } else { String::new() };
                let Some(act) = self.choose_action(&name)? else {
                    self.show_update();
                    self.ui.close_prompts();
                    return Ok(());
                };
                action = act;
                if action == "settings" {
                    self.settings_menu()?;
                    s = resolve_settings(&self.args, &self.cfg);
                    continue;
                }
                if action == "optimize" {
                    let t = self.t;
                    let p = self.ui.ask_until(&t.t("ask.optimizeFolder", &[]), |p| if !p.is_empty() && Path::new(p).exists() { None } else { Some(t.t("cli.folderNotFound", &[("dir", p)])) }, &t)?;
                    self.optimize_folder(&resolve(&p), &s)?;
                    self.end();
                    return Ok(());
                }
                if !direct {
                    let file = self.choose_map()?;
                    if is_bsp(&file) {
                        bsp = Some(file);
                    } else {
                        vmf = Some(file);
                    }
                }
                if action == "custom" {
                    let (ns, ne) = self.custom_options(&s)?;
                    s = ns;
                    extract = ne;
                } else {
                    s = apply_preset(&s, &action);
                    extract = Extract { materials: true, models: true, sounds: true, others: true };
                }
                break;
            }
        }
        let main_map = vmf.clone().or_else(|| bsp.clone()).unwrap_or_default();
        remember_map(&mut self.cfg, &main_map);
        self.save();

        let mut job = Job {
            vmf,
            bsp,
            out: self.args.opts.get("out").cloned(),
            title: self.args.opts.get("title").cloned(),
            description: self.args.opts.get("description").cloned(),
            icon: icon_file,
            gamepath: gamepath.clone(),
            s,
            extract,
            confirm: interactive && !self.args.flag("yes"),
            quiet: false,
        };
        if interactive && job.s.gma && !job.s.dry_run {
            // a .gma is about to be built: ask what the workshop page needs
            let info = self.ask_publish_info(&job)?;
            job.title = Some(info.title);
            job.description = Some(info.description);
            job.icon = info.icon;
            job.s.tags = info.tags;
        }
        let started = Instant::now();
        let mut result = self.run_map(&job)?;
        if result.is_some() && action == "analyse" {
            let t = self.t;
            if self.ui.ask_yn(&t.t("ask.extractNow", &[]), Some(true), &t).unwrap_or(false) {
                job.s = apply_preset(&job.s, "extract"); // the plan is recomputed: an analysis writes nothing, so there is nothing to reuse
                result = self.run_map(&job)?;
            }
        }
        if let Some(result) = result {
            let t = self.t;
            self.log(&format!("\n{} {}", c.gray(&t.t("sum.report", &[])), c.white(&lossy(&result.reports.txt))));
            self.log(&format!("{} {}", c.gray(&t.t("sum.reportHtml", &[])), c.white(&lossy(&result.reports.html))));
            let r = &result.sum;
            if self.args.flag("strict") && (!r.missing.is_empty() || !r.warnings.is_empty()) {
                eprintln!("{}", c.red(&t.t("cli.strict", &[("missing", &r.missing.len().to_string()), ("warnings", &r.warnings.len().to_string())])));
                self.exit = 2;
            }
            if let Some(json) = self.args.opt("json") {
                // after a run of minutes: a missing folder must not lose the result
                let file = resolve(&ui::unquote(json));
                if let Some(dir) = file.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                }
                let mut j = match r.to_json() {
                    J::Obj(o) => o,
                    other => vec![("result".to_string(), other)],
                };
                j.push(("reports".into(), J::obj([("txt", lossy(&result.reports.txt).into()), ("html", lossy(&result.reports.html).into())])));
                std::fs::write(&file, format!("{}\n", J::Obj(j).pretty())).map_err(|e| e.to_string())?;
            }
            if job.s.watch && !job.s.dry_run {
                self.show_update();
                return self.watch_map(&job, &result);
            }
            self.log(&format!("\n{}", c.bold(&c.green(&t.t("cli.thanks", &[])))));
            if started.elapsed() > Duration::from_secs(30) {
                self.ui.bell();
            }
            if tty && job.s.open_report && !self.args.flag("no-wait") {
                ui::open_path(&lossy(&result.reports.html));
            }
        }
        self.end();
        Ok(())
    }
}

/// The program: returns the exit code.
pub fn run_cli(argv: Vec<String>) -> i32 {
    let config_file = config_path();
    let (cfg, broken) = read_config(&config_file);
    let args = parse_args(&argv);
    let lang = pick_lang(&args, &cfg);
    if crate::gui::wanted(&args, argv.is_empty()) {
        return crate::gui::run(&args, config_file, lang);
    }
    let mut cli = Cli::new(Ui::stdio(), &argv, config_file, cfg, lang);
    if let Err(e) = cli.main_flow(broken) {
        // the language is picked again, from the config as it is on disk now
        let (cfg, _) = read_config(&cli.config_file);
        let t = T::new(pick_lang(&args, &cfg));
        eprintln!("\n{} {}", cli.ui.colors.red(&format!("❌ {}", t.t("cli.error", &[]))), e);
        cli.exit = 1;
        if cli.ui.is_tty_in() && !cli.ui.closed() {
            cli.ui.wait_for_exit(&t);
        } else {
            cli.ui.close_prompts();
        }
    }
    cli.exit
}
