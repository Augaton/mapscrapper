//! Builders for synthetic BSP / zip / GMA files (ports of makeZip, makeBSP, makeGMA, vectorGMA of test/fixtures.js).
#![allow(dead_code)]

use mapscraper::crc32::crc32;

#[path = "lzma_vector.rs"]
mod lzma_vector;

pub type Files<'a> = Vec<(&'a str, Vec<u8>)>;

/// The `.lzma` stream of `vector_gma()` made by xz.
pub fn lzma_vector() -> Vec<u8> {
    let hex: String = lzma_vector::VECTOR_HEX.concat();
    (0..hex.len() / 2).map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap()).collect()
}

fn p32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}

fn put16(b: &mut [u8], at: usize, x: u16) {
    b[at..at + 2].copy_from_slice(&x.to_le_bytes());
}
fn put32(b: &mut [u8], at: usize, x: u32) {
    b[at..at + 4].copy_from_slice(&x.to_le_bytes());
}

/// Stored (uncompressed) zip archive.
pub fn make_zip(files: &Files) -> Vec<u8> {
    let (mut locals, mut central) = (Vec::new(), Vec::new());
    let mut pos = 0u32;
    for (name, data) in files {
        let nb = name.as_bytes();
        let crc = crc32(data);
        let mut l = vec![0u8; 30];
        put32(&mut l, 0, 0x04034b50);
        put16(&mut l, 4, 10);
        put32(&mut l, 14, crc);
        put32(&mut l, 18, data.len() as u32);
        put32(&mut l, 22, data.len() as u32);
        put16(&mut l, 26, nb.len() as u16);
        let mut c = vec![0u8; 46];
        put32(&mut c, 0, 0x02014b50);
        put16(&mut c, 4, 20);
        put16(&mut c, 6, 10);
        put32(&mut c, 16, crc);
        put32(&mut c, 20, data.len() as u32);
        put32(&mut c, 24, data.len() as u32);
        put16(&mut c, 28, nb.len() as u16);
        put32(&mut c, 42, pos);
        locals.extend_from_slice(&l);
        locals.extend_from_slice(nb);
        locals.extend_from_slice(data);
        central.extend_from_slice(&c);
        central.extend_from_slice(nb);
        pos += 30 + nb.len() as u32 + data.len() as u32;
    }
    let mut end = vec![0u8; 22];
    put32(&mut end, 0, 0x06054b50);
    put16(&mut end, 8, files.len() as u16);
    put16(&mut end, 10, files.len() as u16);
    put32(&mut end, 12, central.len() as u32);
    put32(&mut end, 16, pos);
    [locals, central, end].concat()
}

pub struct BspSpec<'a> {
    pub entities: Vec<Vec<(&'a str, &'a str)>>,
    pub texdata: Vec<&'a str>,
    /// (model, skin)
    pub static_props: Vec<(&'a str, i32)>,
    pub pak: Files<'a>,
    pub pak_last: bool,
}

impl Default for BspSpec<'_> {
    fn default() -> Self {
        BspSpec { entities: vec![], texdata: vec![], static_props: vec![], pak: vec![], pak_last: true }
    }
}

/// Minimal VBSP v20: entity lump, texdata strings, static prop game lump (v10 layout, 76-byte props) and pakfile.
pub fn make_bsp(o: &BspSpec) -> Vec<u8> {
    let mut ent = String::new();
    for e in &o.entities {
        ent += "{\n";
        ent += &e.iter().map(|(k, v)| format!("\"{k}\" \"{v}\"")).collect::<Vec<_>>().join("\n");
        ent += "\n}\n";
    }
    ent.push('\0');
    let ent_lump: Vec<u8> = ent.chars().map(|c| c as u8).collect();
    let tex_lump: Vec<u8> = o.texdata.iter().flat_map(|t| format!("{t}\0").into_bytes()).collect();

    let mut models: Vec<&str> = Vec::new();
    for (m, _) in &o.static_props {
        if !models.contains(m) {
            models.push(m);
        }
    }
    let mut sprp = vec![0u8; 4 + models.len() * 128 + 4 + 4 + o.static_props.len() * 76];
    let mut p = 0;
    put32(&mut sprp, p, models.len() as u32);
    p += 4;
    for m in &models {
        sprp[p..p + m.len()].copy_from_slice(m.as_bytes());
        p += 128;
    }
    p += 4; // leaves
    put32(&mut sprp, p, o.static_props.len() as u32);
    p += 4;
    for (m, skin) in &o.static_props {
        put16(&mut sprp, p + 24, models.iter().position(|x| x == m).unwrap() as u16);
        put32(&mut sprp, p + 32, *skin as u32);
        p += 76;
    }

    let zip = make_zip(&o.pak);
    let mut header = vec![0u8; 1036];
    header[0..4].copy_from_slice(b"VBSP");
    put32(&mut header, 4, 20);
    let mut body: Vec<u8> = Vec::new();
    let place = |header: &mut Vec<u8>, body: &mut Vec<u8>, index: usize, data: &[u8]| {
        let pos = 1036 + body.len();
        put32(header, 8 + index * 16, pos as u32);
        put32(header, 12 + index * 16, data.len() as u32);
        body.extend_from_slice(data);
        let pad = (4 - (pos + data.len()) % 4) % 4;
        body.extend(std::iter::repeat_n(0, pad));
    };
    place(&mut header, &mut body, 0, &ent_lump);
    if !o.pak_last {
        place(&mut header, &mut body, 40, &zip);
    }
    place(&mut header, &mut body, 43, &tex_lump);
    let pos = 1036 + body.len();
    // game lump: directory (1 entry) immediately followed by the sprp data; offsets are absolute
    let mut dir = vec![0u8; 20];
    put32(&mut dir, 0, 1);
    dir[4..8].copy_from_slice(b"prps");
    put16(&mut dir, 8, 0);
    put16(&mut dir, 10, 10);
    let dl = dir.len();
    put32(&mut dir, 12, (pos + dl) as u32);
    put32(&mut dir, 16, sprp.len() as u32);
    place(&mut header, &mut body, 35, &[dir, sprp].concat());
    if o.pak_last {
        place(&mut header, &mut body, 40, &zip);
    }
    [header, body].concat()
}

/// Garry's Mod addon archive (version 3, one description JSON).
pub fn make_gma(name: &str, files: &Files, timestamp: u64) -> Vec<u8> {
    let mut b: Vec<u8> = Vec::new();
    b.extend_from_slice(b"GMAD");
    b.push(3);
    b.extend_from_slice(&0u64.to_le_bytes());
    b.extend_from_slice(&timestamp.to_le_bytes());
    b.push(0);
    let s = |b: &mut Vec<u8>, t: &str| {
        b.extend_from_slice(t.as_bytes());
        b.push(0);
    };
    s(&mut b, name);
    s(&mut b, "{\"description\":\"d\",\"type\":\"model\",\"tags\":[\"fun\"]}");
    s(&mut b, "Author Name");
    p32(&mut b, 1);
    for (i, (fp, data)) in files.iter().enumerate() {
        p32(&mut b, i as u32 + 1);
        s(&mut b, fp);
        b.extend_from_slice(&(data.len() as u64).to_le_bytes());
        p32(&mut b, crc32(data));
    }
    p32(&mut b, 0);
    for (_, data) in files {
        b.extend_from_slice(data);
    }
    let crc = crc32(&b);
    p32(&mut b, crc);
    b
}

/// The addon whose LZMA-compressed form is `lzma_vector()`.
pub fn vector_gma() -> Vec<u8> {
    let filler: Vec<u8> = (0..3000usize).map(|i| ((i * 7 + (i >> 3)) & 0xff) as u8).collect();
    let packed = [b"VTF-packed-".to_vec(), filler].concat();
    make_gma(
        "Compressed Addon",
        &vec![
            ("materials/ws/packed.vmt", b"\"VertexLitGeneric\"\n{\n\t\"$basetexture\" \"ws/packed\"\n\t\"$bumpmap\" \"ws/packed_n\"\n}\n".to_vec()),
            ("materials/ws/packed.vtf", packed),
            ("materials/ws/packed_n.vtf", "normal normal normal normal normal normal normal normal normal normal".repeat(20).into_bytes()),
        ],
        1700000000,
    )
}
