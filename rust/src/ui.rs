//! Console helpers (ui.js): colours, number formatting, prompts that work on a TTY and with piped input, menus, and the
//! status line (spinner + progress bar). Everything is written by hand: no terminal crate.
//!
//! One `Ui` value holds the input reader and the output, so tests can inject both. Answers are read lazily, one line per
//! question, from a buffered reader that lives as long as the `Ui`: nothing is lost between two prompts, and answers
//! piped in advance are still served after the input has ended (a long analysis between two questions).
use crate::i18n::T;
use std::collections::VecDeque;
use std::io::{BufRead, IsTerminal, Read, Write};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// The output shared by the `Ui` and its status line (which draws from its own timer thread).
pub type SharedOut = Arc<Mutex<Box<dyn Write + Send>>>;

/// Longest line we accept from the input; a longer one is cut and its tail read as the next answer.
const MAX_LINE: u64 = 1 << 20;

// ---------- JS string helpers ----------

/// JS `String.prototype.trim` whitespace: not the same set as `char::is_whitespace` (U+0085 is not trimmed, U+FEFF is).
fn js_ws(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

pub fn js_trim(s: &str) -> &str {
    s.trim_matches(js_ws)
}

/// `parseInt(s, 10)`: `None` stands for NaN. Saturates instead of overflowing.
pub fn js_parse_int(s: &str) -> Option<i64> {
    let s = s.trim_start_matches(js_ws);
    let (neg, rest) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let digits: &str = &rest[..rest.bytes().take_while(u8::is_ascii_digit).count()];
    if digits.is_empty() {
        return None;
    }
    let n = digits.bytes().fold(0i64, |a, d| a.saturating_mul(10).saturating_add(i64::from(d - b'0')));
    Some(if neg { -n } else { n })
}

/// `Number.prototype.toFixed`: rounds the exact decimal value half up (Rust's `{:.1}` rounds ties to even: 0.25 gives 0.2, JS 0.3).
fn to_fixed(v: f64, digits: usize) -> String {
    if !v.is_finite() {
        return if v.is_nan() { "NaN".into() } else if v > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    // A double's exact expansion has at most 1074 decimals but a tie needs very few: 60 cannot hide a false tie.
    let full = format!("{:.60}", v.abs());
    let (int, frac) = full.split_once('.').unwrap_or((&full, ""));
    let mut digs: Vec<u8> = int.bytes().chain(frac.bytes().take(digits)).collect();
    if frac.as_bytes().get(digits).is_some_and(|d| *d >= b'5') {
        let mut i = digs.len();
        loop {
            if i == 0 {
                digs.insert(0, b'1');
                break;
            }
            i -= 1;
            if digs[i] == b'9' {
                digs[i] = b'0';
            } else {
                digs[i] += 1;
                break;
            }
        }
    }
    let split = digs.len() - digits;
    let mut out = String::new();
    if v < 0.0 && digs.iter().any(|d| *d != b'0') {
        out.push('-');
    }
    out.push_str(std::str::from_utf8(&digs[..split]).unwrap_or("0"));
    if digits > 0 {
        out.push('.');
        out.push_str(std::str::from_utf8(&digs[split..]).unwrap_or(""));
    }
    out
}

/// `Math.round`: ties go up.
fn js_round(v: f64) -> f64 {
    (v + 0.5).floor()
}

// ---------- number formatting ----------

/// Locale-aware formatters (makeFmt).
#[derive(Clone, Copy, Debug)]
pub struct Fmt {
    fr: bool,
}

pub fn make_fmt(lang: &str) -> Fmt {
    Fmt { fr: lang == "fr" }
}

impl Fmt {
    pub fn num(&self, v: f64, digits: usize) -> String {
        let s = to_fixed(v, digits);
        if self.fr { s.replacen('.', ",", 1) } else { s }
    }

    pub fn bytes(&self, n: f64) -> String {
        let units = if self.fr { ["Ko", "Mo", "Go"] } else { ["KB", "MB", "GB"] };
        if !n.is_finite() {
            return "∞".into();
        }
        if n >= 1073741824.0 {
            format!("{} {}", self.num(n / 1073741824.0, 2), units[2])
        } else if n >= 1048576.0 {
            format!("{} {}", self.num(n / 1048576.0, if n >= 104857600.0 { 0 } else { 1 }), units[1])
        } else {
            format!("{} {}", self.num(n / 1024.0, if n >= 10240.0 { 0 } else { 1 }), units[0])
        }
    }

    pub fn duration(&self, ms: f64) -> String {
        if ms < 60000.0 {
            return format!("{} s", self.num(ms / 1000.0, 1));
        }
        let s = js_round(ms / 1000.0) as i64;
        format!("{} min {:02} s", s / 60, s % 60)
    }

    pub fn clock(&self, ms: f64) -> String {
        let s = js_round(ms / 1000.0).max(0.0) as i64;
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

// ---------- colours ----------

/// Same decision as @colors/colors (supports-colors.js, called without a stream, so a pipe is not a reason by itself):
/// returns whether the colour level is non-zero. NO_COLOR is NOT read, exactly like the JS.
pub fn colors_supported(args: &[String], env: &dyn Fn(&str) -> Option<String>, windows: bool) -> bool {
    let has = |flag: &str| {
        let end = args.iter().position(|a| a == "--").unwrap_or(args.len());
        let want = format!("--{flag}");
        args.iter().position(|a| *a == want).is_some_and(|p| p < end)
    };
    let mut force = None;
    if has("no-color") || has("no-colors") || has("color=false") {
        force = Some(false);
    } else if has("color") || has("colors") || has("color=true") || has("color=always") {
        force = Some(true);
    }
    if let Some(v) = env("FORCE_COLOR") {
        force = Some(v.is_empty() || js_parse_int(&v) != Some(0));
    }
    if force == Some(false) {
        return false;
    }
    if has("color=16m") || has("color=full") || has("color=truecolor") || has("color=256") {
        return true;
    }
    let min = force == Some(true);
    if windows {
        return true;
    }
    if env("CI").is_some() {
        let known = ["TRAVIS", "CIRCLECI", "APPVEYOR", "GITLAB_CI"].iter().any(|k| env(k).is_some()) || env("CI_NAME").as_deref() == Some("codeship");
        return known || min;
    }
    if let Some(v) = env("TEAMCITY_VERSION") {
        return regex::Regex::new(r"^(9\.(0*[1-9]\d*)\.|\d{2,}\.)").is_ok_and(|re| re.is_match(&v));
    }
    if let Some(p) = env("TERM_PROGRAM") {
        match p.as_str() {
            "iTerm.app" | "Hyper" | "Apple_Terminal" => return true,
            _ => {}
        }
    }
    let term = env("TERM").unwrap_or_else(|| "undefined".into()).to_lowercase();
    if term.ends_with("-256") || term.ends_with("-256color") {
        return true;
    }
    if ["screen", "xterm", "vt100", "rxvt"].iter().any(|p| term.starts_with(p)) || ["color", "ansi", "cygwin", "linux"].iter().any(|p| term.contains(p)) {
        return true;
    }
    if env("COLORTERM").is_some() {
        return true;
    }
    min
}

/// The styles of @colors/colors/safe that the app uses. `enabled` is decided once at start.
#[derive(Clone, Copy, Debug)]
pub struct Colors {
    pub enabled: bool,
}

impl Colors {
    /// Colours as the JS would decide them for this process.
    pub fn detect() -> Colors {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let env = |k: &str| std::env::var_os(k).map(|v| v.to_string_lossy().into_owned());
        Colors { enabled: colors_supported(&args, &env, cfg!(windows)) }
    }

    /// open + text + close; the close code inside the text is replaced by the open one and each run of line breaks is
    /// closed and reopened, like colors.js does.
    fn style(&self, s: &str, open: &str, close: &str) -> String {
        if !self.enabled || s.is_empty() {
            return s.to_string();
        }
        let s = s.replace(close, open);
        let mut out = String::with_capacity(s.len() + 16);
        out.push_str(open);
        let mut in_break = false;
        for c in s.chars() {
            let brk = c == '\r' || c == '\n';
            if brk && !in_break {
                out.push_str(close);
            } else if !brk && in_break {
                out.push_str(open);
            }
            in_break = brk;
            out.push(c);
        }
        if in_break {
            out.push_str(open);
        }
        out.push_str(close);
        out
    }

    pub fn gray(&self, s: &str) -> String {
        self.style(s, "\x1b[90m", "\x1b[39m")
    }
    pub fn green(&self, s: &str) -> String {
        self.style(s, "\x1b[32m", "\x1b[39m")
    }
    pub fn red(&self, s: &str) -> String {
        self.style(s, "\x1b[31m", "\x1b[39m")
    }
    pub fn white(&self, s: &str) -> String {
        self.style(s, "\x1b[37m", "\x1b[39m")
    }
    pub fn yellow(&self, s: &str) -> String {
        self.style(s, "\x1b[33m", "\x1b[39m")
    }
    pub fn cyan(&self, s: &str) -> String {
        self.style(s, "\x1b[36m", "\x1b[39m")
    }
    pub fn bold(&self, s: &str) -> String {
        self.style(s, "\x1b[1m", "\x1b[22m")
    }
}

// ---------- platform bits ----------

#[cfg(windows)]
mod sys {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(which: u32) -> *mut c_void;
        fn GetConsoleMode(h: *mut c_void, mode: *mut u32) -> i32;
        fn SetConsoleMode(h: *mut c_void, mode: u32) -> i32;
        fn SetConsoleOutputCP(cp: u32) -> i32;
        fn GetConsoleScreenBufferInfo(h: *mut c_void, info: *mut [i16; 11]) -> i32;
    }
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;

    /// Node does this on its own: without virtual-terminal processing the console prints the escape codes as text.
    pub fn prepare_console() {
        // SAFETY: plain Win32 calls on the process's own console handle; the mode pointer is a live local
        unsafe {
            let h = GetStdHandle(STD_OUTPUT_HANDLE);
            let mut mode = 0u32;
            if GetConsoleMode(h, &mut mode) != 0 {
                SetConsoleMode(h, mode | 0x0004); // ENABLE_VIRTUAL_TERMINAL_PROCESSING
                SetConsoleOutputCP(65001); // block characters and accents
            }
        }
    }

    pub fn columns() -> Option<usize> {
        // SAFETY: the buffer is the 22 bytes CONSOLE_SCREEN_BUFFER_INFO needs (11 x i16), live for the call
        unsafe {
            let mut info = [0i16; 11];
            if GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE), &mut info) == 0 {
                return None;
            }
            // srWindow.Left = info[5], srWindow.Right = info[7]
            usize::try_from(i32::from(info[7]) - i32::from(info[5]) + 1).ok()
        }
    }
}

#[cfg(all(unix, any(target_os = "linux", target_os = "android", target_os = "macos")))]
mod sys {
    use std::os::raw::{c_int, c_ulong};
    extern "C" {
        fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    }
    #[cfg(target_os = "macos")]
    const TIOCGWINSZ: c_ulong = 0x4008_7468;
    #[cfg(not(target_os = "macos"))]
    const TIOCGWINSZ: c_ulong = 0x5413;

    pub fn prepare_console() {}

    pub fn columns() -> Option<usize> {
        let mut ws = [0u16; 4]; // struct winsize: rows, cols, xpixel, ypixel
        // SAFETY: TIOCGWINSZ writes one `struct winsize` (4 x u16) into the pointer, which is live for the call
        let ok = unsafe { ioctl(1, TIOCGWINSZ, ws.as_mut_ptr()) } == 0;
        (ok && ws[1] > 0).then_some(usize::from(ws[1]))
    }
}

#[cfg(not(any(windows, all(unix, any(target_os = "linux", target_os = "android", target_os = "macos")))))]
mod sys {
    pub fn prepare_console() {}
    pub fn columns() -> Option<usize> {
        None
    }
}

fn write_out(out: &SharedOut, s: &str) {
    // A closed pipe must not panic the program (println! would): ignore write errors.
    if let Ok(mut w) = out.lock() {
        let _ = w.write_all(s.as_bytes());
        let _ = w.flush();
    }
}

// ---------- the Ui ----------

pub struct UiOptions {
    /// stdin is a terminal: the terminal echoes the typed line, so we do not echo it.
    pub in_tty: bool,
    /// stdout is a terminal: the status line animates, the bell rings.
    pub out_tty: bool,
    /// Width of the console, asked at each use (it can be resized); `None` or 0 means unknown (100 is assumed).
    pub columns: Arc<dyn Fn() -> Option<usize> + Send + Sync>,
    pub colors: Colors,
}

pub struct Ui {
    input: Box<dyn BufRead + Send>,
    out: SharedOut,
    in_tty: bool,
    out_tty: bool,
    columns: Arc<dyn Fn() -> Option<usize> + Send + Sync>,
    pub colors: Colors,
    /// The input ended or `close_prompts` was called: no more reading, queued answers are still served.
    closed: bool,
    queued: VecDeque<String>,
}

/// One entry of `choose`.
pub struct Choice<V> {
    pub label: String,
    pub hint: Option<String>,
    pub value: V,
}

impl Ui {
    /// The real console: stdin / stdout of the process.
    pub fn stdio() -> Ui {
        sys::prepare_console();
        let out: Box<dyn Write + Send> = Box::new(std::io::stdout());
        Ui::new(
            Box::new(std::io::BufReader::new(std::io::stdin())),
            out,
            UiOptions { in_tty: std::io::stdin().is_terminal(), out_tty: std::io::stdout().is_terminal(), columns: Arc::new(sys::columns), colors: Colors::detect() },
        )
    }

    pub fn new(input: Box<dyn BufRead + Send>, out: Box<dyn Write + Send>, o: UiOptions) -> Ui {
        Ui { input, out: Arc::new(Mutex::new(out)), in_tty: o.in_tty, out_tty: o.out_tty, columns: o.columns, colors: o.colors, closed: false, queued: VecDeque::new() }
    }

    /// The shared output, for code that prints from other threads.
    pub fn out(&self) -> SharedOut {
        self.out.clone()
    }

    pub fn print(&self, s: &str) {
        write_out(&self.out, s);
    }

    /// console.log
    pub fn println(&self, s: &str) {
        write_out(&self.out, &format!("{s}\n"));
    }

    /// True once the input has ended (or the prompts were closed).
    pub fn closed(&self) -> bool {
        self.closed
    }

    pub fn is_tty_in(&self) -> bool {
        self.in_tty
    }

    pub fn is_tty_out(&self) -> bool {
        self.out_tty
    }

    /// Next line of the input, split like readline does (LF, CRLF and a lone CR end a line; the last line may have no
    /// terminator). `None` at the end of the input.
    fn read_line(&mut self) -> Option<String> {
        loop {
            if let Some(l) = self.queued.pop_front() {
                return Some(l);
            }
            if self.closed {
                return None;
            }
            let mut buf = Vec::new();
            match (&mut self.input).take(MAX_LINE).read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => {
                    self.closed = true;
                    return None;
                }
                Ok(_) => {}
            }
            if buf.last() == Some(&b'\n') {
                buf.pop();
            }
            let text = String::from_utf8_lossy(&buf).into_owned();
            let mut parts: Vec<&str> = text.split('\r').collect();
            if parts.len() > 1 && parts.last() == Some(&"") {
                parts.pop(); // "a\r" (the \r of a CRLF): not an extra empty line
            }
            self.queued.extend(parts.into_iter().map(str::to_string));
        }
    }

    /// Line-buffered question: answers piped in advance are served in order, even after the input has ended.
    pub fn ask(&mut self, question: &str, t: &T) -> Result<String, String> {
        let c = self.colors;
        self.print(&format!("{} {} {} ", c.gray("-"), question, c.gray(">")));
        match self.read_line() {
            Some(l) => {
                if !self.in_tty {
                    self.println(&l); // the terminal echoes by itself, a pipe does not
                }
                Ok(l)
            }
            None => Err(t.t("cli.inputClosed", &[])),
        }
    }

    /// Asks again until `validate` returns `None`; returns the unquoted answer.
    pub fn ask_until(&mut self, question: &str, validate: impl Fn(&str) -> Option<String>, t: &T) -> Result<String, String> {
        loop {
            let raw = unquote(&self.ask(question, t)?);
            match validate(&raw) {
                None => return Ok(raw),
                Some(err) => self.println(&self.colors.red(&format!("  {err}"))),
            }
        }
    }

    /// Free-text question with a proposal: Enter keeps `def`. A closed input (piped answers used up) also keeps it.
    pub fn ask_default(&mut self, question: &str, def: &str, t: &T) -> String {
        let q = if def.is_empty() { question.to_string() } else { format!("{question} {}", self.colors.gray(&format!("[{def}]"))) };
        match self.ask(&q, t) {
            Err(_) => def.to_string(),
            Ok(a) => if js_trim(&a).is_empty() { def.to_string() } else { js_trim(&a).to_string() },
        }
    }

    pub fn ask_yn(&mut self, question: &str, def: Option<bool>, t: &T) -> Result<bool, String> {
        let c = self.colors;
        let y = if t.lang() == "fr" { "o" } else { "y" };
        let (yes, no) = match def {
            None => (y.to_string(), "n"),
            Some(true) => (y.to_uppercase(), "n"),
            Some(false) => (y.to_string(), "N"),
        };
        let hint = format!("{}{}{}{}{}", c.white("["), c.green(&yes), c.white("/"), c.red(no), c.white("]"));
        loop {
            let a = js_trim(&self.ask(&format!("{question} {hint}"), t)?).to_lowercase();
            if a.is_empty() {
                if let Some(d) = def {
                    return Ok(d);
                }
            }
            if ["y", "yes", "o", "oui"].contains(&a.as_str()) {
                return Ok(true);
            }
            if ["n", "no", "non"].contains(&a.as_str()) {
                return Ok(false);
            }
            self.println(&c.red(&format!("  {}", t.t("cli.invalidYN", &[]))));
        }
    }

    /// Numbered menu. Enter picks `def` (a value) when given. `zero` adds a "0) ..." entry (quit / back) that gives `None`.
    pub fn choose<V: Clone + PartialEq>(&mut self, title: &str, options: &[Choice<V>], def: Option<&V>, zero: Option<&str>, t: &T) -> Result<Option<V>, String> {
        let c = self.colors;
        let zero = zero.filter(|z| !z.is_empty());
        self.println(&format!("\n{}", c.white(title)));
        for (i, o) in options.iter().enumerate() {
            let hint = o.hint.as_deref().filter(|h| !h.is_empty()).map(|h| c.gray(&format!("  ({h})"))).unwrap_or_default();
            self.println(&format!("  {}) {}{}", c.cyan(&format!("{:>2}", i + 1)), c.white(&o.label), hint));
        }
        if let Some(z) = zero {
            self.println(&format!("  {}) {}", c.cyan(" 0"), c.gray(z)));
        }
        let def_index = def.and_then(|d| options.iter().position(|o| o.value == *d));
        loop {
            let prompt = def_index.map_or_else(|| "#".to_string(), |i| format!("[{}]", i + 1));
            let a = js_trim(&self.ask(&prompt, t)?).to_string();
            if a.is_empty() {
                if let Some(i) = def_index {
                    return Ok(Some(options[i].value.clone()));
                }
                if zero.is_some() {
                    return Ok(None);
                }
            }
            if a == "0" && zero.is_some() {
                return Ok(None);
            }
            // String(parseInt(a)) === a: canonical decimal only ("01", "+1", "1x" are refused)
            if let Ok(n) = a.parse::<usize>() {
                if n.to_string() == a && n >= 1 && n <= options.len() {
                    return Ok(Some(options[n - 1].value.clone()));
                }
            }
            self.println(&c.red(&format!("  {}", t.t("cli.invalidChoice", &[]))));
        }
    }

    /// Stops reading. Answers already read are still served; any further question gets "input closed".
    pub fn close_prompts(&mut self) {
        self.closed = true;
    }

    /// "Press Enter" at the end of a run started from Explorer, so the window stays open: waits for one line (or the end of input).
    pub fn wait_for_exit(&mut self, t: &T) {
        self.println(&self.colors.gray(&format!("\n{}", t.t("cli.pressEnter", &[]))));
        self.close_prompts();
        let mut buf = Vec::new();
        let _ = (&mut self.input).take(MAX_LINE).read_until(b'\n', &mut buf);
    }

    /// Terminal bell, on a terminal only.
    pub fn bell(&self) {
        if self.out_tty {
            self.print("\x07");
        }
    }
}

/// Trim, then drop one pair of surrounding quotes (a path dragged into the console).
pub fn unquote(v: &str) -> String {
    let s = js_trim(v);
    let s = s.strip_prefix('"').unwrap_or(s);
    let s = s.strip_suffix('"').unwrap_or(s);
    let s = s.strip_prefix('\'').unwrap_or(s);
    s.strip_suffix('\'').unwrap_or(s).to_string()
}

/// Open a file or a folder with the default application. False if it could not be started.
pub fn open_path(target: &str) -> bool {
    use std::process::{Command, Stdio};
    // explorer.exe by absolute path, never "cmd /c start": a file name containing & or ^ must never reach a shell, and a
    // bare name is looked up in the current folder first (the folder of the map when Explorer starts us).
    let program = if cfg!(windows) {
        let root = std::env::var("SystemRoot").or_else(|_| std::env::var("windir")).unwrap_or_else(|_| "C:\\Windows".into());
        std::path::Path::new(&root).join("explorer.exe").to_string_lossy().into_owned()
    } else if cfg!(target_os = "macos") {
        "open".to_string()
    } else {
        "xdg-open".to_string()
    };
    let mut cmd = Command::new(program);
    cmd.arg(target).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    match cmd.spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait(); // reaped, never waited for by the caller
            });
            true
        }
        Err(_) => false,
    }
}

// ---------- status line: spinner + progress bar ----------

/// What the bar shows (bytes done / total and the current file).
#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub current: String,
}

struct StatusState {
    msg: String,
    bar: Option<Progress>,
    frame: usize,
    started: Instant,
    last_printed: String,
    last_decile: i64,
    stopped: bool,
}

struct StatusInner {
    out: SharedOut,
    colors: Colors,
    fmt: Fmt,
    eta: String,
    tty: bool,
    columns: Arc<dyn Fn() -> Option<usize> + Send + Sync>,
    state: Mutex<StatusState>,
}

/// Spinner / progress bar on a terminal (redrawn every 100 ms by a timer thread); plain lines, once per step and per 10 %, otherwise.
/// Shareable between threads: `phase` and `progress` take `&self`.
pub struct Status {
    inner: Arc<StatusInner>,
    wake: Arc<(Mutex<bool>, Condvar)>,
    timer: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Ui {
    pub fn create_status(&self, t: &T, fmt: Fmt) -> Status {
        let inner = Arc::new(StatusInner {
            out: self.out.clone(),
            colors: self.colors,
            fmt,
            eta: t.t("progress.eta", &[]),
            tty: self.out_tty,
            columns: self.columns.clone(),
            state: Mutex::new(StatusState { msg: String::new(), bar: None, frame: 0, started: Instant::now(), last_printed: String::new(), last_decile: -1, stopped: false }),
        });
        let wake = Arc::new((Mutex::new(false), Condvar::new()));
        let timer = inner.tty.then(|| {
            let (inner, wake) = (inner.clone(), wake.clone());
            std::thread::spawn(move || loop {
                let (lock, cv) = &*wake;
                let Ok(guard) = lock.lock() else { return };
                let Ok((guard, _)) = cv.wait_timeout_while(guard, Duration::from_millis(100), |stop| !*stop) else { return };
                if *guard {
                    return;
                }
                drop(guard);
                inner.draw();
            })
        });
        Status { inner, wake, timer: Mutex::new(timer) }
    }
}

impl StatusInner {
    fn columns(&self) -> usize {
        (self.columns)().filter(|c| *c > 0).unwrap_or(100)
    }

    fn width(&self) -> usize {
        self.columns().saturating_sub(2).max(40)
    }

    /// Draws one frame; the state lock is held by the caller.
    fn draw_locked(&self, st: &mut StatusState) {
        if st.stopped {
            return;
        }
        let c = self.colors;
        let width = self.width();
        if let Some(bar) = st.bar.as_ref().filter(|b| b.total_bytes > 0) {
            let (done, total) = (bar.done_bytes as f64, bar.total_bytes as f64);
            let ratio = (done / total).min(1.0);
            let cells = 22usize;
            let full = js_round(ratio * cells as f64) as usize;
            let elapsed = st.started.elapsed().as_secs_f64();
            let speed = if elapsed > 0.5 { done / elapsed } else { 0.0 };
            let eta = if speed > 0.0 { (total - done) / speed * 1000.0 } else { 0.0 };
            let short = format!("{}{} {:>3}%", "█".repeat(full), "░".repeat(cells - full), js_round(ratio * 100.0) as i64);
            let mut long = format!("{short}  {} / {}", self.fmt.bytes(done), self.fmt.bytes(total));
            if speed > 0.0 {
                long.push_str(&format!("  {}/s  {} {}", self.fmt.bytes(speed), self.eta, self.fmt.clock(eta)));
            }
            let head = if long.chars().count() + 2 < self.columns() { long } else { short }; // narrow console: bar and percentage only
            let head_len = head.chars().count();
            let room = (width as i64) - (head_len as i64) - 4;
            let cur_len = bar.current.chars().count() as i64;
            let file = if room > 12 && !bar.current.is_empty() {
                if cur_len > room {
                    let keep = (room - 1) as usize;
                    format!("  …{}", bar.current.chars().skip(cur_len as usize - keep).collect::<String>())
                } else {
                    format!("  {}", bar.current)
                }
            } else {
                String::new()
            };
            let (a, b): (String, String) = (head.chars().take(cells).collect(), head.chars().skip(cells).collect());
            let pad = (width as i64 - head_len as i64 - file.chars().count() as i64 - 2).max(0) as usize;
            write_out(&self.out, &format!("\r{} {}{}{}{}", c.gray("-"), c.green(&a), c.white(&b), c.gray(&file), " ".repeat(pad)));
            return;
        }
        let line: String = st.msg.chars().take(width - 6).collect();
        let padded = format!("- {line:<w$}", w = width - 6);
        let spin = ["|", "/", "-", "\\"][st.frame % 4];
        st.frame += 1;
        write_out(&self.out, &format!("\r{} {}", c.gray(&padded), c.white(spin)));
    }

    fn draw(&self) {
        if let Ok(mut st) = self.state.lock() {
            self.draw_locked(&mut st);
        }
    }
}

impl Status {
    /// A new step. `quiet` keeps it out of the plain (non-terminal) output.
    pub fn phase(&self, m: &str, quiet: bool) {
        let i = &self.inner;
        let Ok(mut st) = i.state.lock() else { return };
        let changed = m != st.msg || st.bar.is_some();
        st.msg = m.to_string();
        st.bar = None;
        if i.tty {
            if changed {
                i.draw_locked(&mut st); // right away: the next step may keep the machine busy for a while
            }
        } else if !quiet && m != st.last_printed {
            st.last_printed = m.to_string();
            write_out(&i.out, &format!("{}\n", i.colors.gray(&format!("- {m}"))));
        }
    }

    pub fn progress(&self, p: Progress) {
        let i = &self.inner;
        let Ok(mut st) = i.state.lock() else { return };
        if st.bar.is_none() {
            st.started = Instant::now();
        }
        let (done, total) = (p.done_bytes, p.total_bytes);
        st.bar = Some(p);
        if !i.tty && total > 0 {
            let decile = ((done as f64 / total as f64) * 10.0).floor() as i64;
            if decile != st.last_decile {
                st.last_decile = decile;
                let line = format!("  {}%  {} / {}", decile * 10, i.fmt.bytes(done as f64), i.fmt.bytes(total as f64));
                write_out(&i.out, &format!("{}\n", i.colors.gray(&line)));
            }
        }
    }

    /// Stops the timer and wipes the line (terminal only). Safe to call twice.
    pub fn stop(&self) {
        let i = &self.inner;
        if let Ok(mut st) = i.state.lock() {
            if st.stopped {
                return;
            }
            st.stopped = true;
            if i.tty {
                write_out(&i.out, &format!("\r{}\r", " ".repeat(i.width() + 1)));
            }
        }
        let (lock, cv) = &*self.wake;
        if let Ok(mut stop) = lock.lock() {
            *stop = true;
            cv.notify_all();
        }
        if let Ok(mut h) = self.timer.lock() {
            if let Some(h) = h.take() {
                let _ = h.join();
            }
        }
    }
}

impl Drop for Status {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[derive(Clone, Default)]
    struct Buf(Arc<Mutex<Vec<u8>>>);
    impl Write for Buf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Buf {
        fn text(&self) -> String {
            String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
        }
    }

    fn ui_with(input: &str, tty_out: bool, color: bool) -> (Ui, Buf) {
        let buf = Buf::default();
        let ui = Ui::new(
            Box::new(Cursor::new(input.as_bytes().to_vec())),
            Box::new(buf.clone()),
            UiOptions { in_tty: false, out_tty: tty_out, columns: Arc::new(|| Some(100)), colors: Colors { enabled: color } },
        );
        (ui, buf)
    }

    fn en() -> T {
        T::new("en")
    }

    #[test]
    fn formatters_follow_the_language() {
        let (fr, en) = (make_fmt("fr"), make_fmt("en"));
        assert_eq!(fr.bytes(1610612736.0), "1,50 Go");
        assert_eq!(en.bytes(1610612736.0), "1.50 GB");
        assert_eq!(en.bytes(5.0 * 1048576.0), "5.0 MB");
        assert_eq!(en.bytes(2048.0), "2.0 KB");
        assert_eq!(en.duration(2500.0), "2.5 s");
        assert_eq!(fr.duration(125000.0), "2 min 05 s");
        assert_eq!(en.clock(65000.0), "01:05");
        assert_eq!(en.bytes(f64::INFINITY), "∞");
        assert_eq!(en.bytes(200.0 * 1048576.0), "200 MB");
    }

    #[test]
    fn to_fixed_rounds_ties_up_like_js() {
        // (0.25).toFixed(1) === "0.3", (1.005).toFixed(2) === "1.00" (the double is below the tie), (2.5).toFixed(0) === "3"
        assert_eq!(to_fixed(0.25, 1), "0.3");
        assert_eq!(to_fixed(1.005, 2), "1.00");
        assert_eq!(to_fixed(2.5, 0), "3");
        assert_eq!(to_fixed(9.95, 1), "9.9"); // 9.95 is 9.949999...
        assert_eq!(to_fixed(0.125, 2), "0.13");
        assert_eq!(to_fixed(99.96, 1), "100.0");
        assert_eq!(to_fixed(0.0, 1), "0.0");
        assert_eq!(make_fmt("en").bytes(256.0), "0.3 KB");
    }

    #[test]
    fn unquote_and_trim_like_js() {
        assert_eq!(unquote("  \"C:\\a b\\x.bsp\"  "), "C:\\a b\\x.bsp");
        assert_eq!(unquote("'x'"), "x");
        assert_eq!(unquote("\"'x'\""), "x");
        assert_eq!(unquote("\""), "");
        assert_eq!(unquote("\u{feff} a \u{a0}"), "a");
        assert_eq!(js_trim("\u{85}a"), "\u{85}a"); // NEL is not JS whitespace
        assert_eq!(js_parse_int(" 12abc"), Some(12));
        assert_eq!(js_parse_int("abc"), None);
        assert_eq!(js_parse_int("-0"), Some(0));
    }

    #[test]
    fn answers_piped_in_advance_are_served_in_order_after_the_input_ended() {
        // JS test: ask q1, a long wait, ask q2 -> "GOT x y" and q2 printed
        let (mut ui, buf) = ui_with("x\ny\n", false, false);
        let a = ui.ask("q1", &en()).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        let b = ui.ask("q2", &en()).unwrap();
        assert_eq!((a.as_str(), b.as_str()), ("x", "y"));
        assert_eq!(buf.text(), "- q1 > x\n- q2 > y\n");
        assert!(ui.ask("q3", &en()).is_err());
        assert!(ui.closed());
    }

    #[test]
    fn lines_split_like_readline_and_the_last_one_needs_no_newline() {
        let (mut ui, _) = ui_with("a\r\nb\rc\n\nlast", false, false);
        let got: Vec<String> = (0..5).map(|_| ui.ask("q", &en()).unwrap()).collect();
        assert_eq!(got, ["a", "b", "c", "", "last"]);
        assert_eq!(ui.ask("q", &en()).unwrap_err(), en().t("cli.inputClosed", &[]));
    }

    #[test]
    fn tty_input_is_not_echoed() {
        let buf = Buf::default();
        let mut ui = Ui::new(Box::new(Cursor::new(b"hi\n".to_vec())), Box::new(buf.clone()), UiOptions { in_tty: true, out_tty: true, columns: Arc::new(|| None), colors: Colors { enabled: false } });
        assert_eq!(ui.ask("q", &en()).unwrap(), "hi");
        assert_eq!(buf.text(), "- q > ");
    }

    #[test]
    fn close_prompts_refuses_further_reads() {
        let (mut ui, _) = ui_with("a\nb\n", false, false);
        assert_eq!(ui.ask("q", &en()).unwrap(), "a");
        ui.close_prompts();
        assert!(ui.ask("q", &en()).is_err());
    }

    #[test]
    fn ask_until_ask_default_and_yes_no() {
        let (mut ui, buf) = ui_with("\"bad\"\n'good'\n", false, false);
        let v = ui.ask_until("q", |s| if s == "good" { None } else { Some(format!("no {s}")) }, &en()).unwrap();
        assert_eq!(v, "good");
        assert!(buf.text().contains("  no bad\n"));

        let (mut ui, _) = ui_with("\n  mine \n", false, false);
        assert_eq!(ui.ask_default("q", "def", &en()), "def");
        assert_eq!(ui.ask_default("q", "def", &en()), "mine");
        assert_eq!(ui.ask_default("q", "def", &en()), "def"); // input closed keeps the proposal

        let (mut ui, buf) = ui_with("\nmaybe\nOUI\nn\n", false, false);
        assert!(ui.ask_yn("go?", Some(true), &en()).unwrap());
        assert!(ui.ask_yn("go?", None, &en()).unwrap());
        assert!(buf.text().contains(&en().t("cli.invalidYN", &[])));
        assert!(!ui.ask_yn("go?", None, &en()).unwrap());
        assert!(ui.ask_yn("go?", Some(false), &en()).is_err());
        let (mut ui, buf) = ui_with("o\n", false, true);
        assert!(ui.ask_yn("q", Some(false), &T::new("fr")).unwrap());
        assert!(buf.text().contains("\x1b[32mo\x1b[39m") && buf.text().contains("\x1b[31mN\x1b[39m"));
    }

    fn opts() -> Vec<Choice<&'static str>> {
        vec![Choice { label: "One".into(), hint: Some("first".into()), value: "a" }, Choice { label: "Two".into(), hint: None, value: "b" }]
    }

    #[test]
    fn choose_menu() {
        let (mut ui, buf) = ui_with("\n2\n0\nx\n01\n3\n1\n\n", false, false);
        assert_eq!(ui.choose("T", &opts(), Some(&"a"), Some("quit"), &en()).unwrap(), Some("a")); // Enter -> default
        assert_eq!(ui.choose("T", &opts(), None, Some("quit"), &en()).unwrap(), Some("b"));
        assert_eq!(ui.choose("T", &opts(), None, Some("quit"), &en()).unwrap(), None); // 0
        assert_eq!(ui.choose("T", &opts(), None, None, &en()).unwrap(), Some("a")); // x, 01, 3 refused, then 1
        assert_eq!(ui.choose("T", &opts(), None, Some("quit"), &en()).unwrap(), None); // Enter without default, with zero
        let t = buf.text();
        assert!(t.contains("\n T\n") || t.contains("\nT\n"));
        assert!(t.contains("   1) One  (first)\n") || t.contains(" 1) One  (first)\n"));
        assert!(t.contains(" 0) quit\n"));
        assert_eq!(t.matches(&en().t("cli.invalidChoice", &[])).count(), 3);
        assert!(t.contains("- [1] > ") && t.contains("- # > "));
    }

    #[test]
    fn colors_decision_matches_colors_js() {
        let none: Vec<String> = vec![];
        let env = |pairs: &'static [(&'static str, &'static str)]| move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
        assert!(!colors_supported(&none, &env(&[]), false)); // no TERM, nothing: off
        assert!(colors_supported(&none, &env(&[("TERM", "xterm-256color")]), false)); // even when piped: no stream is given in the JS
        assert!(!colors_supported(&none, &env(&[("TERM", "xterm"), ("FORCE_COLOR", "0")]), false));
        assert!(colors_supported(&none, &env(&[("FORCE_COLOR", "")]), false));
        assert!(colors_supported(&none, &env(&[("FORCE_COLOR", "abc")]), false)); // parseInt NaN !== 0
        assert!(!colors_supported(&none, &env(&[("FORCE_COLOR", "00")]), false));
        assert!(colors_supported(&["--color".into()], &env(&[]), false));
        assert!(!colors_supported(&["--no-color".into()], &env(&[("TERM", "xterm")]), true));
        assert!(!colors_supported(&["--".into(), "--color".into()], &env(&[]), false)); // after the terminator
        assert!(colors_supported(&none, &env(&[]), true)); // Windows
        assert!(!colors_supported(&none, &env(&[("CI", "1"), ("TERM", "xterm")]), false));
        assert!(colors_supported(&none, &env(&[("CI", "1"), ("GITLAB_CI", "1")]), false));
        assert!(colors_supported(&none, &env(&[("TEAMCITY_VERSION", "2019.1.2")]), false));
        assert!(!colors_supported(&none, &env(&[("TEAMCITY_VERSION", "8.1.1")]), false));
        assert!(colors_supported(&none, &env(&[("COLORTERM", "truecolor")]), false));
        assert!(!colors_supported(&none, &env(&[("TERM", "dumb")]), false));
    }

    #[test]
    fn styles_match_colors_js() {
        let on = Colors { enabled: true };
        assert_eq!(on.gray("a"), "\x1b[90ma\x1b[39m");
        assert_eq!(on.bold("a"), "\x1b[1ma\x1b[22m");
        assert_eq!(on.gray(""), "");
        assert_eq!(on.red("a\nb"), "\x1b[31ma\x1b[39m\n\x1b[31mb\x1b[39m");
        assert_eq!(on.red("a\x1b[39mb"), "\x1b[31ma\x1b[31mb\x1b[39m");
        assert_eq!(Colors { enabled: false }.green("a"), "a");
    }

    #[test]
    fn status_without_a_terminal_prints_each_step_once_and_each_tenth() {
        let (ui, buf) = ui_with("", false, false);
        let fmt = make_fmt("en");
        let st = ui.create_status(&en(), fmt);
        st.phase("Reading", false);
        st.phase("Reading", false);
        st.phase("Quiet", true);
        st.phase("Reading", false); // differs from the last quiet one but not from the last printed
        for done in [0u64, 5, 10, 50, 100] {
            st.progress(Progress { done_bytes: done * 1024, total_bytes: 100 * 1024, current: "f".into() });
        }
        st.progress(Progress { done_bytes: 0, total_bytes: 0, current: String::new() });
        st.stop();
        assert_eq!(buf.text(), "- Reading\n  0%  0.0 KB / 100 KB\n  10%  10 KB / 100 KB\n  50%  50 KB / 100 KB\n  100%  100 KB / 100 KB\n");
    }

    #[test]
    fn status_on_a_terminal_draws_the_spinner_and_the_bar() {
        let (ui, buf) = ui_with("", true, false);
        let st = ui.create_status(&en(), make_fmt("en"));
        st.phase("Scanning", false);
        let first = buf.text();
        assert!(first.starts_with("\r- Scanning"), "{first:?}");
        assert!(first.ends_with(" |"), "{first:?}");
        assert_eq!(first.chars().count(), 1 + 2 + 98 - 6 + 1 + 1, "{first:?}"); // \r, "- ", width-6 padded, " ", frame
        st.progress(Progress { done_bytes: 512 * 1024, total_bytes: 1024 * 1024, current: "materials/a.vtf".into() });
        st.inner.draw();
        let text = buf.text();
        assert!(text.contains("███████████░░░░░░░░░░░  50%  512 KB / 1.0 MB"), "{text:?}");
        assert!(text.contains("materials/a.vtf"));
        st.stop();
        assert!(buf.text().ends_with(&format!("\r{}\r", " ".repeat(99))));
        let n = buf.text().len();
        st.inner.draw();
        assert_eq!(buf.text().len(), n, "nothing is drawn after stop");
    }

    #[test]
    fn status_timer_redraws_on_a_terminal() {
        let (ui, buf) = ui_with("", true, false);
        let st = ui.create_status(&en(), make_fmt("en"));
        st.phase("x", false);
        std::thread::sleep(Duration::from_millis(350));
        st.stop();
        assert!(buf.text().matches('\r').count() >= 3);
    }

    #[test]
    fn bell_only_on_a_terminal() {
        let (ui, buf) = ui_with("", false, false);
        ui.bell();
        assert_eq!(buf.text(), "");
        let (ui, buf) = ui_with("", true, false);
        ui.bell();
        assert_eq!(buf.text(), "\x07");
    }

    #[test]
    fn wait_for_exit_reads_one_line() {
        let (mut ui, buf) = ui_with("\n", false, false);
        ui.wait_for_exit(&en());
        assert!(buf.text().contains(&en().t("cli.pressEnter", &[])));
        assert!(ui.closed());
    }
}
