//! Builders for the scraper tests: MDL / VPK / PCF files, a throw-away game folder and a VMF writer
//! (ports of test/fixtures.js and of the helpers at the top of the JS test files).
#![allow(dead_code)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};

fn w32(b: &mut [u8], at: usize, v: i32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn w16(b: &mut [u8], at: usize, v: i16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}
fn poke(b: &mut [u8], at: usize, s: &str) {
    b[at..at + s.len()].copy_from_slice(s.as_bytes());
}

/// test/fixtures.js makeMDL
pub fn make_mdl(textures: &[&str], cdtextures: &[&str], includes: &[&str], skins: Option<Vec<Vec<i16>>>, meshes: Option<&[i32]>) -> Vec<u8> {
    let mut buf = vec![0u8; 8192];
    poke(&mut buf, 0, "IDST");
    w32(&mut buf, 4, 48);
    poke(&mut buf, 12, "test.mdl");
    w32(&mut buf, 76, 8192);
    let mut cursor = 408usize;
    let mut str_pos = 4096usize;
    let mut put_str = |buf: &mut Vec<u8>, s: &str| {
        let o = str_pos;
        poke(buf, o, s);
        str_pos += s.len() + 1;
        o as i32
    };
    w32(&mut buf, 204, textures.len() as i32);
    w32(&mut buf, 208, cursor as i32);
    for (i, t) in textures.iter().enumerate() {
        let base = cursor + i * 64;
        let o = put_str(&mut buf, t);
        w32(&mut buf, base, o - base as i32);
    }
    cursor += textures.len() * 64;
    w32(&mut buf, 212, cdtextures.len() as i32);
    w32(&mut buf, 216, cursor as i32);
    for (i, d) in cdtextures.iter().enumerate() {
        let o = put_str(&mut buf, d);
        w32(&mut buf, cursor + i * 4, o);
    }
    cursor += cdtextures.len() * 4;
    let rows = skins.unwrap_or_else(|| vec![(0..textures.len() as i16).collect()]);
    w32(&mut buf, 220, rows[0].len() as i32);
    w32(&mut buf, 224, rows.len() as i32);
    w32(&mut buf, 228, cursor as i32);
    for (f, row) in rows.iter().enumerate() {
        for (r, &t) in row.iter().enumerate() {
            w16(&mut buf, cursor + (f * rows[0].len() + r) * 2, t);
        }
    }
    cursor += rows.len() * rows[0].len() * 2;
    w32(&mut buf, 336, includes.len() as i32);
    w32(&mut buf, 340, cursor as i32);
    for (i, n) in includes.iter().enumerate() {
        let base = cursor + i * 8;
        let o = put_str(&mut buf, n);
        w32(&mut buf, base + 4, o - base as i32);
    }
    if let Some(meshes) = meshes {
        // one bodypart -> one model -> one mesh per material slot
        let (bp, mo) = (3000usize, 3016usize);
        let me = mo + 148;
        w32(&mut buf, 232, 1);
        w32(&mut buf, 236, bp as i32);
        w32(&mut buf, bp + 4, 1);
        w32(&mut buf, bp + 12, 16);
        w32(&mut buf, mo + 72, meshes.len() as i32);
        w32(&mut buf, mo + 76, 148);
        for (i, &slot) in meshes.iter().enumerate() {
            w32(&mut buf, me + i * 116, slot);
        }
    }
    buf
}

/// test/run.js makeVPK: v1 tree whose files live in the _dir itself (1 byte each, offset 0).
pub fn make_vpk(entries: &[&str]) -> Vec<u8> {
    type Dirs = Vec<(String, Vec<String>)>;
    let mut by_ext: Vec<(String, Dirs)> = Vec::new();
    for e in entries {
        let (dir_name, file) = e.rsplit_once('/').unwrap_or(("", e));
        let (name, ext) = file.rsplit_once('.').unwrap();
        let ei = by_ext.iter().position(|(x, _)| x == ext).unwrap_or_else(|| {
            by_ext.push((ext.to_string(), Vec::new()));
            by_ext.len() - 1
        });
        let dirs = &mut by_ext[ei].1;
        let di = dirs.iter().position(|(d, _)| d == dir_name).unwrap_or_else(|| {
            dirs.push((dir_name.to_string(), Vec::new()));
            dirs.len() - 1
        });
        dirs[di].1.push(name.to_string());
    }
    let mut t: Vec<u8> = Vec::new();
    let z = |t: &mut Vec<u8>, s: &str| {
        t.extend_from_slice(s.as_bytes());
        t.push(0);
    };
    for (ext, dirs) in &by_ext {
        z(&mut t, ext);
        for (d, names) in dirs {
            z(&mut t, d);
            for n in names {
                z(&mut t, n);
                let mut e = [0u8; 18];
                e[6..8].copy_from_slice(&0x7fffu16.to_le_bytes());
                e[12..16].copy_from_slice(&1u32.to_le_bytes());
                e[16..18].copy_from_slice(&0xffffu16.to_le_bytes());
                t.extend_from_slice(&e);
            }
            z(&mut t, "");
        }
        z(&mut t, "");
    }
    z(&mut t, "");
    let mut out = Vec::new();
    out.extend_from_slice(&0x55aa1234u32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&(t.len() as u32).to_le_bytes());
    out.extend_from_slice(&t);
    out
}

/// test/fixtures.js makeVPKWithFiles: v1 whose files are stored inside the _dir file itself.
pub fn make_vpk_with_files(files: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut tree, mut data) = (Vec::new(), Vec::new());
    let mut offset = 0u32;
    let z = |t: &mut Vec<u8>, s: &str| {
        t.extend_from_slice(s.as_bytes());
        t.push(0);
    };
    for (rel, body) in files {
        let dot = rel.rfind('.').unwrap();
        let slash = rel.rfind('/').unwrap();
        z(&mut tree, &rel[dot + 1..]);
        z(&mut tree, &rel[..slash]);
        z(&mut tree, &rel[slash + 1..dot]);
        let mut e = [0u8; 18];
        e[6..8].copy_from_slice(&0x7fffu16.to_le_bytes());
        e[8..12].copy_from_slice(&offset.to_le_bytes());
        e[12..16].copy_from_slice(&(body.len() as u32).to_le_bytes());
        e[16..18].copy_from_slice(&0xffffu16.to_le_bytes());
        tree.extend_from_slice(&e);
        z(&mut tree, "");
        z(&mut tree, "");
        data.extend_from_slice(body);
        offset += body.len() as u32;
    }
    z(&mut tree, "");
    let mut out = Vec::new();
    out.extend_from_slice(&0x55aa1234u32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&(tree.len() as u32).to_le_bytes());
    out.extend_from_slice(&tree);
    out.extend_from_slice(&data);
    out
}

pub struct Sys<'a> {
    pub name: &'a str,
    pub material: &'a str,
    pub children: &'a [&'a str],
}

/// test/fixtures.js makePCF: DMX "binary 2 format pcf 1".
pub fn make_pcf(systems: &[Sys]) -> Vec<u8> {
    let dict = ["DmeElement", "DmeParticleSystemDefinition", "DmeParticleChild", "particleSystemDefinitions", "material", "children", "child"];
    struct El {
        ty: u16,
        name: String,
        attrs: Vec<(u16, u8, Vec<u8>)>,
    }
    let i32b = |v: i32| v.to_le_bytes().to_vec();
    let mut elements = vec![El { ty: 0, name: "root".into(), attrs: vec![] }];
    let mut index_of: HashMap<&str, i32> = HashMap::new();
    for s in systems {
        index_of.insert(s.name, elements.len() as i32);
        elements.push(El { ty: 1, name: s.name.into(), attrs: vec![] });
    }
    let mut arr = i32b(systems.len() as i32);
    for s in systems {
        arr.extend(i32b(index_of[s.name]));
    }
    elements[0].attrs.push((3, 15, arr));
    for (si, s) in systems.iter().enumerate() {
        let ei = 1 + si;
        let mut m = s.material.as_bytes().to_vec();
        m.push(0);
        elements[ei].attrs.push((4, 5, m));
        let mut kids = Vec::new();
        for c in s.children {
            elements.push(El { ty: 2, name: "child".into(), attrs: vec![(6, 1, i32b(index_of[c]))] });
            kids.push(elements.len() as i32 - 1);
        }
        let mut arr = i32b(kids.len() as i32);
        for k in kids {
            arr.extend(i32b(k));
        }
        elements[ei].attrs.push((5, 15, arr));
    }
    let mut out = b"<!-- dmx encoding binary 2 format pcf 1 -->\n\0".to_vec();
    let z = |o: &mut Vec<u8>, s: &str| {
        o.extend_from_slice(s.as_bytes());
        o.push(0);
    };
    out.extend((dict.len() as u16).to_le_bytes());
    for d in dict {
        z(&mut out, d);
    }
    out.extend(i32b(elements.len() as i32));
    for el in &elements {
        out.extend(el.ty.to_le_bytes());
        z(&mut out, &el.name);
        out.extend([0u8; 16]);
    }
    for el in &elements {
        out.extend(i32b(el.attrs.len() as i32));
        for (name, ty, val) in &el.attrs {
            out.extend(name.to_le_bytes());
            out.push(*ty);
            out.extend(val);
        }
    }
    out
}

// ---------- throw-away folders and map text ----------

/// A fresh folder under the system temp dir, removed when dropped.
pub struct Tmp(pub PathBuf);

impl Tmp {
    pub fn new(name: &str) -> Tmp {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let d = std::env::temp_dir().join(format!("mapscraper-scr-{}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst), name));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn put(base: &Path, rel: &str, data: impl AsRef<[u8]>) -> PathBuf {
    let p = base.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, data.as_ref()).unwrap();
    p
}

pub fn vmt(tex: &str, extra: &str) -> String {
    format!("\"VertexLitGeneric\"\n{{\n\t\"$basetexture\" \"{tex}\"\n{extra}}}\n")
}

pub fn block(name: &str, kvs: &[(&str, &str)], inner: &str) -> String {
    let body: Vec<String> = kvs.iter().map(|(k, v)| format!("\t\"{k}\" \"{v}\"")).collect();
    format!("{name}\n{{\n{}\n{inner}}}\n", body.join("\n"))
}

/// A VMF entity block.
pub fn ent(cls: &str, kvs: &[(&str, &str)]) -> String {
    let body: Vec<String> = kvs.iter().map(|(k, v)| format!("\t\"{k}\" \"{v}\"")).collect();
    format!("entity\n{{\n\t\"classname\" \"{cls}\"\n{}\n}}\n", body.join("\n"))
}

pub fn solid(id: u32, materials: &[&str]) -> String {
    let sides: String = materials.iter().enumerate().map(|(i, m)| format!("\t\tside\n\t\t{{\n\t\t\t\"id\" \"{}\"\n\t\t\t\"material\" \"{m}\"\n\t\t}}\n", i + 1)).collect();
    format!("\tsolid\n\t{{\n\t\t\"id\" \"{id}\"\n{sides}\t}}\n")
}
