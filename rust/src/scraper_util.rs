//! Helpers of the scraper that mirror JavaScript semantics on purpose: `String.prototype.trim` / `toLowerCase`,
//! Node's `path.extname`, UTF-16 string ordering, insertion-ordered collections (`Set` / `Map`) and an ordered JSON value
//! whose output is byte for byte what `JSON.stringify` writes.

use std::borrow::Cow;
use std::collections::HashMap;
use std::rc::Rc;

// ---------- strings ----------

/// JS `String.prototype.trim`: no U+0085, but U+FEFF counts as white space.
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}')
}

/// Control characters (but not tab / line feed) and U+009B: text taken from map / addon files ends up in the console and
/// the reports, so terminal escape sequences must go.
fn is_dirty(c: char) -> bool {
    matches!(c, '\0'..='\x08' | '\x0b'..='\x1f' | '\x7f' | '\u{9b}')
}

pub fn clean(s: &str) -> Cow<'_, str> {
    if s.chars().any(is_dirty) {
        Cow::Owned(s.chars().filter(|&c| !is_dirty(c)).collect())
    } else {
        Cow::Borrowed(s)
    }
}

/// Number of UTF-16 code units (what JS calls `length`).
pub fn utf16_len(s: &str) -> usize {
    if s.is_ascii() { s.len() } else { s.encode_utf16().count() }
}

/// `s.slice(0, n)` in UTF-16 units; a surrogate pair cut in two is dropped (a Rust string cannot hold half of it).
pub fn slice_utf16(s: &str, n: usize) -> String {
    if s.is_ascii() {
        return s[..s.len().min(n)].to_string();
    }
    let mut out = String::new();
    let mut units = 0;
    for c in s.chars() {
        units += c.len_utf16();
        if units > n {
            break;
        }
        out.push(c);
    }
    out
}

/// JS ordering of strings (UTF-16 code units), which differs from the UTF-8 byte order above U+FFFF.
pub fn js_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    if a.is_ascii() && b.is_ascii() {
        a.cmp(b)
    } else {
        a.encode_utf16().cmp(b.encode_utf16())
    }
}

/// Normalise a game-relative path: forward slashes, no leading ./ or /, lowercase.
pub fn norm(p: &str) -> String {
    norm_cow(p).into_owned()
}

/// Like `norm`, without allocating when the path already is normal (most of them are).
pub fn norm_cow(p: &str) -> Cow<'_, str> {
    if is_normal(p) {
        return Cow::Borrowed(p);
    }
    let cleaned = clean(p);
    let t = js_trim(&cleaned);
    let mut s = String::with_capacity(t.len());
    let mut last_slash = false;
    for c in t.chars() {
        let c = if c == '\\' { '/' } else { c };
        if c == '/' {
            if last_slash {
                continue;
            }
            last_slash = true;
        } else {
            last_slash = false;
        }
        s.push(c);
    }
    // ^(\.\/|\/)+
    let mut rest = s.as_str();
    loop {
        if let Some(r) = rest.strip_prefix("./") {
            rest = r;
        } else if let Some(r) = rest.strip_prefix('/') {
            rest = r;
        } else {
            break;
        }
    }
    Cow::Owned(rest.to_lowercase())
}

/// True when `norm` would return the string unchanged: ASCII, lowercase, no control characters, no "//", no leading
/// "./" or "/", nothing to trim.
fn is_normal(p: &str) -> bool {
    let b = p.as_bytes();
    if b.is_empty() || b[0] == b'/' || b[0] == b' ' || b[b.len() - 1] == b' ' || (b[0] == b'.' && b.get(1) == Some(&b'/')) {
        return false;
    }
    let mut prev = 0u8;
    for &c in b {
        if !(0x20..0x80).contains(&c) || c == 0x7f || c.is_ascii_uppercase() || c == b'\\' || (c == b'/' && prev == b'/') {
            return false;
        }
        prev = c;
    }
    true
}

/// A game-relative path taken from untrusted data (map, material, model, addon) must stay inside the folder it is joined to.
pub fn is_safe_rel(key: &str) -> bool {
    if key.is_empty() || utf16_len(key) > 400 || key.starts_with('/') || key.chars().any(|c| matches!(c, '\0'..='\x1f' | ':' | '*' | '?' | '"' | '<' | '>' | '|')) {
        return false;
    }
    !key.split('/').any(|seg| seg == ".." || seg == "." || seg.is_empty())
}

fn is_sep(c: u8) -> bool {
    c == b'/' || (cfg!(windows) && c == b'\\')
}

/// Node's `path.extname` (separators: "/" everywhere, "\" too on Windows).
pub fn extname(p: &str) -> &str {
    let b = p.as_bytes();
    let (mut start_dot, mut start_part, mut end) = (-1i64, 0i64, -1i64);
    let mut matched_slash = true;
    let mut pre_dot_state = 0;
    for i in (0..b.len()).rev() {
        let c = b[i];
        if is_sep(c) {
            if !matched_slash {
                start_part = i as i64 + 1;
                break;
            }
            continue;
        }
        if end == -1 {
            matched_slash = false;
            end = i as i64 + 1;
        }
        if c == b'.' {
            if start_dot == -1 {
                start_dot = i as i64;
            } else if pre_dot_state != 1 {
                pre_dot_state = 1;
            }
        } else if start_dot != -1 {
            pre_dot_state = -1;
        }
    }
    if start_dot == -1 || end == -1 || pre_dot_state == 0 || (pre_dot_state == 1 && start_dot == end - 1 && start_dot == start_part + 1) {
        return "";
    }
    &p[start_dot as usize..end as usize]
}

/// Node's `path.basename` (separators: "/" everywhere, "\" too on Windows, like `extname`).
pub fn basename(p: &str) -> &str {
    let sep = |c: char| c.is_ascii() && is_sep(c as u8);
    p.trim_end_matches(sep).rsplit(sep).next().unwrap_or("")
}

// ---------- ordered collections ----------

/// A JS `Set` of strings: membership in O(1), iteration in insertion order.
#[derive(Default, Debug, Clone)]
pub struct OSet {
    map: HashMap<Rc<str>, ()>,
    list: Vec<Rc<str>>,
}

impl OSet {
    pub fn new() -> OSet {
        OSet::default()
    }
    pub fn has(&self, k: &str) -> bool {
        self.map.contains_key(k)
    }
    /// True when the key was not there yet.
    pub fn add(&mut self, k: &str) -> bool {
        if self.map.contains_key(k) {
            return false;
        }
        let rc: Rc<str> = Rc::from(k);
        self.map.insert(rc.clone(), ());
        self.list.push(rc);
        true
    }
    pub fn len(&self) -> usize {
        self.list.len()
    }
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
    pub fn iter(&self) -> impl Iterator<Item = &str> + '_ {
        self.list.iter().map(|s| &**s)
    }
    pub fn to_vec(&self) -> Vec<String> {
        self.iter().map(String::from).collect()
    }
}

/// A JS `Map` with string keys: lookups in O(1), iteration in insertion order (re-setting a key keeps its place).
#[derive(Debug, Clone)]
pub struct OMap<V> {
    index: HashMap<Rc<str>, usize>,
    items: Vec<(Rc<str>, V)>,
}

impl<V> Default for OMap<V> {
    fn default() -> Self {
        OMap { index: HashMap::new(), items: Vec::new() }
    }
}

impl<V> OMap<V> {
    pub fn new() -> OMap<V> {
        OMap::default()
    }
    pub fn has(&self, k: &str) -> bool {
        self.index.contains_key(k)
    }
    pub fn get(&self, k: &str) -> Option<&V> {
        self.index.get(k).map(|&i| &self.items[i].1)
    }
    pub fn get_mut(&mut self, k: &str) -> Option<&mut V> {
        match self.index.get(k) {
            Some(&i) => Some(&mut self.items[i].1),
            None => None,
        }
    }
    pub fn set(&mut self, k: &str, v: V) {
        match self.index.get(k) {
            Some(&i) => self.items[i].1 = v,
            None => {
                let rc: Rc<str> = Rc::from(k);
                self.index.insert(rc.clone(), self.items.len());
                self.items.push((rc, v));
            }
        }
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn iter(&self) -> impl Iterator<Item = (&str, &V)> + '_ {
        self.items.iter().map(|(k, v)| (&**k, v))
    }
    pub fn nth(&self, i: usize) -> (&str, &V) {
        let (k, v) = &self.items[i];
        (k, v)
    }
    pub fn values(&self) -> impl Iterator<Item = &V> + '_ {
        self.items.iter().map(|(_, v)| v)
    }
}

// ---------- JSON ----------

/// A JSON value that keeps the order of the keys (serde_json's map sorts them), written like `JSON.stringify`.
#[derive(Debug, Clone, PartialEq)]
pub enum J {
    Null,
    Bool(bool),
    Int(i64),
    Num(f64),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

impl From<&str> for J {
    fn from(s: &str) -> J {
        J::Str(s.to_string())
    }
}
impl From<String> for J {
    fn from(s: String) -> J {
        J::Str(s)
    }
}
impl From<bool> for J {
    fn from(b: bool) -> J {
        J::Bool(b)
    }
}
impl From<u64> for J {
    fn from(n: u64) -> J {
        J::Int(n.min(i64::MAX as u64) as i64)
    }
}
impl From<usize> for J {
    fn from(n: usize) -> J {
        J::from(n as u64)
    }
}
impl From<i32> for J {
    fn from(n: i32) -> J {
        J::Int(n as i64)
    }
}
impl From<f64> for J {
    fn from(n: f64) -> J {
        J::Num(n)
    }
}

impl J {
    pub fn obj<const N: usize>(fields: [(&str, J); N]) -> J {
        J::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }
    pub fn strs<S: AsRef<str>>(list: &[S]) -> J {
        J::Arr(list.iter().map(|s| J::Str(s.as_ref().to_string())).collect())
    }

    /// `JSON.stringify(v)`.
    pub fn compact(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, None, 0);
        out
    }

    /// `JSON.stringify(v, null, 2)`.
    pub fn pretty(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, Some(2), 0);
        out
    }

    fn write(&self, out: &mut String, indent: Option<usize>, depth: usize) {
        let nl = |out: &mut String, d: usize| {
            if let Some(n) = indent {
                out.push('\n');
                out.extend(std::iter::repeat_n(' ', n * d));
            }
        };
        match self {
            J::Null => out.push_str("null"),
            J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            J::Int(n) => out.push_str(&n.to_string()),
            J::Num(n) => out.push_str(&js_number(*n)),
            J::Str(s) => out.push_str(&json_string(s)),
            J::Arr(a) if a.is_empty() => out.push_str("[]"),
            J::Arr(a) => {
                out.push('[');
                for (i, v) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    nl(out, depth + 1);
                    v.write(out, indent, depth + 1);
                }
                nl(out, depth);
                out.push(']');
            }
            J::Obj(o) if o.is_empty() => out.push_str("{}"),
            J::Obj(o) => {
                out.push('{');
                for (i, (k, v)) in o.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    nl(out, depth + 1);
                    out.push_str(&json_string(k));
                    out.push(':');
                    if indent.is_some() {
                        out.push(' ');
                    }
                    v.write(out, indent, depth + 1);
                }
                nl(out, depth);
                out.push('}');
            }
        }
    }
}

impl J {
    pub fn get(&self, key: &str) -> Option<&J> {
        match self {
            J::Obj(o) => o.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            J::Num(n) => Some(*n),
            J::Int(n) => Some(*n as f64),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            J::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_array(&self) -> Option<&[J]> {
        match self {
            J::Arr(a) => Some(a),
            _ => None,
        }
    }

    /// Parse JSON text. Unlike serde_json's default, numbers are read with `str::parse`, which is exact: the state file
    /// holds millisecond timestamps that are compared for equality (serde_json can be one ulp off on those).
    pub fn parse(text: &str) -> Option<J> {
        let mut p = JsonReader { b: text.as_bytes(), i: 0 };
        p.ws();
        let v = p.value(0)?;
        p.ws();
        (p.i == p.b.len()).then_some(v)
    }
}

struct JsonReader<'a> {
    b: &'a [u8],
    i: usize,
}

impl JsonReader<'_> {
    fn ws(&mut self) {
        while matches!(self.b.get(self.i), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.i += 1;
        }
    }
    fn eat(&mut self, c: u8) -> Option<()> {
        (self.b.get(self.i) == Some(&c)).then(|| self.i += 1)
    }
    fn lit(&mut self, word: &str, v: J) -> Option<J> {
        self.b[self.i..].starts_with(word.as_bytes()).then(|| {
            self.i += word.len();
            v
        })
    }
    fn value(&mut self, depth: usize) -> Option<J> {
        if depth > 64 {
            return None;
        }
        match *self.b.get(self.i)? {
            b'{' => {
                self.i += 1;
                let mut o = Vec::new();
                self.ws();
                if self.eat(b'}').is_some() {
                    return Some(J::Obj(o));
                }
                loop {
                    self.ws();
                    let k = self.string()?;
                    self.ws();
                    self.eat(b':')?;
                    self.ws();
                    o.push((k, self.value(depth + 1)?));
                    self.ws();
                    if self.eat(b',').is_none() {
                        self.eat(b'}')?;
                        return Some(J::Obj(o));
                    }
                }
            }
            b'[' => {
                self.i += 1;
                let mut a = Vec::new();
                self.ws();
                if self.eat(b']').is_some() {
                    return Some(J::Arr(a));
                }
                loop {
                    self.ws();
                    a.push(self.value(depth + 1)?);
                    self.ws();
                    if self.eat(b',').is_none() {
                        self.eat(b']')?;
                        return Some(J::Arr(a));
                    }
                }
            }
            b'"' => self.string().map(J::Str),
            b't' => self.lit("true", J::Bool(true)),
            b'f' => self.lit("false", J::Bool(false)),
            b'n' => self.lit("null", J::Null),
            _ => {
                let start = self.i;
                while matches!(self.b.get(self.i), Some(b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')) {
                    self.i += 1;
                }
                std::str::from_utf8(&self.b[start..self.i]).ok()?.parse::<f64>().ok().map(J::Num)
            }
        }
    }
    fn string(&mut self) -> Option<String> {
        self.eat(b'"')?;
        let mut out: Vec<u16> = Vec::new();
        loop {
            let c = *self.b.get(self.i)?;
            self.i += 1;
            match c {
                b'"' => return Some(String::from_utf16_lossy(&out)),
                b'\\' => {
                    let e = *self.b.get(self.i)?;
                    self.i += 1;
                    match e {
                        b'n' => out.push(10),
                        b't' => out.push(9),
                        b'r' => out.push(13),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'u' => {
                            let h = std::str::from_utf8(self.b.get(self.i..self.i + 4)?).ok()?;
                            out.push(u16::from_str_radix(h, 16).ok()?);
                            self.i += 4;
                        }
                        other => out.push(other as u16),
                    }
                }
                _ => {
                    // copy one UTF-8 sequence
                    let len = match c {
                        0..=0x7f => 1,
                        0xc0..=0xdf => 2,
                        0xe0..=0xef => 3,
                        _ => 4,
                    };
                    let seq = self.b.get(self.i - 1..self.i - 1 + len)?;
                    out.extend(std::str::from_utf8(seq).ok()?.encode_utf16());
                    self.i += len - 1;
                }
            }
        }
    }
}

fn json_string(s: &str) -> String {
    serde_json::Value::String(s.to_string()).to_string()
}

/// A number the way JS prints it: no ".0" on whole values, "null" for NaN / Infinity.
pub fn js_number(n: f64) -> String {
    if !n.is_finite() {
        "null".to_string()
    } else if n.fract() == 0.0 && n.abs() < 1e21 {
        format!("{}", n as i128)
    } else {
        let s = format!("{n}");
        // Both print the shortest digits that read back as `n`, but when two candidates are equally close (the exact value
        // ends in a 5 right after them) V8 takes the even one and Rust the upper one.
        let Some(dot) = s.find('.') else { return s };
        let frac = s.len() - dot - 1;
        let last = s.as_bytes()[s.len() - 1];
        if last.is_ascii_digit() && (last - b'0') % 2 == 1 {
            let exact = format!("{:.*}", frac + 40, n);
            let tail = &exact[exact.len() - 40..];
            if tail.starts_with('5') && tail[1..].bytes().all(|c| c == b'0') {
                let lower = format!("{}{}", &s[..s.len() - 1], (last - 1) as char);
                if lower.parse::<f64>().is_ok_and(|v| v == n) {
                    return lower;
                }
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn norm_matches_js() {
        assert_eq!(norm("  .\\Models//Props\\A.MDL "), "models/props/a.mdl");
        assert_eq!(norm("././/x"), "x");
        assert_eq!(norm("../x"), "../x");
        assert_eq!(norm("a\u{1b}b\u{9b}c"), "abc");
        assert_eq!(norm("\u{feff}ABC\u{a0}"), "abc");
        assert_eq!(norm("\u{85}A"), "\u{85}a");
        assert_eq!(norm("/"), "");
    }

    #[test]
    fn basename_matches_node() {
        for (p, b) in [("a/b.vmf", "b.vmf"), ("b.vmf", "b.vmf"), ("a/b/", "b"), ("/", ""), ("", "")] {
            assert_eq!(basename(p), b, "{p}");
        }
        #[cfg(windows)]
        assert_eq!(basename(r"C:\maps\a/b.vmf"), "b.vmf");
        #[cfg(not(windows))]
        assert_eq!(basename(r"a\b"), r"a\b");
    }

    #[test]
    fn extname_matches_node() {
        for (p, e) in [("a.mdl", ".mdl"), (".bashrc", ""), ("a.", "."), ("a/.x", ""), ("a.b/c", ""), ("..", ""), ("a/b.TXT/", ".TXT"), ("x..y", ".y"), ("", "")] {
            assert_eq!(extname(p), e, "{p}");
        }
    }

    #[test]
    fn safe_rel() {
        assert!(is_safe_rel("materials/a.vmt"));
        for bad in ["", "/a", "a/../b", "a//b", "a/./b", "a:b", "a|b", "a\u{1}b"] {
            assert!(!is_safe_rel(bad), "{bad}");
        }
        assert!(!is_safe_rel(&"a".repeat(401)));
    }

    #[test]
    fn json_output_is_js_shaped() {
        let j = J::obj([("b", J::Arr(vec![])), ("a", J::obj([("x", J::Num(1.0)), ("y", J::Num(0.5)), ("z", J::Null)]))]);
        assert_eq!(j.compact(), r#"{"b":[],"a":{"x":1,"y":0.5,"z":null}}"#);
        assert_eq!(j.pretty(), "{\n  \"b\": [],\n  \"a\": {\n    \"x\": 1,\n    \"y\": 0.5,\n    \"z\": null\n  }\n}");
    }

    #[test]
    fn json_reader_is_exact_on_timestamps() {
        // serde_json's default parser reads this one ulp off
        let text = "{\"a\":[1796978262780.1907,\"x\\u00e9\\n\",true,null,{}],\"b\":[]}";
        let j = J::parse(text).unwrap();
        assert_eq!(j.get("a").unwrap().as_array().unwrap()[0].as_f64(), Some(1796978262780.1907));
        assert_eq!(j.get("a").unwrap().as_array().unwrap()[1].as_str(), Some("x\u{e9}\n"));
        assert_eq!(j.compact(), "{\"a\":[1796978262780.1907,\"x\u{e9}\\n\",true,null,{}],\"b\":[]}");
        assert!(J::parse("{\"a\":").is_none() && J::parse("[1,]").is_none() && J::parse(&"[".repeat(100)).is_none());
        assert_eq!(js_number(1796978238149.2236), "1796978238149.2236");
        #[allow(clippy::excessive_precision)] // exact tie on purpose
        let tie = 1796975383645.78125;
        assert_eq!(js_number(tie), "1796975383645.7812");
    }

    #[test]
    fn ordered_collections_keep_insertion_order() {
        let mut s = OSet::new();
        assert!(s.add("b") && s.add("a") && !s.add("b"));
        assert_eq!(s.to_vec(), ["b", "a"]);
        let mut m = OMap::new();
        m.set("z", 1);
        m.set("y", 2);
        m.set("z", 3);
        assert_eq!(m.iter().collect::<Vec<_>>(), [("z", &3), ("y", &2)]);
    }
}
