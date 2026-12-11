//! VTF (Valve Texture Format) reader/writer with a DXT1/DXT5 codec, used to shrink textures.
//! Reads 2D single-frame textures in the common 8-bit and DXT formats; always writes VTF 7.2 (DXT1 / DXT5),
//! which every Source engine game understands.
//!
//! The encoder is a byte-for-byte port of the JS one (same float operations in the same order): the output of both
//! implementations is identical, which the differential checks rely on.

pub mod fmt {
    pub const RGBA8888: i32 = 0;
    pub const ABGR8888: i32 = 1;
    pub const RGB888: i32 = 2;
    pub const BGR888: i32 = 3;
    pub const RGB565: i32 = 4;
    pub const I8: i32 = 5;
    pub const IA88: i32 = 6;
    pub const A8: i32 = 8;
    pub const ARGB8888: i32 = 11;
    pub const BGRA8888: i32 = 12;
    pub const DXT1: i32 = 13;
    pub const DXT3: i32 = 14;
    pub const DXT5: i32 = 15;
    pub const BGRX8888: i32 = 16;
    pub const BGR565: i32 = 17;
    pub const DXT1_ONEBITALPHA: i32 = 20;
}

pub mod flags {
    pub const NORMAL: u32 = 0x80;
    pub const NOMIP: u32 = 0x100;
    pub const NOLOD: u32 = 0x200;
    pub const ONEBITALPHA: u32 = 0x1000;
    pub const EIGHTBITALPHA: u32 = 0x2000;
    pub const ENVMAP: u32 = 0x4000;
}

use flags::{EIGHTBITALPHA, ENVMAP, NOMIP, ONEBITALPHA};

/// Format name as the JS `NAMES` table, `None` for an id outside it.
pub fn name_of(f: i32) -> Option<&'static str> {
    Some(match f {
        0 => "RGBA8888",
        1 => "ABGR8888",
        2 => "RGB888",
        3 => "BGR888",
        4 => "RGB565",
        5 => "I8",
        6 => "IA88",
        7 => "P8",
        8 => "A8",
        9 => "RGB888_BLUESCREEN",
        10 => "BGR888_BLUESCREEN",
        11 => "ARGB8888",
        12 => "BGRA8888",
        13 => "DXT1",
        14 => "DXT3",
        15 => "DXT5",
        16 => "BGRX8888",
        17 => "BGR565",
        18 => "BGRX5551",
        19 => "BGRA4444",
        20 => "DXT1_ONEBITALPHA",
        21 => "BGRA5551",
        22 => "UV88",
        23 => "UVWQ8888",
        24 => "RGBA16161616F",
        25 => "RGBA16161616",
        26 => "UVLX8888",
        _ => return None,
    })
}

/// `NAMES[f] || unknown(f)`.
pub fn format_name(f: i32) -> String {
    name_of(f).map_or_else(|| format!("unknown({f})"), str::to_string)
}

fn bpp(f: i32) -> Option<i64> {
    Some(match f {
        0 | 1 | 11 | 12 | 16 => 4,
        2 | 3 => 3,
        4 | 6 | 17 => 2,
        5 | 8 => 1,
        _ => return None,
    })
}

/// Byte size of one mip, -1 for a format the codec does not handle. i64: a hostile header must not overflow.
pub fn image_size(f: i32, w: i64, h: i64) -> i64 {
    let blocks = || ((w + 3) >> 2).max(1) * ((h + 3) >> 2).max(1);
    match f {
        13 | 20 => blocks() * 8,
        14 | 15 => blocks() * 16,
        _ => bpp(f).map_or(-1, |b| w * h * b),
    }
}

// ---------- header ----------

#[derive(Debug, Clone, PartialEq)]
pub struct Resource {
    pub tag: u32,
    pub flags: u8,
    pub data: u32,
}

#[derive(Debug, Clone)]
pub struct Header {
    pub minor: u32,
    pub header_size: u32,
    pub width: u16,
    pub height: u16,
    pub flags: u32,
    pub frames: u16,
    pub first_frame: u16,
    pub reflectivity: [f32; 3],
    pub bump_scale: f32,
    pub format: i32,
    pub mip_count: u8,
    pub low_format: i32,
    pub low_width: u8,
    pub low_height: u8,
    pub depth: u16,
    pub resources: Vec<Resource>,
    pub faces: u32,
}

impl Header {
    pub fn version(&self) -> String {
        format!("7.{}", self.minor)
    }

    pub fn format_name(&self) -> String {
        format_name(self.format)
    }
}

fn u16le(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
fn f32le(b: &[u8], o: usize) -> f32 {
    f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

/// `None` when the buffer is not a VTF 7.x (or too short to hold the header fields its version needs; the JS reader
/// throws a RangeError there, which its callers report as a skip anyway).
pub fn parse(buf: &[u8]) -> Option<Header> {
    if buf.len() < 64 || &buf[0..4] != b"VTF\0" {
        return None;
    }
    let major = u32le(buf, 4);
    let minor = u32le(buf, 8);
    if major != 7 {
        return None;
    }
    if (minor >= 2 && buf.len() < 65) || (minor >= 3 && buf.len() < 72) {
        return None;
    }
    let mut h = Header {
        minor,
        header_size: u32le(buf, 12),
        width: u16le(buf, 16),
        height: u16le(buf, 18),
        flags: u32le(buf, 20),
        frames: u16le(buf, 24),
        first_frame: u16le(buf, 26),
        reflectivity: [f32le(buf, 32), f32le(buf, 36), f32le(buf, 40)],
        bump_scale: f32le(buf, 48),
        format: u32le(buf, 52) as i32,
        mip_count: buf[56],
        low_format: u32le(buf, 57) as i32,
        low_width: buf[61],
        low_height: buf[62],
        depth: if minor >= 2 { u16le(buf, 63) } else { 1 },
        resources: Vec::new(),
        faces: 1,
    };
    if minor >= 3 {
        let n = u32le(buf, 68) as usize;
        let mut i = 0;
        while i < n && 80 + i * 8 + 8 <= buf.len() {
            let o = 80 + i * 8;
            h.resources.push(Resource {
                tag: u32::from(buf[o]) | (u32::from(buf[o + 1]) << 8) | (u32::from(buf[o + 2]) << 16),
                flags: buf[o + 3],
                data: u32le(buf, o + 4),
            });
            i += 1;
        }
    }
    if h.flags & ENVMAP != 0 {
        h.faces = if (1..5).contains(&minor) { 7 } else { 6 };
    }
    Some(h)
}

/// Offset of the highest-resolution mip, -1 when the file has none.
fn high_res_offset(h: &Header) -> i64 {
    if h.minor >= 3 {
        return h.resources.iter().find(|r| r.tag == 0x30).map_or(-1, |r| i64::from(r.data));
    }
    let mut off = i64::from(h.header_size);
    if h.low_width != 0 && h.low_height != 0 && h.low_format >= 0 {
        let s = image_size(h.low_format, i64::from(h.low_width), i64::from(h.low_height));
        if s > 0 {
            off += s;
        }
    }
    off
}

/// Width/height of mip `i`. JS shifts count modulo 32; a hostile mip count reaches that, so keep it on purpose.
fn mip_dim(v: u16, i: u32) -> i64 {
    i64::from(u32::from(v) >> (i & 31))
}

/// Decode the largest mip of a 2D single-frame texture to RGBA8 (w*h*4 bytes).
pub fn decode(buf: &[u8], h: &Header) -> Result<Vec<u8>, String> {
    if h.frames != 1 {
        return Err("animated texture".into());
    }
    if h.faces != 1 {
        return Err("cubemap".into());
    }
    if h.depth != 1 {
        return Err("volume texture".into());
    }
    if h.width == 0 || h.height == 0 || h.width > 8192 || h.height > 8192 {
        return Err("unreasonable texture size".into());
    }
    let (w, ht) = (usize::from(h.width), usize::from(h.height));
    let size0 = image_size(h.format, w as i64, ht as i64);
    if size0 < 0 {
        return Err(format!("unsupported format {}", h.format_name()));
    }
    let mut off = high_res_offset(h);
    if off < 0 {
        return Err("no image data".into());
    }
    for i in (1..u32::from(h.mip_count)).rev() {
        off += image_size(h.format, mip_dim(h.width, i).max(1), mip_dim(h.height, i).max(1));
    }
    if off + size0 > buf.len() as i64 {
        return Err("truncated file".into());
    }
    let (off, size0) = (off as usize, size0 as usize);
    to_rgba(&buf[off..off + size0], h.format, w, ht)
}

// ---------- pixel format conversion ----------

#[inline]
fn e5(v: u32) -> u8 {
    ((v << 3) | (v >> 2)) as u8
}
#[inline]
fn e6(v: u32) -> u8 {
    ((v << 2) | (v >> 4)) as u8
}

/// One loop per source pixel layout; `f` fills the 4 output bytes from the `N` source bytes.
fn convert<const N: usize>(d: &[u8], n: usize, f: impl Fn(&[u8]) -> [u8; 4]) -> Vec<u8> {
    let mut out = Vec::with_capacity(n * 4);
    for p in d[..n * N].chunks_exact(N) {
        out.extend_from_slice(&f(p));
    }
    out
}

fn to_rgba(d: &[u8], f: i32, w: usize, h: usize) -> Result<Vec<u8>, String> {
    let n = w * h;
    Ok(match f {
        0 => d[..n * 4].to_vec(),
        1 => convert::<4>(d, n, |p| [p[3], p[2], p[1], p[0]]),
        2 => convert::<3>(d, n, |p| [p[0], p[1], p[2], 255]),
        3 => convert::<3>(d, n, |p| [p[2], p[1], p[0], 255]),
        4 => convert::<2>(d, n, |p| {
            let v = u32::from(p[0]) | (u32::from(p[1]) << 8);
            [e5(v & 31), e6((v >> 5) & 63), e5(v >> 11), 255]
        }),
        17 => convert::<2>(d, n, |p| {
            let v = u32::from(p[0]) | (u32::from(p[1]) << 8);
            [e5(v >> 11), e6((v >> 5) & 63), e5(v & 31), 255]
        }),
        5 => convert::<1>(d, n, |p| [p[0], p[0], p[0], 255]),
        6 => convert::<2>(d, n, |p| [p[0], p[0], p[0], p[1]]),
        8 => convert::<1>(d, n, |p| [255, 255, 255, p[0]]),
        11 => convert::<4>(d, n, |p| [p[1], p[2], p[3], p[0]]),
        12 => convert::<4>(d, n, |p| [p[2], p[1], p[0], p[3]]),
        16 => convert::<4>(d, n, |p| [p[2], p[1], p[0], 255]),
        13 | 20 => decode_dxt(d, w, h, Dxt::Dxt1),
        14 => decode_dxt(d, w, h, Dxt::Dxt3),
        15 => decode_dxt(d, w, h, Dxt::Dxt5),
        _ => return Err(format!("unsupported format {}", name_of(f).map_or_else(|| f.to_string(), str::to_string))),
    })
}

// ---------- DXT decode ----------

#[derive(Clone, Copy, PartialEq)]
enum Dxt {
    Dxt1,
    Dxt3,
    Dxt5,
}

fn decode_dxt(d: &[u8], w: usize, h: usize, mode: Dxt) -> Vec<u8> {
    let bw = ((w + 3) >> 2).max(1);
    let bh = ((h + 3) >> 2).max(1);
    let block_size = if mode == Dxt::Dxt1 { 8 } else { 16 };
    let mut out = vec![0u8; w * h * 4];
    let mut pal = [0u8; 16];
    let mut alpha = [255u8; 16];
    let mut apal = [0u8; 8];
    for by in 0..bh {
        for bx in 0..bw {
            let mut o = (by * bw + bx) * block_size;
            alpha.fill(255);
            if mode == Dxt::Dxt3 {
                for (i, a) in alpha.iter_mut().enumerate() {
                    *a = ((d[o + (i >> 1)] >> ((i & 1) * 4)) & 15) * 17;
                }
                o += 8;
            } else if mode == Dxt::Dxt5 {
                let (a0, a1) = (u32::from(d[o]), u32::from(d[o + 1]));
                apal[0] = a0 as u8;
                apal[1] = a1 as u8;
                if a0 > a1 {
                    for i in 1..=6u32 {
                        apal[i as usize + 1] = (((7 - i) * a0 + i * a1 + 3) / 7) as u8;
                    }
                } else {
                    for i in 1..=4u32 {
                        apal[i as usize + 1] = (((5 - i) * a0 + i * a1 + 2) / 5) as u8;
                    }
                    apal[6] = 0;
                    apal[7] = 255;
                }
                let lo = u32le(d, o + 2);
                let hi = u32::from(u16le(d, o + 6));
                for (i, a) in alpha.iter_mut().enumerate() {
                    let b = (i * 3) as u32;
                    let idx = if b < 30 {
                        (lo >> b) & 7
                    } else if b == 30 {
                        ((lo >> 30) | (hi << 2)) & 7
                    } else {
                        (hi >> (b - 32)) & 7
                    };
                    *a = apal[idx as usize];
                }
                o += 8;
            }
            let c0 = u32::from(u16le(d, o));
            let c1 = u32::from(u16le(d, o + 2));
            let (r0, g0, b0) = (u32::from(e5(c0 >> 11)), u32::from(e6((c0 >> 5) & 63)), u32::from(e5(c0 & 31)));
            let (r1, g1, b1) = (u32::from(e5(c1 >> 11)), u32::from(e6((c1 >> 5) & 63)), u32::from(e5(c1 & 31)));
            pal[..8].copy_from_slice(&[r0 as u8, g0 as u8, b0 as u8, 255, r1 as u8, g1 as u8, b1 as u8, 255]);
            if mode != Dxt::Dxt1 || c0 > c1 {
                pal[8..12].copy_from_slice(&[((2 * r0 + r1 + 1) / 3) as u8, ((2 * g0 + g1 + 1) / 3) as u8, ((2 * b0 + b1 + 1) / 3) as u8, 255]);
                pal[12..16].copy_from_slice(&[((r0 + 2 * r1 + 1) / 3) as u8, ((g0 + 2 * g1 + 1) / 3) as u8, ((b0 + 2 * b1 + 1) / 3) as u8, 255]);
            } else {
                pal[8..12].copy_from_slice(&[((r0 + r1) >> 1) as u8, ((g0 + g1) >> 1) as u8, ((b0 + b1) >> 1) as u8, 255]);
                pal[12..16].fill(0);
            }
            let bits = u32le(d, o + 4);
            for py in 0..4 {
                let y = by * 4 + py;
                if y >= h {
                    break;
                }
                for px in 0..4 {
                    let x = bx * 4 + px;
                    if x >= w {
                        break;
                    }
                    let i = py * 4 + px;
                    let k = (((bits >> (i * 2)) & 3) * 4) as usize;
                    let p = (y * w + x) * 4;
                    out[p..p + 3].copy_from_slice(&pal[k..k + 3]);
                    out[p + 3] = if mode != Dxt::Dxt1 { alpha[i] } else { pal[k + 3] };
                }
            }
        }
    }
    out
}

// ---------- DXT encode ----------

/// Quantise to RGB565 (integer inputs): truncating division, as the JS `(v * 31 + 127) / 255 << 11`.
#[inline]
fn q565(r: i32, g: i32, b: i32) -> u32 {
    (((r * 31 + 127) / 255) << 11 | ((g * 63 + 127) / 255) << 5 | ((b * 31 + 127) / 255)) as u32
}

/// Same for the refined (float) endpoints; `as i32` truncates like the JS ToInt32 of a positive double.
#[inline]
fn q565f(r: f64, g: f64, b: f64) -> u32 {
    let (r, g, b) = (((r * 31.0 + 127.0) / 255.0) as i32, ((g * 63.0 + 127.0) / 255.0) as i32, ((b * 31.0 + 127.0) / 255.0) as i32);
    ((r << 11) | (g << 5) | b) as u32
}

type Block = [u8; 64];

/// The colour channels of a block, one array each (the alpha channel is handled apart).
struct Rgb {
    r: [i32; 16],
    g: [i32; 16],
    b: [i32; 16],
}

impl Rgb {
    fn new(blk: &Block) -> Rgb {
        let mut c = Rgb { r: [0; 16], g: [0; 16], b: [0; 16] };
        for (i, p) in blk.chunks_exact(4).enumerate() {
            c.r[i] = i32::from(p[0]);
            c.g[i] = i32::from(p[1]);
            c.b[i] = i32::from(p[2]);
        }
        c
    }
}

/// Copy the 4x4 block (edge pixels clamped, so partial blocks repeat the border) as RGBA.
#[inline]
fn fetch_block(rgba: &[u8], w: usize, h: usize, bx: usize, by: usize, blk: &mut Block) {
    if bx * 4 + 4 <= w && by * 4 + 4 <= h {
        for py in 0..4 {
            let s = ((by * 4 + py) * w + bx * 4) * 4;
            blk[py * 16..py * 16 + 16].copy_from_slice(&rgba[s..s + 16]);
        }
        return;
    }
    for py in 0..4 {
        let y = (h - 1).min(by * 4 + py);
        for px in 0..4 {
            let x = (w - 1).min(bx * 4 + px);
            let s = (y * w + x) * 4;
            let t = (py * 4 + px) * 4;
            blk[t..t + 4].copy_from_slice(&rgba[s..s + 4]);
        }
    }
}

#[inline]
fn palette(c0: u32, c1: u32) -> ([i32; 4], [i32; 4], [i32; 4]) {
    let (r0, g0, b0) = (i32::from(e5(c0 >> 11)), i32::from(e6((c0 >> 5) & 63)), i32::from(e5(c0 & 31)));
    let (r1, g1, b1) = (i32::from(e5(c1 >> 11)), i32::from(e6((c1 >> 5) & 63)), i32::from(e5(c1 & 31)));
    (
        [r0, r1, (2 * r0 + r1 + 1) / 3, (r0 + 2 * r1 + 1) / 3],
        [g0, g1, (2 * g0 + g1 + 1) / 3, (g0 + 2 * g1 + 1) / 3],
        [b0, b1, (2 * b0 + b1 + 1) / 3, (b0 + 2 * b1 + 1) / 3],
    )
}

/// Assign each pixel to the nearest palette entry (ties go to the lowest index). Returns the packed indices and the
/// squared error. Branchless: the key `distance * 4 + index` orders by distance first, then index, which is what the
/// JS strict `<` scan over the four entries does.
#[inline]
fn match_colors(c: &Rgb, c0: u32, c1: u32) -> (u32, i32) {
    let (pr, pg, pb) = palette(c0, c1);
    let (mut idx, mut err) = (0u32, 0i32);
    for i in 0..16 {
        let (r, g, b) = (c.r[i], c.g[i], c.b[i]);
        let mut key = i32::MAX;
        for k in 0..4 {
            let (dr, dg, db) = (r - pr[k], g - pg[k], b - pb[k]);
            key = key.min(((dr * dr + dg * dg + db * db) << 2) | k as i32);
        }
        idx |= ((key & 3) as u32) << (i * 2);
        err += key >> 2;
    }
    (idx, err)
}

/// Weight of c0 (out of 3) for each index.
const W0: [i32; 4] = [3, 0, 2, 1];

/// Least-squares refit of the endpoints for the given indices.
fn refine(px: &Rgb, idx: u32) -> Option<(u32, u32)> {
    let (mut a, mut b, mut c) = (0i32, 0i32, 0i32);
    let (mut r0, mut g0, mut b0, mut r1, mut g1, mut b1) = (0i32, 0i32, 0i32, 0i32, 0i32, 0i32);
    for i in 0..16 {
        let w0 = W0[((idx >> (i * 2)) & 3) as usize];
        let w1 = 3 - w0;
        let (r, g, bl) = (px.r[i], px.g[i], px.b[i]);
        a += w0 * w0;
        b += w0 * w1;
        c += w1 * w1;
        r0 += w0 * r;
        g0 += w0 * g;
        b0 += w0 * bl;
        r1 += w1 * r;
        g1 += w1 * g;
        b1 += w1 * bl;
    }
    let det = a * c - b * b;
    if det == 0 {
        return None;
    }
    let s = 3.0 / f64::from(det);
    let (a, b, c) = (f64::from(a), f64::from(b), f64::from(c));
    let f = |v: i32| f64::from(v);
    let cl = |v: f64| v.clamp(0.0, 255.0); // NaN passes through, like the JS comparisons
    let (rr0, gg0, bb0) = (cl((c * f(r0) - b * f(r1)) * s), cl((c * f(g0) - b * f(g1)) * s), cl((c * f(b0) - b * f(b1)) * s));
    let (rr1, gg1, bb1) = (cl((a * f(r1) - b * f(r0)) * s), cl((a * f(g1) - b * f(g0)) * s), cl((a * f(b1) - b * f(b0)) * s));
    Some((q565f(rr0, gg0, bb0), q565f(rr1, gg1, bb1)))
}

fn encode_color_block(blk: &Block, out: &mut [u8]) {
    let c = &Rgb::new(blk);
    let (mut min_r, mut min_g, mut min_b, mut max_r, mut max_g, mut max_b) = (255i32, 255i32, 255i32, 0i32, 0i32, 0i32);
    for i in 0..16 {
        min_r = min_r.min(c.r[i]);
        max_r = max_r.max(c.r[i]);
        min_g = min_g.min(c.g[i]);
        max_g = max_g.max(c.g[i]);
        min_b = min_b.min(c.b[i]);
        max_b = max_b.max(c.b[i]);
    }
    if min_r == max_r && min_g == max_g && min_b == max_b {
        // flat block
        let c = q565(min_r, min_g, min_b);
        out[..8].copy_from_slice(&[c as u8, (c >> 8) as u8, c as u8, (c >> 8) as u8, 0, 0, 0, 0]);
        return;
    }
    // principal axis (power iteration on the covariance matrix, seeded with the extents)
    // Covariance of the block. With the mean S/16 every product and partial sum of the JS float loop is an exact
    // multiple of 1/256 far below 2^53, so the integer form (16 * sum(ab) - sum(a) * sum(b)) / 16 gives the same doubles.
    let (mut sr, mut sg, mut sb) = (0i32, 0i32, 0i32);
    let (mut srr, mut srg, mut srb, mut sgg, mut sgb, mut sbb) = (0i32, 0i32, 0i32, 0i32, 0i32, 0i32);
    for i in 0..16 {
        let (r, g, b) = (c.r[i], c.g[i], c.b[i]);
        sr += r;
        sg += g;
        sb += b;
        srr += r * r;
        srg += r * g;
        srb += r * b;
        sgg += g * g;
        sgb += g * b;
        sbb += b * b;
    }
    let cov = |sab: i32, sa: i32, sb: i32| f64::from(16 * sab - sa * sb) / 16.0;
    let (xx, xy, xz, yy, yz, zz) = (cov(srr, sr, sr), cov(srg, sr, sg), cov(srb, sr, sb), cov(sgg, sg, sg), cov(sgb, sg, sb), cov(sbb, sb, sb));
    let (mut vx, mut vy, mut vz) = (f64::from(max_r - min_r), f64::from(max_g - min_g), f64::from(max_b - min_b));
    for _ in 0..4 {
        let nx = xx * vx + xy * vy + xz * vz;
        let ny = xy * vx + yy * vy + yz * vz;
        let nz = xz * vx + yz * vy + zz * vz;
        let m = nx.abs().max(ny.abs()).max(nz.abs());
        if m == 0.0 {
            break;
        }
        vx = nx / m;
        vy = ny / m;
        vz = nz / m;
    }
    let (mut min_d, mut max_d, mut min_i, mut max_i) = (f64::INFINITY, f64::NEG_INFINITY, 0usize, 0usize);
    for i in 0..16 {
        let d = f64::from(c.r[i]) * vx + f64::from(c.g[i]) * vy + f64::from(c.b[i]) * vz;
        if d < min_d {
            min_d = d;
            min_i = i;
        }
        if d > max_d {
            max_d = d;
            max_i = i;
        }
    }
    let px = |i: usize| q565(c.r[i], c.g[i], c.b[i]);
    let (mut c0, mut c1) = (px(max_i), px(min_i));
    let (mut best_c0, mut best_c1) = (c0, c1);
    let (mut best_idx, mut best_err) = match_colors(c, c0, c1);
    for _ in 0..2 {
        if best_err <= 0 {
            break;
        }
        let Some((n0, n1)) = refine(c, best_idx) else { break };
        if n0 == c0 && n1 == c1 {
            break;
        }
        c0 = n0;
        c1 = n1;
        let (idx, err) = match_colors(c, c0, c1);
        if err < best_err {
            best_err = err;
            best_c0 = c0;
            best_c1 = c1;
            best_idx = idx;
        } else {
            break;
        }
    }
    if best_c0 < best_c1 {
        std::mem::swap(&mut best_c0, &mut best_c1);
        best_idx ^= 0x5555_5555;
    } else if best_c0 == best_c1 {
        best_idx = 0;
    }
    out[0] = best_c0 as u8;
    out[1] = (best_c0 >> 8) as u8;
    out[2] = best_c1 as u8;
    out[3] = (best_c1 >> 8) as u8;
    out[4..8].copy_from_slice(&best_idx.to_le_bytes());
}

fn encode_alpha_block(blk: &Block, out: &mut [u8]) {
    let (mut min, mut max) = (255u8, 0u8);
    for p in blk.chunks_exact(4) {
        min = min.min(p[3]);
        max = max.max(p[3]);
    }
    out[0] = max;
    out[1] = min;
    out[2..8].fill(0);
    if min == max {
        return;
    }
    let (mx, mn) = (i32::from(max), i32::from(min));
    let mut apal = [mx, mn, 0, 0, 0, 0, 0, 0];
    for i in 1..=6i32 {
        apal[i as usize + 1] = ((7 - i) * mx + i * mn + 3) / 7;
    }
    let mut acc = 0u64;
    for i in 0..16 {
        let a = i32::from(blk[i * 4 + 3]);
        // key = distance * 8 + index: the smallest wins, ties go to the lowest index (the JS strict `<` scan)
        let mut key = i32::MAX;
        for (k, &pv) in apal.iter().enumerate() {
            key = key.min(((a - pv).abs() << 3) | k as i32);
        }
        let best = (key & 7) as u64;
        acc |= best << (i * 3);
    }
    out[2..8].copy_from_slice(&acc.to_le_bytes()[..6]);
}

/// Encode RGBA8 to DXT1 (`fmt::DXT1`) or DXT5 (`fmt::DXT5`).
pub fn encode_dxt(rgba: &[u8], w: usize, h: usize, f: i32) -> Vec<u8> {
    let bw = ((w + 3) >> 2).max(1);
    let bh = ((h + 3) >> 2).max(1);
    let alpha = f == fmt::DXT5;
    let bs = if alpha { 16 } else { 8 };
    let mut out = vec![0u8; bw * bh * bs];
    let mut blk: Block = [0; 64];
    for (n, o) in out.chunks_exact_mut(bs).enumerate() {
        fetch_block(rgba, w, h, n % bw, n / bw, &mut blk);
        if alpha {
            encode_alpha_block(&blk, &mut o[..8]);
            encode_color_block(&blk, &mut o[8..]);
        } else {
            encode_color_block(&blk, o);
        }
    }
    out
}

// ---------- resampling ----------

pub struct Mip {
    pub rgba: Vec<u8>,
    pub w: usize,
    pub h: usize,
}

/// 2x2 box downsample (exact for power-of-two sizes), rounding to nearest.
pub fn halve(rgba: &[u8], w: usize, h: usize) -> Mip {
    let nw = (w >> 1).max(1);
    let nh = (h >> 1).max(1);
    let mut out = vec![0u8; nw * nh * 4];
    let (sx, sy) = (if w > 1 { 2 } else { 1 }, if h > 1 { 2 } else { 1 });
    let cnt = (sx * sy) as u32;
    let half = cnt >> 1;
    if sx == 2 && sy == 2 {
        // the common case, without the generic inner loops: sum of four, rounded to nearest
        for (y, row) in out.chunks_exact_mut(nw * 4).enumerate() {
            let r0 = &rgba[2 * y * w * 4..(2 * y + 1) * w * 4];
            let r1 = &rgba[(2 * y + 1) * w * 4..(2 * y + 2) * w * 4];
            for (x, t) in row.chunks_exact_mut(4).enumerate() {
                let (a, b) = (&r0[x * 8..x * 8 + 8], &r1[x * 8..x * 8 + 8]);
                for c in 0..4 {
                    t[c] = ((u32::from(a[c]) + u32::from(a[c + 4]) + u32::from(b[c]) + u32::from(b[c + 4]) + 2) >> 2) as u8;
                }
            }
        }
        return Mip { rgba: out, w: nw, h: nh };
    }
    for y in 0..nh {
        let row = &mut out[y * nw * 4..(y + 1) * nw * 4];
        for (x, t) in row.chunks_exact_mut(4).enumerate() {
            let mut sum = [0u32; 4];
            for dy in 0..sy {
                for dx in 0..sx {
                    let s = ((y * sy + dy) * w + (x * sx + dx)) * 4;
                    for c in 0..4 {
                        sum[c] += u32::from(rgba[s + c]);
                    }
                }
            }
            for c in 0..4 {
                t[c] = ((sum[c] + half) / cnt) as u8;
            }
        }
    }
    Mip { rgba: out, w: nw, h: nh }
}

pub fn has_alpha(rgba: &[u8]) -> bool {
    rgba.chunks_exact(4).any(|p| p[3] != 255)
}

// ---------- writer ----------

pub const DEFAULT_REFLECTIVITY: [f32; 3] = [0.2, 0.2, 0.2];

/// f32 bits as the JS `writeFloatLE` produces them: every NaN becomes the canonical one.
fn f32_bytes(v: f32) -> [u8; 4] {
    if v.is_nan() { 0x7fc0_0000u32.to_le_bytes() } else { v.to_le_bytes() }
}

/// Build a VTF 7.2 file. `mips`: largest first.
pub fn write(mips: &[Mip], f: i32, fl: u32, reflectivity: [f32; 3], bump_scale: f32) -> Vec<u8> {
    let (w, h) = (mips[0].w, mips[0].h);
    // the 16x16-or-smaller thumbnail: the first mip that small, else the last one halved down
    let base = mips.iter().find(|m| m.w.max(m.h) <= 16).unwrap_or(&mips[mips.len() - 1]);
    let halved;
    let thumb_src = if base.w.max(base.h) <= 16 {
        base
    } else {
        let mut m = halve(&base.rgba, base.w, base.h);
        while m.w.max(m.h) > 16 {
            m = halve(&m.rgba, m.w, m.h);
        }
        halved = m;
        &halved
    };
    let thumb = encode_dxt(&thumb_src.rgba, thumb_src.w, thumb_src.h, fmt::DXT1);
    let mut hdr = [0u8; 80];
    hdr[0..4].copy_from_slice(b"VTF\0");
    hdr[4..8].copy_from_slice(&7u32.to_le_bytes());
    hdr[8..12].copy_from_slice(&2u32.to_le_bytes());
    hdr[12..16].copy_from_slice(&80u32.to_le_bytes());
    hdr[16..18].copy_from_slice(&(w as u16).to_le_bytes());
    hdr[18..20].copy_from_slice(&(h as u16).to_le_bytes());
    let mut fl = fl & !(ONEBITALPHA | EIGHTBITALPHA);
    if f == fmt::DXT5 || f == fmt::BGRA8888 {
        fl |= EIGHTBITALPHA;
    }
    if mips.len() == 1 {
        fl |= NOMIP;
    }
    hdr[20..24].copy_from_slice(&fl.to_le_bytes());
    hdr[24..26].copy_from_slice(&1u16.to_le_bytes());
    for (i, r) in reflectivity.iter().enumerate() {
        hdr[32 + i * 4..36 + i * 4].copy_from_slice(&f32_bytes(*r));
    }
    hdr[48..52].copy_from_slice(&f32_bytes(bump_scale));
    hdr[52..56].copy_from_slice(&f.to_le_bytes());
    hdr[56] = mips.len() as u8;
    hdr[57..61].copy_from_slice(&13i32.to_le_bytes());
    hdr[61] = thumb_src.w as u8;
    hdr[62] = thumb_src.h as u8;
    hdr[63..65].copy_from_slice(&1u16.to_le_bytes());
    let mut out = Vec::with_capacity(80 + thumb.len() + mips.iter().map(|m| m.w * m.h * 4).sum::<usize>() / 2);
    out.extend_from_slice(&hdr);
    out.extend_from_slice(&thumb);
    for m in mips.iter().rev() {
        encode_image_into(&mut out, &m.rgba, m.w, m.h, f);
    }
    out
}

fn encode_image_into(out: &mut Vec<u8>, rgba: &[u8], w: usize, h: usize, f: i32) {
    if f == fmt::DXT1 || f == fmt::DXT5 {
        out.extend_from_slice(&encode_dxt(rgba, w, h, f));
    } else if f == fmt::BGRA8888 {
        for p in rgba[..w * h * 4].chunks_exact(4) {
            out.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    } else {
        for p in rgba[..w * h * 4].chunks_exact(4) {
            out.extend_from_slice(&[p[2], p[1], p[0]]);
        }
    }
}

/// Encode RGBA8 into one of the formats the writer supports: DXT1, DXT5, BGR888, BGRA8888.
pub fn encode_image(rgba: &[u8], w: usize, h: usize, f: i32) -> Vec<u8> {
    let mut out = Vec::new();
    encode_image_into(&mut out, rgba, w, h, f);
    out
}

pub struct Reencoded {
    pub buf: Vec<u8>,
    pub fmt: i32,
    pub w: usize,
    pub h: usize,
}

/// Re-encode a texture: optional downscale to `max_size` (0 = none), then DXT1 (opaque) / DXT5 (alpha),
/// or - with `compress` false - lossless BGR888 / BGRA8888 (used for normal maps).
pub fn reencode(buf: &[u8], h: &Header, max_size: usize, compress: bool) -> Result<Reencoded, String> {
    let mut rgba = decode(buf, h)?;
    let (mut w, mut ht) = (usize::from(h.width), usize::from(h.height));
    while max_size > 0 && w.max(ht) > max_size {
        let m = halve(&rgba, w, ht);
        (rgba, w, ht) = (m.rgba, m.w, m.h);
    }
    let alpha = has_alpha(&rgba);
    let f = match (compress, alpha) {
        (true, true) => fmt::DXT5,
        (true, false) => fmt::DXT1,
        (false, true) => fmt::BGRA8888,
        (false, false) => fmt::BGR888,
    };
    let mut mips = vec![Mip { rgba, w, h: ht }];
    if h.flags & NOMIP == 0 {
        while mips[mips.len() - 1].w > 1 || mips[mips.len() - 1].h > 1 {
            let last = &mips[mips.len() - 1];
            let m = halve(&last.rgba, last.w, last.h);
            mips.push(m);
        }
    }
    Ok(Reencoded { buf: write(&mips, f, h.flags, h.reflectivity, h.bump_scale), fmt: f, w, h: ht })
}

/// DXT5 texture whose alpha is 255 everywhere -> DXT1, without touching a single colour (lossless, half the size).
/// The header, thumbnail and other resources are kept byte for byte. `Ok(None)` when the texture does not qualify.
pub fn strip_opaque_alpha(buf: &[u8], h: &Header) -> Result<Option<Vec<u8>>, String> {
    if h.format != fmt::DXT5 || h.frames != 1 || h.faces != 1 || h.depth != 1 {
        return Ok(None);
    }
    let start = high_res_offset(h);
    if start < 0 {
        return Ok(None);
    }
    let mut total = 0i64;
    for i in (0..u32::from(h.mip_count)).rev() {
        total += ((mip_dim(h.width, i) + 3) >> 2).max(1) * ((mip_dim(h.height, i) + 3) >> 2).max(1);
    }
    if start + total * 16 != buf.len() as i64 {
        return Ok(None); // image data must be the last thing in the file
    }
    if h.minor >= 3 && h.resources.iter().any(|r| r.tag != 0x30 && r.tag != 0x01 && r.flags & 2 == 0 && i64::from(r.data) > start) {
        return Ok(None);
    }
    let (start, total) = (start as usize, total as usize);
    if start < 56 {
        return Err("The value of \"offset\" is out of range. It must be >= 0 and <= ".to_string() + &(start as i64 - 4).to_string() + ". Received 52");
    }
    let mut out = vec![0u8; start + total * 8];
    out[..start].copy_from_slice(&buf[..start]);
    for (src, dst) in buf[start..].chunks_exact(16).zip(out[start..].chunks_exact_mut(8)) {
        let (a0, a1) = (src[0], src[1]);
        // opaque block: both endpoints 255, or a0 = 255 with every index pointing at it
        if a0 != 255 || (a1 != 255 && (src[2] | src[3] | src[4] | src[5] | src[6] | src[7]) != 0) {
            return Ok(None);
        }
        let c0 = u16le(src, 8);
        let c1 = u16le(src, 10);
        if c0 > c1 {
            dst.copy_from_slice(&src[8..16]);
        } else if c0 == c1 {
            dst.copy_from_slice(&[src[8], src[9], src[8], src[9], 0, 0, 0, 0]);
        } else {
            // DXT1 needs c0 > c1 for its 4-colour mode: swap the endpoints and flip the indices (0<->1, 2<->3)
            dst[0] = src[10];
            dst[1] = src[11];
            dst[2] = src[8];
            dst[3] = src[9];
            for k in 4..8 {
                dst[k] = src[8 + k] ^ 0x55;
            }
        }
    }
    out[52..56].copy_from_slice(&13i32.to_le_bytes());
    out[20..24].copy_from_slice(&(h.flags & !(ONEBITALPHA | EIGHTBITALPHA)).to_le_bytes());
    Ok(Some(out))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn make_rgba(w: usize, h: usize, alpha: bool) -> Vec<u8> {
        let mut d = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                d[i] = (x * 255 / (w - 1)) as u8;
                d[i + 1] = (y * 255 / (h - 1)) as u8;
                d[i + 2] = if (x ^ y) & 8 != 0 { 200 } else { 40 };
                d[i + 3] = if alpha { (x * 255 / (w - 1)) as u8 } else { 255 };
            }
        }
        d
    }

    /// Uncompressed single-mip VTF fixture (fmt 0, 12, 2, 3 or 5), no thumbnail (format -1).
    pub fn make_vtf(w: usize, h: usize, f: i32, rgba: &[u8], minor: u32) -> Vec<u8> {
        let bpp = match f {
            0 | 12 => 4,
            2 | 3 => 3,
            _ => 1,
        };
        let mut data = vec![0u8; w * h * bpp];
        for i in 0..w * h {
            let (r, g, b, a) = (rgba[i * 4], rgba[i * 4 + 1], rgba[i * 4 + 2], rgba[i * 4 + 3]);
            match f {
                0 => data[i * 4..i * 4 + 4].copy_from_slice(&[r, g, b, a]),
                12 => data[i * 4..i * 4 + 4].copy_from_slice(&[b, g, r, a]),
                2 => data[i * 3..i * 3 + 3].copy_from_slice(&[r, g, b]),
                3 => data[i * 3..i * 3 + 3].copy_from_slice(&[b, g, r]),
                _ => data[i] = r,
            }
        }
        let mut hdr = vec![0u8; if minor >= 3 { 96 } else { 80 }];
        hdr[0..4].copy_from_slice(b"VTF\0");
        hdr[4..8].copy_from_slice(&7u32.to_le_bytes());
        hdr[8..12].copy_from_slice(&minor.to_le_bytes());
        let hl = hdr.len() as u32;
        hdr[12..16].copy_from_slice(&hl.to_le_bytes());
        hdr[16..18].copy_from_slice(&(w as u16).to_le_bytes());
        hdr[18..20].copy_from_slice(&(h as u16).to_le_bytes());
        hdr[20..24].copy_from_slice(&(if f == 0 || f == 12 { 0x2000u32 } else { 0 }).to_le_bytes());
        hdr[24..26].copy_from_slice(&1u16.to_le_bytes());
        hdr[52..56].copy_from_slice(&f.to_le_bytes());
        hdr[56] = 1;
        hdr[57..61].copy_from_slice(&(-1i32).to_le_bytes());
        hdr[63..65].copy_from_slice(&1u16.to_le_bytes());
        if minor >= 3 {
            hdr[68..72].copy_from_slice(&2u32.to_le_bytes());
            hdr[80..88].copy_from_slice(&[0x01, 0, 0, 2, 0, 0, 0, 0]);
            hdr[88..92].copy_from_slice(&[0x30, 0, 0, 0]);
            hdr[92..96].copy_from_slice(&96u32.to_le_bytes());
        }
        hdr.extend_from_slice(&data);
        hdr
    }

    fn psnr(a: &[u8], b: &[u8], skip_alpha: bool) -> f64 {
        let (mut se, mut n) = (0f64, 0f64);
        for (i, (x, y)) in a.iter().zip(b).enumerate() {
            if skip_alpha && i & 3 == 3 {
                continue;
            }
            let d = f64::from(*x) - f64::from(*y);
            se += d * d;
            n += 1.0;
        }
        if se > 0.0 { 10.0 * (255.0 * 255.0 / (se / n)).log10() } else { 99.0 }
    }

    fn one(rgba: Vec<u8>, w: usize, h: usize) -> Vec<Mip> {
        vec![Mip { rgba, w, h }]
    }

    #[test]
    fn parses_72_and_73_headers_and_decodes_8bit_formats() {
        let rgba = make_rgba(64, 32, true);
        for (f, minor) in [(0, 2), (12, 3), (2, 2), (5, 5)] {
            let buf = make_vtf(64, 32, f, &rgba, minor);
            let h = parse(&buf).unwrap();
            assert_eq!((h.width, h.format, h.minor), (64, f, minor));
            let out = decode(&buf, &h).unwrap();
            if f == 0 || f == 12 {
                assert_eq!(out, rgba);
            } else if f == 2 {
                for (i, v) in out.iter().enumerate() {
                    assert_eq!(*v, if i & 3 == 3 { 255 } else { rgba[i] });
                }
            } else {
                for i in (0..out.len()).step_by(4) {
                    assert_eq!(out[i], rgba[i]);
                }
            }
        }
    }

    #[test]
    fn dxt_round_trip_is_close_to_the_source() {
        let rgba = make_rgba(64, 64, true);
        assert_eq!(encode_dxt(&rgba, 64, 64, fmt::DXT5).len(), 16 * 16 * 16);
        let full = write(&one(rgba.clone(), 64, 64), fmt::DXT5, 0, DEFAULT_REFLECTIVITY, 1.0);
        let h = parse(&full).unwrap();
        assert_eq!((h.version().as_str(), h.format, h.low_width), ("7.2", 15, 16));
        assert!(psnr(&rgba, &decode(&full, &h).unwrap(), false) > 30.0, "DXT5 quality");
        let opaque = make_rgba(64, 64, false);
        let full1 = write(&one(opaque.clone(), 64, 64), fmt::DXT1, 0, DEFAULT_REFLECTIVITY, 1.0);
        assert!(psnr(&opaque, &decode(&full1, &parse(&full1).unwrap()).unwrap(), true) > 30.0, "DXT1 quality");
    }

    #[test]
    fn reencode_downscale_mip_chain_alpha_detection_flags() {
        let src = make_vtf(256, 128, 0, &make_rgba(256, 128, false), 3);
        let h = parse(&src).unwrap();
        let r = reencode(&src, &h, 64, true).unwrap();
        assert_eq!((r.w, r.h, r.fmt), (64, 32, fmt::DXT1), "opaque -> DXT1");
        let h2 = parse(&r.buf).unwrap();
        assert_eq!(h2.mip_count, 7);
        assert_eq!(h2.flags & 0x3000, 0, "alpha flags cleared");
        assert!(r.buf.len() < src.len() / 10);
        let with_a = make_vtf(64, 64, 12, &make_rgba(64, 64, true), 2);
        let r = reencode(&with_a, &parse(&with_a).unwrap(), 0, true).unwrap();
        assert_eq!(r.fmt, fmt::DXT5, "alpha -> DXT5");
        assert!(parse(&r.buf).unwrap().flags & 0x2000 != 0);
    }

    #[test]
    fn lossless_dxt5_to_dxt1() {
        let m = vec![Mip { rgba: make_rgba(64, 64, false), w: 64, h: 64 }, Mip { rgba: make_rgba(32, 32, false), w: 32, h: 32 }];
        let mut opaque = write(&m, fmt::DXT5, 0x2000, DEFAULT_REFLECTIVITY, 1.0);
        // force the "endpoints in the wrong order" and "equal endpoints" paths on the first two blocks of the top mip
        let top = opaque.len() - 16 * 16 * 16;
        let c0 = u16le(&opaque, top + 8);
        let c1 = u16le(&opaque, top + 10);
        opaque[top + 8..top + 10].copy_from_slice(&c0.min(c1).to_le_bytes());
        opaque[top + 10..top + 12].copy_from_slice(&c0.max(c1).to_le_bytes());
        opaque[top + 24..top + 26].copy_from_slice(&0x1234u16.to_le_bytes());
        opaque[top + 26..top + 28].copy_from_slice(&0x1234u16.to_le_bytes());
        opaque[top + 28..top + 32].copy_from_slice(&0xe4e4_e4e4u32.to_le_bytes());
        let h = parse(&opaque).unwrap();
        let slim = strip_opaque_alpha(&opaque, &h).unwrap().unwrap();
        let h2 = parse(&slim).unwrap();
        assert_eq!((h2.format_name().as_str(), h2.width, h2.mip_count, h2.flags & 0x3000), ("DXT1", 64, 2, 0));
        assert!((slim.len() as f64) < opaque.len() as f64 * 0.6);
        assert_eq!(decode(&slim, &h2).unwrap(), decode(&opaque, &h).unwrap());
        let with_alpha = write(&one(make_rgba(64, 64, true), 64, 64), fmt::DXT5, 0x2000, DEFAULT_REFLECTIVITY, 1.0);
        assert!(strip_opaque_alpha(&with_alpha, &parse(&with_alpha).unwrap()).unwrap().is_none(), "a used alpha channel is never dropped");
    }

    #[test]
    fn hostile_header_is_refused() {
        let mut v = make_vtf(4, 4, 0, &make_rgba(4, 4, false), 2);
        v[16..18].copy_from_slice(&65535u16.to_le_bytes());
        v[18..20].copy_from_slice(&65535u16.to_le_bytes());
        assert_eq!(decode(&v, &parse(&v).unwrap()).unwrap_err(), "unreasonable texture size");
        let mut t = make_vtf(64, 64, 0, &make_rgba(64, 64, false), 2);
        t.truncate(100);
        assert_eq!(decode(&t, &parse(&t).unwrap()).unwrap_err(), "truncated file");
        assert!(parse(&t[..60]).is_none());
        // mip count 255: shifts wrap modulo 32 like the JS reader, offsets stay in i64
        let mut m = make_vtf(64, 64, 0, &make_rgba(64, 64, false), 2);
        m[56] = 255;
        assert_eq!(decode(&m, &parse(&m).unwrap()).unwrap_err(), "truncated file");
    }

    #[test]
    fn image_size_and_halve() {
        assert_eq!(image_size(13, 5, 5), 4 * 8);
        assert_eq!(image_size(15, 1, 1), 16);
        assert_eq!(image_size(0, 10, 10), 400);
        assert_eq!(image_size(9, 10, 10), -1);
        let m = halve(&[10, 20, 30, 40, 11, 21, 31, 41, 12, 22, 32, 42, 13, 23, 33, 44], 2, 2);
        assert_eq!((m.w, m.h, m.rgba), (1, 1, vec![12, 22, 32, 42])); // sums 46, 86, 126, 167, rounded to nearest
        assert!(!has_alpha(&[1, 2, 3, 255]) && has_alpha(&[1, 2, 3, 254]));
    }
}
