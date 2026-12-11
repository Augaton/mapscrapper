//! Particle file reader (.pcf = DMX "binary 2..5, format pcf"). Used to follow only the particle systems a map
//! really uses (and their children) instead of every material named anywhere in the file.
//! parse_pcf returns None whenever the file is not read cleanly to its last byte: callers then fall back to a text scan.

use crate::mdl::latin1;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    pub type_name: String,
    pub name: String,
    pub refs: Vec<usize>,
    pub strings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pcf {
    pub version: u32,
    pub elements: Vec<Element>,
    /// Lowercase system name -> element index (the last definition of a name wins).
    pub systems: HashMap<String, usize>,
    /// The system names in first-seen order (what iterating the JS Map gives).
    pub system_names: Vec<String>,
}

fn attr_size(t: u8) -> Option<usize> {
    match t {
        2 | 3 | 8 => Some(4),
        4 => Some(1),
        9 => Some(8),
        10 | 12 => Some(12),
        11 | 13 => Some(16),
        14 => Some(64),
        _ => None,
    }
}

struct Reader<'a> {
    buf: &'a [u8],
    p: usize,
    ver: u32,
    dict: Vec<String>,
}

// Err(()) = unreadable (eof, bad index...), both cases end in "not a clean pcf".
type R<T> = Result<T, ()>;

impl Reader<'_> {
    fn need(&self, n: usize) -> R<()> {
        match self.p.checked_add(n) {
            Some(end) if end <= self.buf.len() => Ok(()),
            _ => Err(()),
        }
    }
    fn skip(&mut self, n: usize) -> R<()> {
        self.need(n)?;
        self.p += n;
        Ok(())
    }
    fn cstr(&mut self) -> R<String> {
        let s = self.buf.get(self.p..).ok_or(())?;
        let e = s.iter().position(|&c| c == 0).ok_or(())?;
        let out = latin1(&s[..e]);
        self.p += e + 1;
        Ok(out)
    }
    fn i32(&mut self) -> R<i32> {
        self.need(4)?;
        let b = &self.buf[self.p..self.p + 4];
        self.p += 4;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn u16(&mut self) -> R<u16> {
        self.need(2)?;
        let b = &self.buf[self.p..self.p + 2];
        self.p += 2;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }
    /// Index of a dictionary string, validated.
    fn word_index(&mut self) -> R<usize> {
        let i = if self.ver >= 5 { self.i32()? as i64 } else { self.u16()? as i64 };
        if i >= 0 && (i as usize) < self.dict.len() { Ok(i as usize) } else { Err(()) }
    }
    fn word(&mut self) -> R<String> {
        let i = self.word_index()?;
        Ok(self.dict[i].clone())
    }
    fn value(&mut self, t: u8, el: &mut Element, count: usize) -> R<()> {
        match t {
            1 => {
                let r = self.i32()?;
                if r >= 0 && (r as usize) < count {
                    el.refs.push(r as usize);
                }
            }
            5 => {
                let s = if self.ver >= 4 { self.word()? } else { self.cstr()? };
                el.strings.push(s);
            }
            6 => {
                let n = self.i32()?;
                if n < 0 {
                    return Err(());
                }
                self.skip(n as usize)?;
            }
            7 => self.skip(if self.ver >= 3 { 4 } else { 16 })?, // time (v3+) / object id (v1-2)
            _ => self.skip(attr_size(t).ok_or(())?)?,
        }
        Ok(())
    }
}

pub fn parse_pcf(buf: &[u8]) -> Option<Pcf> {
    let nl = buf.iter().position(|&c| c == 0x0a)?;
    if nl > 200 {
        return None;
    }
    let ver = parse_header(&buf[..nl])?;
    let mut r = Reader { buf, p: nl + 2, ver, dict: Vec::new() }; // "\n" + NUL
    read_body(&mut r).ok().flatten()
}

/// The version of "dmx encoding binary N format pcf" anywhere in the first line, when 2..=5.
fn parse_header(line: &[u8]) -> Option<u32> {
    let text = latin1(line);
    let marker = "dmx encoding binary ";
    // First match of /dmx encoding binary (\d+) format pcf/ (the regex engine retries at each position).
    let mut from = 0;
    while let Some(at) = text[from..].find(marker) {
        let digits = &text[from + at + marker.len()..];
        let n = digits.bytes().take_while(u8::is_ascii_digit).count();
        if n > 0 && digits[n..].starts_with(" format pcf") {
            let ver: u64 = digits[..n].parse().unwrap_or(u64::MAX);
            return if (2..=5).contains(&ver) { Some(ver as u32) } else { None };
        }
        from += at + 1;
    }
    None
}

fn read_body(r: &mut Reader) -> R<Option<Pcf>> {
    let ver = r.ver;
    let dict_count = if ver >= 4 { r.i32()? as i64 } else { r.u16()? as i64 };
    if !(0..=100000).contains(&dict_count) {
        return Ok(None);
    }
    for _ in 0..dict_count {
        let s = r.cstr()?;
        r.dict.push(s);
    }
    let count = r.i32()?;
    if !(0..=200000).contains(&count) {
        return Ok(None);
    }
    let count = count as usize;
    let mut elements = Vec::with_capacity(count.min(1 << 16));
    for _ in 0..count {
        let type_name = r.word()?;
        let name = if ver >= 4 { r.word()? } else { r.cstr()? };
        r.skip(16)?; // GUID
        elements.push(Element { type_name, name, refs: Vec::new(), strings: Vec::new() });
    }
    for el in elements.iter_mut() {
        let n = r.i32()?;
        if !(0..=10000).contains(&n) {
            return Ok(None);
        }
        for _ in 0..n {
            r.word_index()?; // attribute name
            r.need(1)?;
            let t = r.buf[r.p];
            r.p += 1;
            if (15..=28).contains(&t) {
                let len = r.i32()?;
                if !(0..=1_000_000).contains(&len) {
                    return Ok(None);
                }
                for _ in 0..len {
                    r.value(t - 14, el, count)?;
                }
            } else {
                r.value(t, el, count)?;
            }
        }
    }
    if r.p != r.buf.len() {
        return Ok(None);
    }
    let mut systems = HashMap::new();
    let mut system_names = Vec::new();
    for (i, el) in elements.iter().enumerate() {
        if el.type_name == "DmeParticleSystemDefinition" {
            let key = el.name.to_lowercase();
            if systems.insert(key.clone(), i).is_none() {
                system_names.push(key);
            }
        }
    }
    Ok(Some(Pcf { version: ver, elements, systems, system_names }))
}

/// Every string reachable from the given particle systems (operators, renderers, children systems...).
pub fn strings_of<'a, S: AsRef<str>>(pcf: &'a Pcf, system_names: &[S]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut stack = Vec::new();
    for n in system_names {
        if let Some(&i) = pcf.systems.get(&n.as_ref().to_lowercase()) {
            stack.push(i);
        }
    }
    while let Some(i) = stack.pop() {
        if !seen.insert(i) {
            continue;
        }
        let el = &pcf.elements[i];
        out.extend(el.strings.iter().map(String::as_str));
        stack.extend(el.refs.iter().copied());
    }
    out
}
