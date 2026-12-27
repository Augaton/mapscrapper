//! Tests of lzma.rs, bsp.rs and gma.rs (ports of the matching tests of test/features.js and test/ux.js).

#[path = "common/bsp_fixtures.rs"]
mod fx;

use fx::*;
use mapscraper::bsp::{pack_files, Bsp, PackFile, Pak, LUMP_GAME};
use mapscraper::bsp_compress::compress_bsp;
use mapscraper::crc32::crc32;
use mapscraper::gma::{parse_header, read_gma, GmaError, WorkshopIndex};
use mapscraper::lzma::{decompress_alone, decompress_raw, LzmaDecoder};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

fn tmp(name: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!("mapscraper-test-{}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst), name));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn put(base: &Path, rel: &str, data: &[u8]) -> PathBuf {
    let p = base.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, data).unwrap();
    p
}

fn s(b: &str) -> Vec<u8> {
    b.as_bytes().to_vec()
}

// ---------- lzma ----------

#[test]
fn lzma_decodes_an_xz_made_stream_with_unknown_size_and_end_marker() {
    assert_eq!(decompress_alone(&lzma_vector()).unwrap(), vector_gma());
}

#[test]
fn lzma_known_size_stops_at_the_size_and_truncated_input_is_an_error() {
    let mut v = lzma_vector();
    let want = vector_gma();
    v[5..13].copy_from_slice(&(want.len() as u64).to_le_bytes());
    assert_eq!(decompress_alone(&v).unwrap(), want);
    v[5..13].copy_from_slice(&100u64.to_le_bytes());
    assert_eq!(decompress_alone(&v).unwrap(), want[..100]);
    let cut = &lzma_vector()[..60];
    assert_eq!(decompress_alone(cut).unwrap_err().to_string(), "LZMA: unexpected end of input");
    assert!(decompress_alone(&[]).is_err());
    assert_eq!(decompress_alone(&[0x5d, 0, 0, 0, 1, 255, 255, 255, 255, 255, 255, 255, 255, 1, 0, 0, 0, 0]).unwrap_err().to_string(), "LZMA: corrupted stream start");
}

#[test]
fn lzma_raw_matches_the_alone_form() {
    let v = lzma_vector();
    let want = vector_gma();
    assert_eq!(decompress_raw(&v[..5], want.len() as u64, &v, 13).unwrap(), want);
}

#[test]
fn hostile_lzma_headers_are_refused_instead_of_exhausting_memory() {
    let mut hdr = [0u8; 32];
    hdr[0] = 0x5d;
    hdr[1..5].copy_from_slice(&0xffff_fff0u32.to_le_bytes());
    assert_eq!(decompress_alone(&hdr).unwrap_err().to_string(), "LZMA: dictionary too large");
    // LZMA squeezes zeros ~7000:1: the size is never trusted
    let e = decompress_raw(&[0x5d, 0, 0, 0, 1], 0xffff_ffff, &[0u8; 32], 0).unwrap_err();
    assert!(e.to_string().contains("too large"), "{e}");
    assert_eq!(decompress_raw(&[0xff, 0, 0, 0, 1], 10, &[0u8; 32], 0).unwrap_err().to_string(), "LZMA: bad properties");
}

#[test]
fn lzma_ring_window_over_a_file_matches_the_flat_decode() {
    let dir = tmp("ring");
    let f = put(&dir, "a.bin", &lzma_vector());
    let mut dec = LzmaDecoder::alone_file(std::fs::File::open(&f).unwrap()).unwrap();
    let want = vector_gma();
    let mut got = Vec::new();
    dec.read_range(0, want.len() as u64, &mut |c| {
        got.extend_from_slice(c);
        Ok(())
    })
    .unwrap();
    assert_eq!(got, want);
    // a window only moves forward, but this one still holds everything
    assert_eq!(dec.get_range(10, 20).unwrap(), want[10..30]);
    assert!(dec.get_range(0, want.len() + 1).is_err());
}

// ---------- gma ----------

fn vmt(tex: &str) -> Vec<u8> {
    s(&format!("\"VertexLitGeneric\"\n{{\n\t\"$basetexture\" \"{tex}\"\n}}\n"))
}

#[test]
fn gma_header_and_file_table_of_raw_and_compressed_addons() {
    let raw = make_gma("Raw Addon", &vec![("materials/ws/raw.vmt", vmt("ws/raw")), ("materials/ws/raw.vtf", s("RAW-VTF-DATA"))], 1700000000);
    let h = parse_header(&raw).unwrap();
    assert_eq!(h.name, "Raw Addon");
    assert_eq!(h.author, "Author Name");
    assert_eq!(h.type_, "model");
    assert_eq!(h.tags, serde_json::json!(["fun"]));
    assert_eq!(h.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["materials/ws/raw.vmt", "materials/ws/raw.vtf"]);
    let f = &h.files[1];
    let at = h.data_offset + f.offset as usize;
    assert_eq!(&raw[at..at + f.size as usize], b"RAW-VTF-DATA");

    let dir = tmp("gma");
    let c = read_gma(&put(&dir, "123_legacy.bin", &lzma_vector())).unwrap();
    assert!(c.compressed);
    assert_eq!(c.name, "Compressed Addon");
    assert_eq!(c.files.len(), 3);
    let r = read_gma(&put(&dir, "raw.gma", &raw)).unwrap();
    assert!(!r.compressed);
    assert_eq!(r.files, h.files);
}

#[test]
fn gma_header_needs_more_data_or_is_not_a_gma() {
    let g = vector_gma();
    assert_eq!(parse_header(&g[..10]).unwrap_err(), GmaError::NeedMore);
    assert_eq!(parse_header(&g[..60]).unwrap_err(), GmaError::NeedMore);
    assert_eq!(parse_header(b"XXXXXXXXXXXXXXXXXXXXXXXXXXXX").unwrap_err(), GmaError::Other("not a GMA".to_string()));
    let dir = tmp("gmabad");
    assert_eq!(read_gma(&put(&dir, "t.gma", &g[..60])).unwrap_err(), "truncated GMA (or file table larger than the LZMA window)");
    let lz = lzma_vector();
    assert!(read_gma(&put(&dir, "t.bin", &lz[..40])).is_err());
}

#[test]
fn gma_text_fields_are_tidied() {
    // control characters are dropped, 120 UTF-16 units kept, a description that is not JSON is plain text
    let mut b = Vec::new();
    b.extend_from_slice(b"GMAD");
    b.push(3);
    b.extend_from_slice(&[0u8; 16]);
    b.push(0);
    b.extend_from_slice("N\u{1b}[31m\u{7f}ame\0not json\0Au\u{9b}thor\0".as_bytes());
    b.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 0]);
    let h = parse_header(&b).unwrap();
    assert_eq!((h.name.as_str(), h.author.as_str(), h.type_.as_str()), ("N[31mame", "Author", ""));
    assert_eq!(h.tags, serde_json::json!([]));
    let long = "a".repeat(119) + "\u{1F600}x"; // the emoji straddles unit 120
    let mut b2 = b[..22].to_vec();
    b2.extend_from_slice(format!("{long}\0{{\"type\":5,\"tags\":\"x\"}}\0A\0").as_bytes());
    b2.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 0]);
    let h2 = parse_header(&b2).unwrap();
    assert_eq!(h2.name, "a".repeat(119) + "\u{FFFD}");
    assert_eq!((h2.type_.as_str(), h2.tags), ("5", serde_json::json!("x")));
}

#[test]
fn workshop_index_providers_cache_reuse_and_extraction() {
    let root = tmp("ws");
    let game = root.join("steamapps/common/GarrysMod/garrysmod");
    let content = root.join("steamapps/workshop/content/4000");
    let cache = root.join("cache");
    let raw = make_gma("Raw Addon", &vec![("materials/ws/raw.vmt", vmt("ws/raw")), ("materials/ws/raw.vtf", s("RAW-VTF-DATA"))], 1700000000);
    let own = make_gma("My Content Pack", &vec![("materials/brick/wall.vtf", s("same path, other bytes"))], 1700000000);
    put(&content, "111/raw.gma", &raw);
    put(&content, "222/123_legacy.bin", &lzma_vector());
    put(&content, "333/pack.gma", &own);
    put(&game, "materials/.keep", b"");

    let mut ix = WorkshopIndex::new(&game, Some(cache.clone()));
    ix.build();
    assert_eq!(ix.addons.len(), 3);
    let ids = |rel: &str| ix.providers(rel).iter().map(|a| a.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids("materials/ws/raw.vtf"), ["111"]);
    assert_eq!(ids("materials/ws/packed_n.vtf"), ["222"]);
    assert!(ix.providers("materials/nope.vtf").is_empty());
    assert_eq!(ix.copies("materials/ws/raw.vtf")[0].size, 12);
    let a = ix.extract("materials/ws/raw.vtf").unwrap();
    assert_eq!(std::fs::read(&a.path).unwrap(), b"RAW-VTF-DATA");
    assert_eq!(ix.addons[a.addon].id, "111");
    // out-of-order extraction from the LZMA stream (the second request forces a decoder restart)
    let n = ix.extract("materials/ws/packed_n.vtf").unwrap();
    let v = ix.extract("materials/ws/packed.vmt").unwrap();
    let g = vector_gma();
    let h = parse_header(&g).unwrap();
    let body = |i: usize| g[h.data_offset + h.files[i].offset as usize..][..h.files[i].size as usize].to_vec();
    assert_eq!(std::fs::read(&n.path).unwrap(), body(2));
    assert_eq!(std::fs::read(&v.path).unwrap(), body(0));
    assert_eq!(crc32(&std::fs::read(&v.path).unwrap()), h.files[0].crc);
    // an extracted copy is reused, hostile names are refused
    assert_eq!(ix.extract("materials/ws/raw.vtf").unwrap().path, a.path);
    assert!(ix.extract("../x").is_none());
    assert!(ix.errors.is_empty(), "{:?}", ix.errors);
    ix.close();
    let mut again = WorkshopIndex::new(&game, Some(cache)); // served from the json cache
    again.build();
    assert_eq!(again.by_path.len(), ix.by_path.len());
    assert_eq!(again.addons.iter().map(|a| a.file.clone()).collect::<Vec<_>>(), ix.addons.iter().map(|a| a.file.clone()).collect::<Vec<_>>());
    assert_eq!(again.addons[1].files, ix.addons[1].files);
}

#[test]
fn workshop_index_records_unreadable_addons() {
    let root = tmp("wsbad");
    let game = root.join("a/b/c/garrysmod");
    put(&root.join("a/workshop/content/4000"), "5/x.gma", b"GMAD short");
    put(&game, "addons/local_1234567.gma", &make_gma("L", &vec![("lua/a.lua", s("x"))], 1));
    let mut ix = WorkshopIndex::new(&game, Some(root.join("cache")));
    ix.build();
    assert_eq!(ix.addons.len(), 2);
    assert_eq!(ix.errors.len(), 1);
    assert!(ix.errors[0].ends_with("x.gma: not a GMA") || ix.errors[0].contains("x.gma:"), "{:?}", ix.errors);
    assert_eq!(ix.addons.iter().find(|a| a.name == "L").unwrap().id, "1234567");
}

// ---------- bsp ----------

fn sample_bsp() -> Vec<u8> {
    make_bsp(&BspSpec {
        entities: vec![
            vec![("classname", "worldspawn"), ("skyname", "sky_x")],
            vec![("classname", "prop_dynamic"), ("targetname", "door1"), ("model", "models/props/dyn.mdl"), ("skin", "0")],
            vec![("classname", "logic_relay"), ("OnTrigger", "door1,Skin,1,0,-1")],
            vec![("classname", "infodecal"), ("texture", "ws/raw")],
            vec![("classname", "infodecal"), ("texture", "ws/packed")],
            vec![("classname", "env_soundscape"), ("soundscape", "t2.room")],
        ],
        texdata: vec!["BRICK/WALL", "maps/test2/brick/wall_10_20_30"],
        static_props: vec![("models/props/multi.mdl", 1), ("models/props/multi.mdl", 1)],
        pak: vec![
            ("materials/maps/test2/brick/wall_10_20_30.vmt", s("\"patch\"\n{\n\t\"include\" \"materials/BRICK/WALL.vmt\"\n}\n")),
            ("materials/maps/test2/c10_20_30.vtf", s("CUBEMAP")),
        ],
        pak_last: true,
    })
}

#[test]
fn bsp_entities_texdata_static_prop_skins_and_pakfile() {
    let dir = tmp("bsp");
    let f = put(&dir, "maps/test2.bsp", &sample_bsp());
    let b = Bsp::open(&f).unwrap();
    assert_eq!(b.version, 20);
    let ents = b.entities().unwrap();
    assert_eq!(ents.len(), 6);
    assert_eq!(ents[2], [("classname".to_string(), "logic_relay".to_string()), ("ontrigger".to_string(), "door1,Skin,1,0,-1".to_string())]);
    assert_eq!(b.texdata_strings().unwrap(), ["BRICK/WALL", "maps/test2/brick/wall_10_20_30"]);
    assert_eq!(b.static_props().unwrap(), [("models/props/multi.mdl".to_string(), vec![1])]);
    let pak = b.pak().unwrap();
    assert_eq!(pak.size(), 2);
    assert_eq!(pak.read("materials/maps/test2/c10_20_30.vtf").unwrap(), b"CUBEMAP");
    assert_eq!(pak.names().collect::<Vec<_>>(), ["materials/maps/test2/brick/wall_10_20_30.vmt", "materials/maps/test2/c10_20_30.vtf"]);
    assert!(!b.is_compressed().unwrap());
    assert!(b.read_lump(99).unwrap().is_empty());
    assert!(b.entity_text().unwrap().starts_with("{\n\"classname\" \"worldspawn\""));
}

#[test]
fn bsp_rejects_other_files() {
    let dir = tmp("bspbad");
    let e = Bsp::open(&put(&dir, "x.bsp", b"VBSP short")).err().unwrap();
    assert!(e.starts_with("Not a Source BSP: "), "{e}");
    assert!(Bsp::open(&dir.join("missing.bsp")).is_err());
}

#[test]
fn bsp_lumps_with_valve_lzma_wrapper_are_unwrapped() {
    // 'LZMA' + actualSize + lzmaSize + props, then the raw stream (the .lzma vector minus its 13-byte header)
    let v = lzma_vector();
    let want = vector_gma();
    let mut w = b"LZMA".to_vec();
    w.extend_from_slice(&(want.len() as u32).to_le_bytes());
    w.extend_from_slice(&((v.len() - 13) as u32).to_le_bytes());
    w.extend_from_slice(&v[..5]);
    w.extend_from_slice(&v[13..]);
    assert_eq!(Bsp::unwrap(w).unwrap(), want);
    assert_eq!(Bsp::unwrap(b"plain".to_vec()).unwrap(), b"plain");
    assert_eq!(Bsp::unwrap(b"LZMA short".to_vec()).unwrap(), b"LZMA short");
}

#[test]
fn bsp_native_pakfile_writer_adds_and_replaces_entries_pak_last_or_not() {
    for pak_last in [true, false] {
        let dir = tmp("pack");
        let src = put(
            &dir,
            "src.bsp",
            &make_bsp(&BspSpec {
                entities: vec![vec![("classname", "worldspawn")]],
                texdata: vec!["A/B"],
                static_props: vec![("models/a.mdl", 2)],
                pak: vec![("materials/keep.vmt", s("KEEP")), ("scripts/old.txt", s("OLD"))],
                pak_last,
            }),
        );
        let add = put(&dir, "new.txt", b"NEW CONTENT");
        let repl = put(&dir, "old.txt", b"REPLACED");
        let dest = dir.join("out.bsp");
        let r = pack_files(&src, &dest, &[PackFile { rel: "maps/x_particles.txt".into(), abs: add }, PackFile { rel: "scripts/old.txt".into(), abs: repl }], &[]).unwrap();
        assert_eq!(r, (1, 1));
        let b = Bsp::open(&dest).unwrap();
        let pak = b.pak().unwrap();
        assert_eq!(pak.size(), 3);
        assert_eq!(pak.read("materials/keep.vmt").unwrap(), b"KEEP");
        assert_eq!(pak.read("scripts/old.txt").unwrap(), b"REPLACED");
        assert_eq!(pak.read("maps/x_particles.txt").unwrap(), b"NEW CONTENT");
        assert_eq!(b.texdata_strings().unwrap(), ["A/B"]); // other lumps untouched
        assert_eq!(b.static_props().unwrap(), [("models/a.mdl".to_string(), vec![2])]);
        assert_eq!(b.entities().unwrap().len(), 1);
    }
}

/// A BSP with something to gain everywhere, and two lumps (HDR lighting, LDR lighting) that share their data.
fn compressible_bsp(pak_last: bool) -> Vec<u8> {
    let mut b = make_bsp(&BspSpec {
        entities: (0..200).map(|_| vec![("classname", "prop_dynamic"), ("model", "models/props/dyn.mdl")]).collect(),
        texdata: vec!["BRICK/WALL"; 100],
        static_props: vec![("models/props/multi.mdl", 1), ("models/props/multi.mdl", 3)],
        pak: vec![
            ("materials/maps/m/cubemap.vtf", vec![7; 5000]),
            ("sound/amb/adpcm.wav", vec![0; 5000]),
            ("materials/tiny.vmt", s("x")),
        ],
        pak_last,
    });
    let entity_lump: [u8; 8] = b[8..16].try_into().unwrap();
    for (lump, version) in [(8, 1u8), (53, 1)] {
        b[8 + lump * 16..16 + lump * 16].copy_from_slice(&entity_lump);
        b[16 + lump * 16] = version;
    }
    b[1032..1036].copy_from_slice(&77u32.to_le_bytes()); // map revision
    b
}

#[test]
fn packing_leaves_no_dead_space_when_the_pakfile_is_not_the_last_lump() {
    for (len, pak_last) in [(5000, false), (5001, false), (5002, false), (5003, false), (5001, true)] {
        let dir = tmp("deadspace");
        let bytes = make_bsp(&BspSpec {
            entities: vec![vec![("classname", "worldspawn")]],
            texdata: vec!["A/B"],
            static_props: vec![("models/a.mdl", 2)],
            pak: vec![("materials/keep.vtf", vec![9; len])],
            pak_last,
        });
        let (src, dest) = (put(&dir, "src.bsp", &bytes), dir.join("out.bsp"));
        pack_files(&src, &dest, &[], &[("materials/keep.vtf".into(), "materials/twin.vtf".into())]).unwrap();
        let added = std::fs::metadata(&dest).unwrap().len() as usize - bytes.len();
        assert!((len..len + 200).contains(&added), "{added} bytes more for a copy of {len}");
        let (a, b) = (Bsp::open(&src).unwrap(), Bsp::open(&dest).unwrap());
        for i in (0..64).filter(|&i| i != LUMP_GAME && i != 40) {
            assert_eq!(a.read_lump(i).unwrap(), b.read_lump(i).unwrap(), "lump {i}");
            assert_eq!(b.lumps[i].ofs % 4, 0);
        }
        assert_eq!(b.static_props().unwrap(), [("models/a.mdl".to_string(), vec![2])]); // its offset in the file is absolute
        assert_eq!(b.pak().unwrap().read("materials/twin.vtf").unwrap(), vec![9; len]);
    }

    // a lump that shares bytes with the pakfile: nothing moves
    let mut bytes = make_bsp(&BspSpec { texdata: vec!["A/B"], pak: vec![("materials/keep.vtf", vec![9; 5000])], pak_last: false, ..Default::default() });
    let pak: [u8; 4] = bytes[8 + 40 * 16..12 + 40 * 16].try_into().unwrap();
    bytes[8 + 20 * 16..12 + 20 * 16].copy_from_slice(&(u32::from_le_bytes(pak) + 60).to_le_bytes());
    bytes[12 + 20 * 16..16 + 20 * 16].copy_from_slice(&100u32.to_le_bytes());
    let dir = tmp("shared");
    let (src, dest) = (put(&dir, "src.bsp", &bytes), dir.join("out.bsp"));
    pack_files(&src, &dest, &[], &[]).unwrap();
    let out = Bsp::open(&dest).unwrap();
    assert_eq!((out.read_lump(20).unwrap(), out.texdata_strings().unwrap()), (vec![9; 100], vec!["A/B".to_string()]));
    assert_eq!(&std::fs::read(&dest).unwrap()[1036..bytes.len()], &bytes[1036..]);
}

#[test]
fn compressed_bsp_holds_the_same_map_in_the_layout_of_valve() {
    for pak_last in [true, false] {
        let dir = tmp("compress");
        let src = put(&dir, "src.bsp", &compressible_bsp(pak_last));
        let dest = dir.join("out.bsp");
        let seen = AtomicUsize::new(0);
        let (before, after) = compress_bsp(&src, &dest, 2, &|done, total| {
            assert!(done <= total);
            seen.fetch_max(done as usize, Ordering::SeqCst);
        })
        .unwrap();
        assert!(after < before / 3, "{before} -> {after}"); // the 5000 bytes of the sound stay
        assert_eq!(std::fs::metadata(&dest).unwrap().len(), after);
        assert!(seen.load(Ordering::SeqCst) > 10_000);

        let (a, b) = (Bsp::open(&src).unwrap(), Bsp::open(&dest).unwrap());
        assert!(b.is_compressed().unwrap());
        for i in (0..64).filter(|&i| i != LUMP_GAME && i != 40) {
            assert_eq!(a.read_lump(i).unwrap(), b.read_lump(i).unwrap(), "lump {i}");
            assert_eq!(a.lumps[i].version, b.lumps[i].version);
            assert_eq!(b.lumps[i].uncompressed as i32, if a.lumps[i].len > 0 { a.lumps[i].len } else { 0 });
            assert_eq!(b.lumps[i].ofs % 4, 0);
        }
        assert_eq!((b.lumps[8].ofs, b.lumps[8].len), (b.lumps[53].ofs, b.lumps[53].len)); // still shared
        assert_eq!(b.read(1032, 4).unwrap(), 77u32.to_le_bytes());

        // game lump: real size kept, flag set, and an empty entry whose offset ends the last one
        assert_eq!(b.static_props().unwrap(), [("models/props/multi.mdl".to_string(), vec![1, 3])]);
        let g = b.read(b.lumps[LUMP_GAME].ofs as i64, 36).unwrap();
        let word = |at: usize| i32::from_le_bytes(g[at..at + 4].try_into().unwrap());
        assert_eq!((word(0), &g[4..8], g[8], &g[20..28], word(32)), (2, &b"prps"[..], 1, &[0u8; 8][..], 0));
        assert_eq!(word(28), b.lumps[LUMP_GAME].ofs + b.lumps[LUMP_GAME].len);
        assert!(word(16) > word(28) - word(12)); // filelen is the real size
        assert_eq!(b.lumps[LUMP_GAME].uncompressed, 0);

        // pakfile: LZMA entries, except the sound and what does not shrink
        let raw = b.read(b.lumps[40].ofs as i64, b.lumps[40].len as i64).unwrap();
        assert_eq!((raw[8], b.lumps[40].ofs % 2048, b.lumps[40].uncompressed), (14, 0, 0));
        assert!(raw.windows(5000).any(|w| w == [0; 5000]));
        let pak = b.pak().unwrap();
        for n in a.pak().unwrap().names() {
            assert_eq!(pak.read(n), a.pak().unwrap().read(n), "{n}");
        }
        assert_eq!((pak.size(), pak.damaged().len()), (3, 0));

        // a compressed map can be packed again, and compressing it again changes nothing
        let add = put(&dir, "new.txt", b"NEW CONTENT");
        pack_files(&dest, &dir.join("packed.bsp"), &[PackFile { rel: "scripts/new.txt".into(), abs: add }], &[("materials/maps/m/cubemap.vtf".into(), "materials/maps/n/cubemap.vtf".into())]).unwrap();
        let p = Bsp::open(&dir.join("packed.bsp")).unwrap();
        let pak = p.pak().unwrap();
        for n in ["materials/maps/m/cubemap.vtf", "materials/maps/n/cubemap.vtf"] {
            assert_eq!(pak.read(n).unwrap(), [7; 5000]); // the second name holds the compressed entry as it is
        }
        assert_eq!(pak.size(), 5);
        assert_eq!(pack_files(&dest, &dir.join("no.bsp"), &[], &[("no/such.vtf".into(), "x.vtf".into())]).unwrap_err(), "pakfile: no entry no/such.vtf");
        assert_eq!(p.static_props().unwrap(), b.static_props().unwrap());
        let stamp = std::fs::read(&dest).unwrap();
        assert_eq!(compress_bsp(&dest, &dest, 1, &|_, _| {}).unwrap(), (after, after));
        assert_eq!(std::fs::read(&dest).unwrap(), stamp);
    }
}

#[test]
fn a_damaged_bsp_is_refused_by_the_compression_and_left_as_it_was() {
    let good = compressible_bsp(true);
    let at = |lump: usize| u32::from_le_bytes(good[8 + lump * 16..12 + lump * 16].try_into().unwrap()) as usize;
    let (game, pak) = (at(LUMP_GAME), at(40));
    for (name, offset, value, error) in [
        ("lump past the end", 12 + 43 * 16, 0x7fff_ffffu32, "lump 43 outside the file"),
        ("negative lump", 8 + 43 * 16, 0xffff_ff00, "lump 43 outside the file"),
        ("game lump count", game, 5000, "damaged game lump"),
        ("negative game lump count", game, 0xffff_ffff, "damaged game lump"),
        ("game entry past the end", game + 12, 0x7fff_0000, "game lump entry outside the file"),
        ("compressed game entry without an end", game + 8, 1, "damaged game lump"),
        ("local header", pak, 0, "pakfile: bad local header for materials/maps/m/cubemap.vtf"),
    ] {
        let mut b = good.clone();
        b[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        let f = put(&tmp("compressbad"), "x.bsp", &b);
        assert_eq!(compress_bsp(&f, &f, 1, &|_, _| {}).unwrap_err(), error, "{name}");
        assert_eq!(std::fs::read(&f).unwrap(), b, "{name}");
    }
}

#[test]
fn bsp_pack_files_refuses_corrupted_pakfiles() {
    let dir = tmp("packbad");
    let mut bsp = sample_bsp();
    let at = bsp.windows(4).position(|w| w == [0x50, 0x4b, 0x01, 0x02]).unwrap();
    bsp[at] = 0; // central directory signature
    let src = put(&dir, "bad.bsp", &bsp);
    let e = pack_files(&src, &dir.join("o.bsp"), &[], &[]).unwrap_err();
    assert_eq!(e, "pakfile: corrupted central directory");
    let mut bsp = sample_bsp();
    let at = bsp.windows(4).position(|w| w == [0x50, 0x4b, 0x01, 0x02]).unwrap();
    bsp[at + 8] = 8; // data descriptor flag
    let src = put(&dir, "bad2.bsp", &bsp);
    assert_eq!(pack_files(&src, &dir.join("o.bsp"), &[], &[]).unwrap_err(), "pakfile: data descriptors are not supported");
}

// ---------- pak ----------

fn deflate(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

/// A one-entry pakfile whose directory announces this method and size.
fn entry(data: Vec<u8>, method: u16, usize: u32) -> Pak {
    let mut z = make_zip(&vec![("a/b.txt", data)]);
    z[8..10].copy_from_slice(&method.to_le_bytes());
    let c = z.windows(4).position(|w| w == [0x50, 0x4b, 0x01, 0x02]).unwrap();
    z[c + 10..c + 12].copy_from_slice(&method.to_le_bytes());
    z[c + 24..c + 28].copy_from_slice(&usize.to_le_bytes());
    Pak::new(z)
}

#[test]
fn a_damaged_or_lying_pakfile_entry_is_reported_and_skipped_never_fatal_nor_memory_hungry() {
    let text = "hello pakfile ".repeat(50).into_bytes();
    assert_eq!(entry(deflate(&text), 8, text.len() as u32).read("a/b.txt").unwrap(), text, "an honest deflate entry still reads");
    let cases = [
        ("stream longer than declared", entry(deflate(&vec![0u8; 4 << 20]), 8, 1000)),
        ("4 GiB declared", entry(deflate(&text), 8, 0xffff_ffff)),
        ("not a deflate stream", entry(s("not deflate at all"), 8, 18)),
        ("truncated deflate stream", entry(deflate(&text)[..20].to_vec(), 8, text.len() as u32)),
        ("unknown method", entry(text.clone(), 99, text.len() as u32)),
        ("lzma too short", entry(vec![1, 2], 14, 10)),
    ];
    for (label, pak) in cases {
        assert!(pak.read("a/b.txt").is_none(), "{label}");
        assert_eq!(pak.damaged(), ["a/b.txt"], "{label}");
        assert!(pak.read("a/b.txt").is_none());
        assert_eq!(pak.damaged().len(), 1, "reported once: {label}");
    }
    assert!(entry(text.clone(), 0, 3).read("nope").is_none());
    // zip-lzma: version(2) propsSize(2) props(5) stream
    let v = lzma_vector();
    let want = vector_gma();
    let mut z = vec![9, 20, 5, 0];
    z.extend_from_slice(&v[..5]);
    z.extend_from_slice(&v[13..]);
    assert_eq!(entry(z, 14, want.len() as u32).read("a/b.txt").unwrap(), want);
}

#[test]
fn pak_directory_keeps_the_first_position_and_the_last_entry_of_a_repeated_name() {
    let z = make_zip(&vec![("A/One.txt", s("1")), ("b\\two.txt", s("2")), ("a/one.txt", s("3"))]);
    let pak = Pak::new(z);
    assert_eq!(pak.size(), 2);
    assert_eq!(pak.names().collect::<Vec<_>>(), ["a/one.txt", "b/two.txt"]);
    assert_eq!(pak.read("a/one.txt").unwrap(), b"3");
    assert!(pak.has("b/two.txt"));
    assert_eq!(Pak::new(Vec::new()).size(), 0);
    assert_eq!(Pak::new(vec![1; 21]).size(), 0);
}

#[test]
fn static_props_without_a_known_layout_keep_every_skin() {
    // prop structs of 20 bytes are not a layout we know: every model gets the "unknown" skin -1
    let mut bsp = sample_bsp();
    // shrink the declared prop count to 0 would be "known"; instead corrupt the count so the stride is odd
    let at = bsp.windows(21).position(|w| w == b"models/props/multi.md").unwrap() - 4;
    let count_at = at + 4 + 128 + 4;
    bsp[count_at] = 5; // 5 props announced, 2 present
    let dir = tmp("sprp");
    let b = Bsp::open(&put(&dir, "x.bsp", &bsp)).unwrap();
    assert_eq!(b.static_props().unwrap(), [("models/props/multi.mdl".to_string(), vec![-1])]);
}

#[test]
fn entity_pairs_split_on_js_whitespace_only() {
    use mapscraper::bsp::parse_entities;
    // JS \s on latin1 text: NBSP separates key and value, U+0085 does not
    assert_eq!(parse_entities("{\"A\"\u{a0}\t\"b\"}"), [[("a".to_string(), "b".to_string())]]);
    assert!(parse_entities("{\"A\"\u{85}\"b\"}").is_empty());
    assert!(parse_entities("{ \"a\" }").is_empty());
    assert_eq!(parse_entities("{\"k\" \"v\"}{\"K2\" \"\"}").len(), 2);
}
