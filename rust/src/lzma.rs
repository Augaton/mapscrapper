//! LZMA decoder (".lzma alone" streams, raw LZMA1 with known properties). Port of src/lzma.js.
//!
//! Sequential and resumable: `decode_to(n)` decodes until `n` bytes exist, and can be called again. Two window layouts:
//! * flat (whole buffers: BSP lumps, pakfile entries, small addons): the window is the output itself, it grows as data
//!   is produced and is never copied again;
//! * ring (workshop addons, streamed from a file with no output cap): a dictionary-sized circular window.
//!
//! lzma-rs was not used: it cannot stop and resume (the GMA table needs only a prefix, an extraction needs a window
//! that moves forward over a multi-GB stream) and it is several times slower than this loop.

use std::fs::File;

const PROB_INIT: u16 = 1024;
const TOP: u32 = 1 << 24;
/// Whole-buffer decompression (BSP lumps, pakfile entries) never yields more than this. Streaming readers are not limited.
pub const MAX_OUTPUT: u64 = 1 << 29;
/// Longest match (2 + 271) plus one: the room a flat window needs beyond the requested target.
const MAX_MATCH: usize = 274;
/// How far a flat window is extended at a time: memory only grows with data actually produced.
const FLAT_STEP: u64 = 1 << 22;

#[derive(Debug, Clone, PartialEq)]
pub enum LzmaError {
    /// The input ended in the middle of the stream (callers that only need a prefix catch this).
    NeedInput,
    Other(String),
}

impl LzmaError {
    fn msg(m: &str) -> LzmaError {
        LzmaError::Other(m.to_string())
    }
}

impl std::fmt::Display for LzmaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LzmaError::NeedInput => f.write_str("LZMA: unexpected end of input"),
            LzmaError::Other(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for LzmaError {}

impl From<LzmaError> for String {
    fn from(e: LzmaError) -> String {
        e.to_string()
    }
}

/// Positional read that does not move a shared cursor (so a `File` can be used from several places).
pub fn read_at(file: &File, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        file.read_at(buf, offset)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        file.seek_read(buf, offset)
    }
}

/// Fills `buf` from `offset`, stops early only at the end of the file. Returns the number of bytes read.
pub fn read_full_at(file: &File, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
    let mut done = 0;
    while done < buf.len() {
        let n = read_at(file, &mut buf[done..], offset + done as u64)?;
        if n == 0 {
            break;
        }
        done += n;
    }
    Ok(done)
}

/// Byte source of the range coder. A read past the end returns 0 and sets `starved`: the decoder checks the flag once
/// per symbol, before the symbol has any effect, which keeps `Result` out of the per-bit path.
pub trait Source {
    fn byte(&mut self) -> u8;
    fn starved(&self) -> bool;
    fn error(&self) -> LzmaError;
}

/// An in-memory buffer.
pub struct SliceSource<'a> {
    buf: &'a [u8],
    pos: usize,
    starved: bool,
}

impl<'a> SliceSource<'a> {
    pub fn new(buf: &'a [u8], start: usize) -> Self {
        SliceSource { buf, pos: start, starved: false }
    }
}

impl Source for SliceSource<'_> {
    #[inline(always)]
    fn byte(&mut self) -> u8 {
        match self.buf.get(self.pos) {
            Some(&b) => {
                self.pos += 1;
                b
            }
            None => {
                self.starved = true;
                0
            }
        }
    }
    #[inline(always)]
    fn starved(&self) -> bool {
        self.starved
    }
    fn error(&self) -> LzmaError {
        LzmaError::NeedInput
    }
}

/// A file read chunk by chunk.
pub struct FileSource {
    file: File,
    buf: Vec<u8>,
    pos: usize,
    end: usize,
    file_pos: u64,
    file_end: u64,
    starved: bool,
    io_error: Option<String>,
}

impl FileSource {
    pub fn new(file: File, start: u64, end: u64) -> Self {
        FileSource { file, buf: vec![0; 1 << 22], pos: 0, end: 0, file_pos: start, file_end: end, starved: false, io_error: None }
    }

    #[cold]
    fn fill(&mut self) -> u8 {
        let want = (self.buf.len() as u64).min(self.file_end.saturating_sub(self.file_pos)) as usize;
        let n = if want > 0 {
            match read_at(&self.file, &mut self.buf[..want], self.file_pos) {
                Ok(n) => n,
                Err(e) => {
                    self.io_error = Some(e.to_string());
                    0
                }
            }
        } else {
            0
        };
        if n == 0 {
            self.starved = true;
            return 0;
        }
        self.file_pos += n as u64;
        self.pos = 1;
        self.end = n;
        self.buf[0]
    }
}

impl Source for FileSource {
    #[inline(always)]
    fn byte(&mut self) -> u8 {
        if self.pos < self.end {
            let b = self.buf[self.pos];
            self.pos += 1;
            b
        } else {
            self.fill()
        }
    }
    #[inline(always)]
    fn starved(&self) -> bool {
        self.starved
    }
    fn error(&self) -> LzmaError {
        match &self.io_error {
            Some(m) => LzmaError::Other(m.clone()),
            None => LzmaError::NeedInput,
        }
    }
}

/// The range coder: in `decode_to` it lives in locals (the decoder keeps `range` / `code` between calls).
struct Rc<'a, S: Source> {
    range: u32,
    code: u32,
    src: &'a mut S,
}

impl<S: Source> Rc<'_, S> {
    #[inline(always)]
    fn normalize(&mut self) {
        if self.range < TOP {
            self.range <<= 8;
            self.code = (self.code << 8) | self.src.byte() as u32;
        }
    }

    #[inline(always)]
    fn bit(&mut self, p: &mut u16) -> u32 {
        let v = *p as u32;
        let bound = (self.range >> 11) * v;
        let bit = if self.code < bound {
            *p = (v + ((2048 - v) >> 5)) as u16;
            self.range = bound;
            0
        } else {
            *p = (v - (v >> 5)) as u16;
            self.code -= bound;
            self.range -= bound;
            1
        };
        self.normalize();
        bit
    }

    fn direct(&mut self, mut n: u32) -> u32 {
        let mut res = 0u32;
        while n > 0 {
            self.range >>= 1;
            let mut b = 0;
            if self.code >= self.range {
                self.code -= self.range;
                b = 1;
            }
            self.normalize();
            res = (res << 1) | b;
            n -= 1;
        }
        res
    }

    #[inline(always)]
    fn tree(&mut self, p: &mut [u16], bits: u32) -> u32 {
        let mut m = 1usize;
        for _ in 0..bits {
            m = (m << 1) + self.bit(&mut p[m]) as usize;
        }
        (m - (1 << bits)) as u32
    }

    fn rtree(&mut self, p: &mut [u16], bits: u32) -> u32 {
        let mut m = 1usize;
        let mut sym = 0;
        for i in 0..bits {
            let b = self.bit(&mut p[m]);
            m = (m << 1) + b as usize;
            sym |= b << i;
        }
        sym
    }
}

struct LenCoder {
    choice: [u16; 2],
    low: [u16; 16 << 3],
    mid: [u16; 16 << 3],
    high: [u16; 256],
}

impl LenCoder {
    fn new() -> Self {
        LenCoder { choice: [PROB_INIT; 2], low: [PROB_INIT; 16 << 3], mid: [PROB_INIT; 16 << 3], high: [PROB_INIT; 256] }
    }

    #[inline(always)]
    fn decode<S: Source>(&mut self, rc: &mut Rc<'_, S>, pos_state: usize) -> u32 {
        if rc.bit(&mut self.choice[0]) == 0 {
            return rc.tree(&mut self.low[pos_state << 3..(pos_state << 3) + 8], 3);
        }
        if rc.bit(&mut self.choice[1]) == 0 {
            return 8 + rc.tree(&mut self.mid[pos_state << 3..(pos_state << 3) + 8], 3);
        }
        16 + rc.tree(&mut self.high, 8)
    }
}

/// The registers that change per symbol; kept in a local copy inside the hot loop.
#[derive(Clone, Copy)]
struct Regs {
    state: usize,
    rep0: u32,
    rep1: u32,
    rep2: u32,
    rep3: u32,
    wpos: usize,
    total: u64,
}

pub struct LzmaDecoder<S: Source> {
    lc: u32,
    lp: u32,
    pb: u32,
    dict_size: u32,
    unpack: Option<u64>,
    range: u32,
    code: u32,
    src: S,
    regs: Regs,
    win: Vec<u8>,
    /// Ring length; `usize::MAX / 2` for a flat window (it never wraps).
    win_size: usize,
    flat: bool,
    is_match: [u16; 12 << 4],
    is_rep: [u16; 12],
    is_rep_g0: [u16; 12],
    is_rep_g1: [u16; 12],
    is_rep_g2: [u16; 12],
    is_rep0_long: [u16; 12 << 4],
    pos_slot: [u16; 4 << 6],
    pos_decoders: [u16; 115],
    align: [u16; 16],
    len_dec: LenCoder,
    rep_len_dec: LenCoder,
    lit: Vec<u16>,
    pub finished: bool,
}

#[inline(always)]
fn distance<S: Source>(rc: &mut Rc<'_, S>, pos_slot: &mut [u16; 4 << 6], pos_decoders: &mut [u16; 115], align: &mut [u16; 16], len: u32) -> u32 {
    let len_state = len.min(3) as usize;
    let slot = rc.tree(&mut pos_slot[len_state << 6..(len_state << 6) + 64], 6);
    if slot < 4 {
        return slot;
    }
    let nbits = (slot >> 1) - 1;
    let mut dist = (2 | (slot & 1)) << nbits;
    if slot < 14 {
        dist += rc.rtree(&mut pos_decoders[(dist - slot) as usize..], nbits);
    } else {
        dist += rc.direct(nbits - 4) << 4;
        dist += rc.rtree(align, 4);
    }
    dist
}

impl<S: Source> LzmaDecoder<S> {
    /// `props`: 5 property bytes (lc/lp/pb + dictionary size). `unpack`: uncompressed size when known (an end marker
    /// is expected otherwise). `src` is positioned on the first byte of the range-coder stream.
    pub fn new(props: &[u8], unpack: Option<u64>, mut src: S, flat: bool) -> Result<Self, LzmaError> {
        if props.len() < 5 {
            return Err(LzmaError::msg("LZMA: bad properties"));
        }
        let mut d = props[0] as u32;
        if d >= 225 {
            return Err(LzmaError::msg("LZMA: bad properties"));
        }
        let lc = d % 9;
        d /= 9;
        let lp = d % 5;
        let pb = d / 5;
        let dict_size = u32::from_le_bytes([props[1], props[2], props[3], props[4]]).max(4096);
        if dict_size > (1 << 30) {
            return Err(LzmaError::msg("LZMA: dictionary too large")); // hostile header: do not allocate gigabytes
        }
        let (win, win_size) = if flat {
            (Vec::new(), usize::MAX / 2)
        } else {
            let mut w = dict_size as usize;
            if let Some(u) = unpack {
                if u < w as u64 {
                    w = (u as usize).max(4096);
                }
            }
            (vec![0u8; w], w)
        };
        // range coder init: first byte is always 0, then 4 bytes of code
        if src.byte() != 0 {
            return Err(if src.starved() { src.error() } else { LzmaError::msg("LZMA: corrupted stream start") });
        }
        let mut code = 0u32;
        for _ in 0..4 {
            code = (code << 8) | src.byte() as u32;
        }
        if src.starved() {
            return Err(src.error());
        }
        Ok(LzmaDecoder {
            lc,
            lp,
            pb,
            dict_size,
            unpack,
            range: 0xffff_ffff,
            code,
            src,
            regs: Regs { state: 0, rep0: 0, rep1: 0, rep2: 0, rep3: 0, wpos: 0, total: 0 },
            win,
            win_size,
            flat,
            is_match: [PROB_INIT; 12 << 4],
            is_rep: [PROB_INIT; 12],
            is_rep_g0: [PROB_INIT; 12],
            is_rep_g1: [PROB_INIT; 12],
            is_rep_g2: [PROB_INIT; 12],
            is_rep0_long: [PROB_INIT; 12 << 4],
            pos_slot: [PROB_INIT; 4 << 6],
            pos_decoders: [PROB_INIT; 115],
            align: [PROB_INIT; 16],
            len_dec: LenCoder::new(),
            rep_len_dec: LenCoder::new(),
            lit: vec![PROB_INIT; 0x300 << (lc + lp)],
            finished: false,
        })
    }

    /// Bytes decoded so far.
    pub fn total(&self) -> u64 {
        self.regs.total
    }

    /// Ring length of the window (what an addon extraction must not fall behind).
    pub fn win_size(&self) -> usize {
        self.win_size
    }

    /// Decode until at least `target` bytes have been produced (or the stream ends). Returns true when finished.
    /// On `NeedInput` everything decoded before the incomplete symbol stays available.
    pub fn decode_to(&mut self, target: u64) -> Result<bool, LzmaError> {
        if self.flat {
            // room for the target plus the longest match that may overshoot it
            let need = (target.min(usize::MAX as u64 / 4) as usize).saturating_add(MAX_MATCH);
            if self.win.len() < need {
                // doubling keeps the copying linear; the cap is what `drain` lets through before it refuses the stream
                let cap = (MAX_OUTPUT + FLAT_STEP) as usize + MAX_MATCH;
                self.win.resize(need.max(self.win.len().saturating_mul(2)).min(cap.max(need)), 0);
            }
        }
        let lc = self.lc;
        let pb_mask = (1u32 << self.pb) - 1;
        let lp_mask = (1u32 << self.lp) - 1;
        let win_size = self.win_size;
        let dict_size = self.dict_size;
        let unpack = self.unpack;
        let mut r = self.regs;
        let mut finished = self.finished;
        let mut rc = Rc { range: self.range, code: self.code, src: &mut self.src };

        let res: Result<(), LzmaError> = 'run: {
            while r.total < target && !finished {
                if let Some(u) = unpack {
                    if r.total >= u {
                        finished = true;
                        break;
                    }
                }
                let pos_state = (r.total as u32 & pb_mask) as usize;
                if rc.bit(&mut self.is_match[(r.state << 4) + pos_state]) == 0 {
                    let prev = if r.total > 0 { self.win[if r.wpos == 0 { win_size - 1 } else { r.wpos - 1 }] as u32 } else { 0 };
                    let base = 0x300 * ((((r.total as u32 & lp_mask) << lc) + (prev >> (8 - lc))) as usize);
                    let lit = &mut self.lit[base..base + 0x300];
                    let mut sym = 1u32;
                    if r.state >= 7 {
                        let idx = if (r.rep0 as usize) < r.wpos { r.wpos - r.rep0 as usize - 1 } else { r.wpos + win_size - r.rep0 as usize - 1 };
                        let mut mb = self.win[idx] as u32;
                        loop {
                            let mbit = (mb >> 7) & 1;
                            mb <<= 1;
                            let b = rc.bit(&mut lit[(((1 + mbit) << 8) + sym) as usize]);
                            sym = (sym << 1) | b;
                            if mbit != b || sym >= 0x100 {
                                break;
                            }
                        }
                    }
                    while sym < 0x100 {
                        sym = (sym << 1) | rc.bit(&mut lit[sym as usize]);
                    }
                    if rc.src.starved() {
                        break 'run Err(rc.src.error());
                    }
                    self.win[r.wpos] = sym as u8;
                    r.wpos += 1;
                    if r.wpos == win_size {
                        r.wpos = 0;
                    }
                    r.total += 1;
                    r.state = if r.state < 4 {
                        0
                    } else if r.state < 10 {
                        r.state - 3
                    } else {
                        r.state - 6
                    };
                    continue;
                }
                let mut len;
                if rc.bit(&mut self.is_rep[r.state]) != 0 {
                    if rc.src.starved() {
                        break 'run Err(rc.src.error());
                    }
                    if r.total == 0 {
                        break 'run Err(LzmaError::msg("LZMA: corrupted (rep at start)"));
                    }
                    if rc.bit(&mut self.is_rep_g0[r.state]) == 0 {
                        if rc.bit(&mut self.is_rep0_long[(r.state << 4) + pos_state]) == 0 {
                            // short rep: one byte from rep0
                            if rc.src.starved() {
                                break 'run Err(rc.src.error());
                            }
                            r.state = if r.state < 7 { 9 } else { 11 };
                            let idx = if (r.rep0 as usize) < r.wpos { r.wpos - r.rep0 as usize - 1 } else { r.wpos + win_size - r.rep0 as usize - 1 };
                            self.win[r.wpos] = self.win[idx];
                            r.wpos += 1;
                            if r.wpos == win_size {
                                r.wpos = 0;
                            }
                            r.total += 1;
                            continue;
                        }
                    } else {
                        let dist;
                        if rc.bit(&mut self.is_rep_g1[r.state]) == 0 {
                            dist = r.rep1;
                        } else {
                            if rc.bit(&mut self.is_rep_g2[r.state]) == 0 {
                                dist = r.rep2;
                            } else {
                                dist = r.rep3;
                                r.rep3 = r.rep2;
                            }
                            r.rep2 = r.rep1;
                        }
                        r.rep1 = r.rep0;
                        r.rep0 = dist;
                    }
                    len = self.rep_len_dec.decode(&mut rc, pos_state);
                    r.state = if r.state < 7 { 8 } else { 11 };
                } else {
                    r.rep3 = r.rep2;
                    r.rep2 = r.rep1;
                    r.rep1 = r.rep0;
                    len = self.len_dec.decode(&mut rc, pos_state);
                    r.state = if r.state < 7 { 7 } else { 10 };
                    r.rep0 = distance(&mut rc, &mut self.pos_slot, &mut self.pos_decoders, &mut self.align, len);
                    if rc.src.starved() {
                        break 'run Err(rc.src.error());
                    }
                    if r.rep0 == 0xffff_ffff {
                        finished = true; // end marker
                        break;
                    }
                }
                if rc.src.starved() {
                    break 'run Err(rc.src.error());
                }
                if r.rep0 >= dict_size || r.rep0 as u64 >= r.total {
                    break 'run Err(LzmaError::msg("LZMA: corrupted (bad distance)"));
                }
                len += 2;
                let mut n = len as usize;
                if let Some(u) = unpack {
                    if r.total + n as u64 > u {
                        n = (u - r.total) as usize;
                    }
                }
                let rep0 = r.rep0 as usize;
                let mut src = if rep0 < r.wpos { r.wpos - rep0 - 1 } else { r.wpos + win_size - rep0 - 1 };
                if r.wpos + n <= win_size && src + n <= win_size {
                    // no wrap: a plain copy, unless the source overlaps the bytes being written (then it repeats them)
                    if n > 24 && (src + n <= r.wpos || src > r.wpos) {
                        self.win.copy_within(src..src + n, r.wpos);
                    } else {
                        // short matches (most of them): a call to memmove costs more than the bytes
                        for i in 0..n {
                            self.win[r.wpos + i] = self.win[src + i];
                        }
                    }
                    r.wpos += n;
                    if r.wpos == win_size {
                        r.wpos = 0;
                    }
                } else {
                    for _ in 0..n {
                        self.win[r.wpos] = self.win[src];
                        r.wpos += 1;
                        if r.wpos == win_size {
                            r.wpos = 0;
                        }
                        src += 1;
                        if src == win_size {
                            src = 0;
                        }
                    }
                }
                r.total += n as u64;
            }
            Ok(())
        };
        self.range = rc.range;
        self.code = rc.code;
        self.regs = r;
        self.finished = finished;
        res.map(|()| finished)
    }

    /// Copy `length` decoded bytes starting at absolute output offset `start` (must still be inside the window).
    pub fn get_range(&self, start: u64, length: usize) -> Result<Vec<u8>, LzmaError> {
        let total = self.regs.total;
        if start + length as u64 > total {
            return Err(LzmaError::msg("LZMA: range not decoded yet"));
        }
        if start < total - total.min(self.win_size as u64) {
            return Err(LzmaError::msg("LZMA: range left the window"));
        }
        let mut out = Vec::with_capacity(length);
        let mut idx = (start % self.win_size as u64) as usize;
        while out.len() < length {
            let n = (length - out.len()).min(self.win_size - idx);
            out.extend_from_slice(&self.win[idx..idx + n]);
            idx = 0;
        }
        Ok(out)
    }

    /// Read output bytes [start, start+length) sequentially, decoding as needed; `sink(chunk)` receives the data.
    pub fn read_range(&mut self, start: u64, length: u64, sink: &mut dyn FnMut(&[u8]) -> Result<(), String>) -> Result<(), String> {
        let total = self.regs.total;
        let ws = self.win_size as u64;
        if start < total - total.min(ws) {
            return Err("LZMA: cannot seek backwards".to_string());
        }
        let step = 4096.max(ws >> 1);
        let end = start + length;
        let mut pos = start;
        // skip forward in window-sized hops so nothing is lost
        while self.regs.total < start && !self.finished {
            self.decode_to(start.min(self.regs.total + step))?;
        }
        while pos < end {
            let upto = end.min(pos + step);
            if self.regs.total < upto {
                self.decode_to(upto)?;
            }
            let avail = upto.min(self.regs.total);
            if avail <= pos {
                return Err("LZMA: stream ended early".to_string());
            }
            sink(&self.get_range(pos, (avail - pos) as usize)?)?;
            pos = avail;
        }
        Ok(())
    }
}

impl LzmaDecoder<FileSource> {
    /// ".lzma alone" stream read from a file: 5 props bytes + 8 bytes uncompressed size + data. Ring window.
    pub fn alone_file(file: File) -> Result<Self, LzmaError> {
        Self::alone(FileSource::new(file, 0, u64::MAX), false)
    }
}

impl<S: Source> LzmaDecoder<S> {
    /// ".lzma alone" stream: 5 props bytes + 8 bytes uncompressed size + data.
    pub fn alone(mut src: S, flat: bool) -> Result<Self, LzmaError> {
        let mut hdr = [0u8; 13];
        for b in hdr.iter_mut() {
            *b = src.byte();
        }
        if src.starved() {
            return Err(src.error());
        }
        let size = u64::from_le_bytes([hdr[5], hdr[6], hdr[7], hdr[8], hdr[9], hdr[10], hdr[11], hdr[12]]);
        Self::new(&hdr[..5], if size == u64::MAX { None } else { Some(size) }, src, flat)
    }

    /// Decode everything (flat window) and return it.
    fn drain(mut self) -> Result<Vec<u8>, LzmaError> {
        while !self.finished {
            let before = self.regs.total;
            self.decode_to(before + FLAT_STEP)?;
            // LZMA squeezes zeros ~7000:1: the declared size is never trusted
            if self.regs.total > MAX_OUTPUT {
                return Err(LzmaError::msg("LZMA: output too large"));
            }
            if self.regs.total == before && !self.finished {
                break;
            }
        }
        let mut out = self.win;
        out.truncate(self.regs.total as usize);
        out.shrink_to_fit();
        Ok(out)
    }
}

/// Decompress a whole ".lzma alone" buffer.
pub fn decompress_alone(buf: &[u8]) -> Result<Vec<u8>, LzmaError> {
    LzmaDecoder::alone(SliceSource::new(buf, 0), true)?.drain()
}

/// Decompress raw LZMA data given its 5 property bytes and the uncompressed size; the stream starts at `buf[start..]`.
pub fn decompress_raw(props: &[u8], unpack_size: u64, buf: &[u8], start: usize) -> Result<Vec<u8>, LzmaError> {
    if unpack_size > MAX_OUTPUT {
        return Err(LzmaError::msg("LZMA: declared size too large")); // before anything is allocated
    }
    LzmaDecoder::new(props, Some(unpack_size), SliceSource::new(buf, start), true)?.drain()
}
