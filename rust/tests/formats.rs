//! Ports of the mdl / vpk / pcf tests of test/run.js, test/features.js and test/ux.js, with their fixture builders.

use mapscraper::mdl::{parse_mdl, textures_for_skins, vtx_replacement_materials};
use mapscraper::pcf::{parse_pcf, strings_of};
use mapscraper::vpk::{load_stock_index, read_vpk_dir, read_vpk_file};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

fn w32(b: &mut [u8], at: usize, v: i32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn w16(b: &mut [u8], at: usize, v: i16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}
fn put(b: &mut [u8], at: usize, s: &str) {
    b[at..at + s.len()].copy_from_slice(s.as_bytes());
}

/// test/fixtures.js makeMDL
fn make_mdl(textures: &[&str], cdtextures: &[&str], includes: &[&str], skins: Option<Vec<Vec<i16>>>, meshes: Option<&[i32]>) -> Vec<u8> {
    let mut buf = vec![0u8; 8192];
    put(&mut buf, 0, "IDST");
    w32(&mut buf, 4, 48);
    put(&mut buf, 12, "test.mdl");
    w32(&mut buf, 76, 8192);
    let mut cursor = 408usize;
    let mut str_pos = 4096usize;
    let mut put_str = |buf: &mut Vec<u8>, s: &str| {
        let o = str_pos;
        put(buf, o, s);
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

fn sorted(s: Option<std::collections::BTreeSet<usize>>) -> Vec<usize> {
    s.unwrap().into_iter().collect()
}

#[test]
fn mdl_reads_textures_cdtextures_and_includemodels() {
    let info = parse_mdl(&make_mdl(&["crate", "crate_lid"], &["models/props/", "models/alt/"], &["props/anim.mdl"], None, None)).unwrap();
    assert_eq!(info.textures, ["crate", "crate_lid"]);
    assert_eq!(info.texture_dirs, ["models/props/", "models/alt/"]);
    assert_eq!(info.include_models, ["props/anim.mdl"]);
    assert_eq!((info.version, info.name.as_str()), (48, "test.mdl"));
}

#[test]
fn mdl_rejects_garbage() {
    assert!(parse_mdl(&[0; 10]).is_none());
    assert!(parse_mdl(&[0; 500]).is_none());
    let mut b = make_mdl(&[], &[], &[], Some(vec![vec![]]), None);
    w32(&mut b, 4, 43);
    assert!(parse_mdl(&b).is_none());
    w32(&mut b, 4, 50);
    assert!(parse_mdl(&b).is_none());
}

#[test]
fn mdl_skin_families_to_textures_actually_used() {
    let info = parse_mdl(&make_mdl(&["a", "b", "shared"], &["models/props/"], &[], Some(vec![vec![0, 2], vec![1, 2]]), None)).unwrap();
    assert_eq!(info.skins, [[0, 2], [1, 2]]);
    assert_eq!(sorted(textures_for_skins(&info, Some(&[1]))), [1, 2]);
    assert_eq!(sorted(textures_for_skins(&info, Some(&[0, 7]))), [0, 2]); // out of range falls back to skin 0
    assert!(textures_for_skins(&info, Some(&[-1])).is_none());
    assert!(textures_for_skins(&info, None).is_none());
    assert!(textures_for_skins(&info, Some(&[])).is_none());
}

#[test]
fn mdl_only_the_slots_used_by_meshes_count() {
    let book_skins = vec![vec![0, 1, 2, 3], vec![0, 2, 2, 3], vec![0, 3, 2, 3]];
    let book = parse_mdl(&make_mdl(&["pages", "cover", "cover_red", "cover_blue"], &["models/b/"], &[], Some(book_skins), Some(&[0, 1]))).unwrap();
    assert_eq!(book.mesh_slots.iter().copied().collect::<Vec<_>>(), [0, 1]);
    assert_eq!(sorted(textures_for_skins(&book, Some(&[0]))), [0, 1]);
    assert_eq!(sorted(textures_for_skins(&book, Some(&[2]))), [0, 3]);
    assert_eq!(sorted(textures_for_skins(&book, Some(&[0, 1, 2]))), [0, 1, 2, 3]);
    let bogus = parse_mdl(&make_mdl(&["a", "b"], &[], &[], Some(vec![vec![0, 1]]), Some(&[7]))).unwrap();
    assert!(bogus.mesh_slots.is_empty(), "a slot outside the skin table disables slot pruning");
    assert_eq!(sorted(textures_for_skins(&bogus, Some(&[0]))), [0, 1]);
}

#[test]
fn vtx_replacement_materials_reads_lod_names() {
    let mut vtx = vec![0u8; 200];
    w32(&mut vtx, 20, 1);
    w32(&mut vtx, 24, 40);
    w32(&mut vtx, 40, 1);
    w32(&mut vtx, 44, 8);
    w16(&mut vtx, 48, 0);
    w32(&mut vtx, 50, 20);
    put(&mut vtx, 68, "lod_cover");
    assert_eq!(vtx_replacement_materials(&vtx), ["lod_cover"]);
    assert!(vtx_replacement_materials(&[0; 10]).is_empty());
    // out-of-range read: stops, keeps nothing / what was read, never panics
    let mut bad = vtx.clone();
    w32(&mut bad, 44, -100000);
    assert!(vtx_replacement_materials(&bad).is_empty());
    // the same name twice is reported once, in first-seen order
    let mut dup = vec![0u8; 200];
    w32(&mut dup, 20, 1);
    w32(&mut dup, 24, 40);
    w32(&mut dup, 40, 2);
    w32(&mut dup, 44, 8);
    w32(&mut dup, 50, 42); // entry 0 at 48: name at 48+42 = 90
    w32(&mut dup, 56, 36); // entry 1 at 54: name at 54+36 = 90
    put(&mut dup, 90, "same");
    assert_eq!(vtx_replacement_materials(&dup), ["same"]);
}

#[test]
fn mdl_hostile_offsets_never_panic() {
    // test/ux.js: a negative offset in a model header reads as empty instead of throwing
    for (count_at, index_at) in [(204, 208), (212, 216), (232, 236)] {
        for bad in [-1000, i32::MIN, i32::MAX, 8190, 1 << 30] {
            let mut b = make_mdl(&["a"], &["x/"], &[], None, None);
            w32(&mut b, count_at, 1);
            w32(&mut b, index_at, bad);
            let _ = parse_mdl(&b);
        }
    }
    // every 4-byte field of the header set to hostile values, one at a time
    for at in (8..408).step_by(4) {
        for bad in [-1, i32::MIN, i32::MAX, 4095, 1 << 20] {
            let mut b = make_mdl(&["a", "b"], &["x/"], &["i.mdl"], None, Some(&[0, 1]));
            w32(&mut b, at, bad);
            let _ = parse_mdl(&b);
        }
    }
}

#[test]
fn mdl_keyvalues_and_latin1() {
    let mut b = make_mdl(&["a"], &[], &[], None, None);
    let kv = "break { \"model\" \"gib\" }\u{e9}".replace('\u{e9}', "");
    put(&mut b, 5000, &kv);
    b[5000 + kv.len()] = 0xe9; // latin1 byte decodes to U+00E9, not a UTF-8 error
    w32(&mut b, 312, 5000);
    w32(&mut b, 316, kv.len() as i32 + 1);
    let info = parse_mdl(&b).unwrap();
    assert_eq!(info.keyvalues, format!("{kv}\u{e9}"));
}

/// test/run.js makeVPK: v1 tree whose files live in the _dir itself (1 byte each, offset 0).
fn make_vpk(entries: &[&str]) -> Vec<u8> {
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
fn make_vpk_with_files(files: &[(&str, &[u8])]) -> Vec<u8> {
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

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("mapscraper_formats_{}_{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn vpk_reads_a_v1_directory_tree() {
    let d = tmpdir("v1");
    let file = d.join("t.vpk");
    std::fs::write(&file, make_vpk(&["materials/tools/toolsnodraw.vmt", "models/props_c17/oildrum001.mdl", "sound/x/y.wav"])).unwrap();
    let mut s = HashSet::new();
    read_vpk_dir(&file, &mut s, None).unwrap();
    assert!(s.contains("materials/tools/toolsnodraw.vmt"));
    assert!(s.contains("models/props_c17/oildrum001.mdl"));
    assert_eq!(s.len(), 3);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn vpk_stock_index_reads_scripts_and_particles_from_the_dir_file() {
    let d = tmpdir("stock");
    let pcf = make_pcf(&[Sys { name: "striderbuster_break", material: "particle/x.vmt", children: &[] }]);
    let vpk = make_vpk_with_files(&[
        ("scripts/sounds/hl2_game_sounds_world.txt", b"\"Doors.Move17\"\n{\n}\n"),
        ("particles/stock_fx.pcf", &pcf),
        ("materials/a/Skip.VMT", b"x"),
    ]);
    std::fs::write(d.join("hl2_stock_dir.vpk"), &vpk).unwrap();
    std::fs::write(d.join("other.txt"), b"x").unwrap();
    let idx = load_stock_index(&[d.clone(), d.join("missing")]);
    assert_eq!(idx.files, [d.join("hl2_stock_dir.vpk")]);
    assert!(idx.set.contains("materials/a/skip.vmt"));
    let mut keys: Vec<_> = idx.readable.keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, ["particles/stock_fx.pcf", "scripts/sounds/hl2_game_sounds_world.txt"]);
    let script = read_vpk_file(&idx.readable["scripts/sounds/hl2_game_sounds_world.txt"]).unwrap();
    assert_eq!(script, b"\"Doors.Move17\"\n{\n}\n");
    let p = parse_pcf(&read_vpk_file(&idx.readable["particles/stock_fx.pcf"]).unwrap()).unwrap();
    assert_eq!(p.system_names, ["striderbuster_break"]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn vpk_split_archive_preload_and_hostile_entries() {
    let d = tmpdir("split");
    // one file in pak01_000.vpk with 3 preload bytes, one with a length beyond the archive
    let mut t: Vec<u8> = Vec::new();
    let z = |t: &mut Vec<u8>, s: &str| {
        t.extend_from_slice(s.as_bytes());
        t.push(0);
    };
    z(&mut t, "txt");
    z(&mut t, "scripts");
    for (name, preload, archive, offset, length) in [("a", 3u16, 0u16, 2u32, 4u32), ("b", 0, 0, 0, 1000)] {
        z(&mut t, name);
        let mut e = [0u8; 18];
        e[4..6].copy_from_slice(&preload.to_le_bytes());
        e[6..8].copy_from_slice(&archive.to_le_bytes());
        e[8..12].copy_from_slice(&offset.to_le_bytes());
        e[12..16].copy_from_slice(&length.to_le_bytes());
        e[16..18].copy_from_slice(&0xffffu16.to_le_bytes());
        t.extend_from_slice(&e);
        if preload > 0 {
            t.extend_from_slice(b"PRE");
        }
    }
    for _ in 0..3 {
        z(&mut t, "");
    }
    let mut v = Vec::new();
    v.extend_from_slice(&0x55aa1234u32.to_le_bytes());
    v.extend_from_slice(&1u32.to_le_bytes());
    v.extend_from_slice(&(t.len() as u32).to_le_bytes());
    v.extend_from_slice(&t);
    std::fs::write(d.join("PAK01_DIR.VPK"), &v).unwrap();
    std::fs::write(d.join("PAK01_000.vpk"), b"..DATAxx").unwrap();
    let idx = load_stock_index(&[&d]);
    assert_eq!(idx.readable.len(), 2);
    assert_eq!(read_vpk_file(&idx.readable["scripts/a.txt"]).unwrap(), b"PREDATA");
    assert!(read_vpk_file(&idx.readable["scripts/b.txt"]).is_none());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn vpk_hostile_input_never_panics() {
    let d = tmpdir("hostile");
    let good = make_vpk_with_files(&[("scripts/a.txt", b"hello"), ("particles/b.pcf", b"xy")]);
    for cut in 0..good.len() {
        let f = d.join("c_dir.vpk");
        std::fs::write(&f, &good[..cut]).unwrap();
        let _ = read_vpk_dir(&f, &mut HashSet::new(), Some(&mut HashMap::new()));
    }
    for at in 4..40.min(good.len()) {
        for bad in [0xffu8, 0x7f, 0] {
            let mut b = good.clone();
            b[at] = bad;
            let f = d.join("m_dir.vpk");
            std::fs::write(&f, &b).unwrap();
            let _ = read_vpk_dir(&f, &mut HashSet::new(), Some(&mut HashMap::new()));
        }
    }
    // v2 header shorter than 28 bytes
    let mut v2 = good[..20].to_vec();
    v2[4] = 2;
    let f = d.join("s_dir.vpk");
    std::fs::write(&f, &v2).unwrap();
    let mut s = HashSet::new();
    read_vpk_dir(&f, &mut s, None).unwrap();
    assert!(s.is_empty());
    // not a vpk
    std::fs::write(&f, b"hello world, not a vpk").unwrap();
    read_vpk_dir(&f, &mut s, None).unwrap();
    assert!(s.is_empty());
    let _ = std::fs::remove_dir_all(&d);
}

struct Sys<'a> {
    name: &'a str,
    material: &'a str,
    children: &'a [&'a str],
}

/// test/fixtures.js makePCF: DMX "binary 2 format pcf 1".
fn make_pcf(systems: &[Sys]) -> Vec<u8> {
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

fn fx() -> Vec<u8> {
    make_pcf(&[
        Sys { name: "portal_main", material: "particle/used_a.vmt", children: &["portal_child"] },
        Sys { name: "portal_child", material: "particle\\used_b.vmt", children: &[] },
        Sys { name: "unrelated_fx", material: "particle/never_used.vmt", children: &[] },
    ])
}

#[test]
fn pcf_follows_only_the_systems_used_and_their_children() {
    let p = parse_pcf(&fx()).unwrap();
    assert_eq!(p.version, 2);
    assert_eq!(p.system_names, ["portal_main", "portal_child", "unrelated_fx"]);
    // the child element itself holds no string; its system comes through the ref
    assert_eq!(strings_of(&p, &["portal_main"]), ["particle/used_a.vmt", "particle\\used_b.vmt"]);
    assert_eq!(strings_of(&p, &["PORTAL_CHILD", "ghost_fx"]), ["particle\\used_b.vmt"]);
    assert!(strings_of(&p, &["ghost_fx"]).is_empty());
    assert_eq!(strings_of(&p, &["portal_main", "portal_main"]).len(), 2, "a system is visited once");
}

#[test]
fn pcf_is_none_unless_read_cleanly_to_the_last_byte() {
    let good = fx();
    assert!(parse_pcf(&good).is_some());
    let mut extra = good.clone();
    extra.push(0);
    assert!(parse_pcf(&extra).is_none(), "trailing byte");
    for cut in 0..good.len() {
        assert!(parse_pcf(&good[..cut]).is_none(), "cut at {cut}");
    }
    // the old fixture of test/run.js is not a DMX file: text scan fallback
    assert!(parse_pcf(b"pcf\0my_effect\0particle/custom_fx.vmt\0").is_none());
    assert!(parse_pcf(b"").is_none());
    for h in ["<!-- dmx encoding binary 1 format pcf 1 -->", "<!-- dmx encoding binary 6 format pcf 1 -->", "<!-- dmx encoding binary 99999999999999999999 format pcf 1 -->", "<!-- dmx encoding binary 2 format dmx 1 -->"] {
        let mut b = h.as_bytes().to_vec();
        b.extend(b"\n\0\0\0\0\0\0\0\0");
        assert!(parse_pcf(&b).is_none(), "{h}");
    }
}

#[test]
fn pcf_header_match_is_unanchored_and_first_line_only() {
    let good = fx();
    let nl = good.iter().position(|&c| c == b'\n').unwrap();
    let mut b = b"xx dmx encoding binary 2 format pcf yy".to_vec();
    b.extend(&good[nl..]);
    assert!(parse_pcf(&b).is_some());
    let mut long = vec![b'x'; 201];
    long.extend(&good[nl..]);
    assert!(parse_pcf(&long).is_none(), "newline after 200 bytes");
}

#[test]
fn pcf_hostile_bytes_never_panic() {
    let good = fx();
    for at in 45..good.len() {
        for bad in [0xffu8, 0x7f, 0x00, 0x80] {
            let mut b = good.clone();
            b[at] = bad;
            let _ = parse_pcf(&b);
        }
    }
}

#[test]
fn pcf_v5_and_v4_string_table_indices() {
    // v5: 32-bit dictionary indices and count, element names through the dictionary
    let mut b = b"<!-- dmx encoding binary 5 format pcf 1 -->\n\0".to_vec();
    b.extend(2i32.to_le_bytes()); // dict count
    b.extend(b"DmeParticleSystemDefinition\0Big_FX\0");
    b.extend(1i32.to_le_bytes()); // element count
    b.extend(0i32.to_le_bytes()); // type
    b.extend(1i32.to_le_bytes()); // name
    b.extend([0u8; 16]);
    b.extend(1i32.to_le_bytes()); // attribute count
    b.extend(1i32.to_le_bytes()); // attr name
    b.push(5);
    b.extend(0i32.to_le_bytes()); // string value -> dict[0]
    let p = parse_pcf(&b).unwrap();
    assert_eq!(p.version, 5);
    assert_eq!(p.system_names, ["big_fx"]);
    assert_eq!(strings_of(&p, &["Big_FX"]), ["DmeParticleSystemDefinition"]);
    b.truncate(b.len() - 4);
    b.extend(2i32.to_le_bytes()); // dict index out of range
    assert!(parse_pcf(&b).is_none());
}

#[test]
fn pcf_duplicate_system_names_keep_first_position_last_index() {
    let p = parse_pcf(&make_pcf(&[
        Sys { name: "Dup", material: "a.vmt", children: &[] },
        Sys { name: "other", material: "b.vmt", children: &[] },
        Sys { name: "dup", material: "c.vmt", children: &[] },
    ]))
    .unwrap();
    assert_eq!(p.system_names, ["dup", "other"]);
    assert_eq!(strings_of(&p, &["dup"]), ["c.vmt"]);
}
