//! Ports of the scraper tests of test/run.js, test/features.js, test/ux.js and test/qol.js.

#[path = "common/bsp_fixtures.rs"]
mod bsp_fx;
#[path = "common/scraper_fixtures.rs"]
mod fx;

use bsp_fx::*;
use fx::*;
use mapscraper::bsp::Bsp;
use mapscraper::i18n::T;
use mapscraper::scraper::*;
use std::path::{Path, PathBuf};

fn run_with(game: &Path, cache: &Path, out: &Path, vmf: Option<&Path>, bsp: Option<&Path>, f: impl FnOnce(&mut ScraperOptions)) -> Result<Summary, String> {
    let mut o = ScraperOptions::new(game);
    o.vmf = vmf.map(Path::to_path_buf);
    o.bsp = bsp.map(Path::to_path_buf);
    o.output_dir = Some(out.to_path_buf());
    o.cache_dir = Some(cache.to_path_buf());
    f(&mut o);
    Scraper::new(o, T::new("en"), Callbacks::default())?.run()
}

fn vmf_run(game: &Path, cache: &Path, out: &Path, vmf: &Path) -> Summary {
    run_with(game, cache, out, Some(vmf), None, |_| {}).unwrap()
}

fn has(out: &Path, rel: &str) -> bool {
    out.join(rel).exists()
}

// ---------- test/run.js: a fake game ----------

#[test]
fn fake_game_end_to_end() {
    let root = Tmp::new("run");
    let game = root.path().join("GarrysMod").join("garrysmod");
    let out = root.path().join("out");
    let w = |rel: &str, data: &[u8]| put(&game, rel, data);
    // materials
    w("materials/wall/brick.vmt", b"\"LightmappedGeneric\" { \"$basetexture\" \"wall/brick\" $bumpmap wall/brick_n \"$envmap\" \"env_cubemap\" include \"materials/wall/base.vmt\" }");
    w("materials/wall/base.vmt", b"\"Patch\" { \"$detail\" \"wall/detail\" }");
    for f in ["brick.vtf", "brick.hdr.vtf", "brick_n.vtf", "detail.vtf"] {
        w(&format!("materials/wall/{f}"), b"vtf");
    }
    w("materials/sprites/glow.vmt", b"\"UnlitGeneric\" { \"$basetexture\" \"sprites/glow\" }");
    w("materials/sprites/glow.vtf", b"vtf");
    for s in ["up", "dn", "lf", "rt", "ft", "bk"] {
        w(&format!("materials/skybox/sky_test{s}.vmt"), format!("\"UnlitGeneric\" {{ \"$basetexture\" \"skybox/sky_test{s}\" }}").as_bytes());
        w(&format!("materials/skybox/sky_test{s}.vtf"), b"vtf");
    }
    w("materials/models/props/crate.vmt", b"\"VertexLitGeneric\" { \"$basetexture\" \"models/props/crate\" }");
    w("materials/models/props/crate.vtf", b"vtf");
    w("materials/particle/custom_fx.vmt", b"\"SpriteCard\" { \"$basetexture\" \"particle/custom_fx\" }");
    w("materials/particle/custom_fx.vtf", b"vtf");
    w("materials/water/pool.vmt", b"\"Water\" { \"$bottommaterial\" \"water/pool_bottom\" \"$refracttexture\" \"_rt_WaterRefraction\" }");
    w("materials/water/pool_bottom.vmt", b"\"Water\" { }");
    w("materials/dev/cc.vmt", b"\"UnlitGeneric\" {}");
    // models
    w("models/props/crate.mdl", &make_mdl(&["crate"], &["models/props/"], &["props/anim.mdl"], None, None));
    for f in ["crate.vvd", "crate.dx90.vtx", "crate.phy"] {
        w(&format!("models/props/{f}"), b"x");
    }
    for m in ["anim", "inst", "fxmodel"] {
        w(&format!("models/props/{m}.mdl"), &make_mdl(&[], &[], &[], None, None));
    }
    // sounds
    for f in ["amb/loop.wav", "door/open.wav", "ss/wind.wav", "ss/sub.wav", "misc/ext.wav"] {
        w(&format!("sound/{f}"), b"wav");
    }
    w("maps/test_level_sounds.txt", b"\"Test.Door\" { \"channel\" \"CHAN_STATIC\" \"wave\" \"^door/open.wav\" }");
    w("scripts/game_sounds_custom.txt", b"\"Ext.Sound\" { \"rndwave\" { wave \"misc/ext.wav\" } }");
    w("scripts/soundscapes_test.txt", b"\"test.room\" { \"playlooping\" { \"wave\" \"ss\\wind.wav\" } \"playsoundscape\" { \"name\" \"test.sub\" } }\n\"test.sub\" { \"playrandom\" { \"rndwave\" { wave \"ss/sub.wav\" } } }");
    // particles
    w("particles/particles_manifest.txt", b"particles_manifest { \"file\" \"particles/stock.pcf\" }");
    w("particles/stock.pcf", b"\0stock_effect\0particle/stock.vmt\0");
    w("particles/custom.pcf", b"pcf\0my_effect\0particle/custom_fx.vmt\0models/props/fxmodel.mdl\0");
    w("particles/other.pcf", b"\0other_effect\0");
    // misc
    w("maps/test.nav", b"nav");
    w("maps/test.bsp", &make_bsp(&BspSpec::default()));
    w("scenes/test/intro.vcd", b"vcd");
    w("materials/correction/test.raw", b"raw");
    w("detail.vbsp", b"vbsp");
    // addon content + stock vpk
    put(&game, "addons/myaddon/materials/addon/thing.vmt", b"\"LightmappedGeneric\" { \"$basetexture\" \"addon/thing\" }");
    put(&game, "addons/myaddon/materials/addon/thing.vtf", b"vtf");
    w("garrysmod_dir.vpk", &make_vpk(&["materials/tools/toolsnodraw.vmt", "models/props_c17/oildrum001.mdl", "materials/models/props_c17/oildrum001.vmt"]));
    // vmf + instance
    let vmf_dir = root.path().join("mapsrc");
    put(&vmf_dir, "instances/inst.vmf", ent("prop_static", &[("model", "models/props/inst.mdl")]));
    let vmf = [
        "world\n{\n\t\"classname\" \"worldspawn\"\n\t\"skyname\" \"sky_test\"\n\t\"detailvbsp\" \"detail.vbsp\"\n\t\"detailmaterial\" \"detail/detailsprites\"\n".to_string(),
        "\tsolid\n\t{\n\t\tside\n\t\t{\n\t\t\t\"material\" \"WALL/BRICK\"\n\t\t}\n\t\tside\n\t\t{\n\t\t\t\"material\" \"TOOLS/TOOLSNODRAW\"\n\t\t}\n\t\tside\n\t\t{\n\t\t\t\"material\" \"WATER/POOL\"\n\t\t}\n\t}\n}\n".to_string(),
        ent("prop_static", &[("model", "models/props/crate.mdl")]),
        ent("prop_physics", &[("model", "models/props_c17/oildrum001.mdl")]),
        ent("prop_dynamic", &[("model", "models/props/missing.mdl")]),
        ent("env_sprite", &[("model", "sprites/glow.spr")]),
        ent("ambient_generic", &[("message", "amb/loop.wav")]),
        ent("ambient_generic", &[("message", "Test.Door")]),
        ent("ambient_generic", &[("message", "Ext.Sound")]),
        ent("ambient_generic", &[("message", "Doors.Stock")]),
        ent("func_door", &[("noise1", "0"), ("locked_sound", "2"), ("message", "Some free text here")]),
        ent("env_soundscape", &[("soundscape", "test.room")]),
        ent("info_particle_system", &[("effect_name", "my_effect")]),
        ent("info_particle_system", &[("effect_name", "stock_effect")]),
        ent("info_particle_system", &[("effect_name", "other_effect")]),
        ent("info_particle_system", &[("effect_name", "ghost_effect")]),
        ent("func_instance", &[("file", "instances/inst.vmf")]),
        ent("infodecal", &[("texture", "addon/thing")]),
        ent("logic_choreographed_scene", &[("SceneFile", "scenes/test/intro.vcd")]),
        ent("color_correction", &[("filename", "materials/correction/test.raw")]),
        ent("env_projectedtexture", &[("texturename", "effects/flashlight001")]),
    ]
    .concat();
    let vmf_path = put(&vmf_dir, "test.vmf", vmf);
    let cache = root.path().join("cache");
    let r = vmf_run(&game, &cache, &out, &vmf_path);

    // materials, textures, hdr, include, $bottommaterial
    for f in ["materials/wall/brick.vmt", "materials/wall/brick.vtf", "materials/wall/brick.hdr.vtf", "materials/wall/brick_n.vtf", "materials/wall/base.vmt", "materials/wall/detail.vtf", "materials/water/pool.vmt", "materials/water/pool_bottom.vmt"] {
        assert!(has(&out, f), "{f}");
    }
    assert!(!r.missing.iter().any(|m| m.contains("_rt_") || m.contains("env_cubemap")), "rt/env_cubemap ignored");
    // skybox + sprites + addon search path + lowercase output
    for s in ["up", "dn", "lf", "rt", "ft", "bk"] {
        assert!(has(&out, &format!("materials/skybox/sky_test{s}.vmt")) && has(&out, &format!("materials/skybox/sky_test{s}.vtf")));
    }
    assert!(has(&out, "materials/sprites/glow.vmt") && has(&out, "materials/sprites/glow.vtf"));
    assert!(has(&out, "materials/addon/thing.vmt") && has(&out, "materials/addon/thing.vtf"));
    assert!(r.search_paths.iter().any(|p| p.contains("myaddon")));
    // models: variants, mdl materials, $includemodel, instance
    for f in ["models/props/crate.mdl", "models/props/crate.vvd", "models/props/crate.dx90.vtx", "models/props/crate.phy", "materials/models/props/crate.vmt", "materials/models/props/crate.vtf", "models/props/anim.mdl", "models/props/inst.mdl"] {
        assert!(has(&out, f), "{f}");
    }
    assert_eq!(r.stats.instances, 1);
    // sounds: files, prefixes, soundscripts (level_sounds + game_sounds), soundscapes + sub-soundscapes
    for f in ["sound/amb/loop.wav", "sound/door/open.wav", "sound/misc/ext.wav", "sound/ss/wind.wav", "sound/ss/sub.wav", "maps/test_level_sounds.txt", "scripts/soundscapes_test.txt", "scripts/game_sounds_custom.txt"] {
        assert!(has(&out, f), "{f}");
    }
    assert_eq!(r.unresolved.soundscripts, ["doors.stock"]);
    assert!(r.notes.iter().any(|n| n.contains("Ext.Sound") || n.contains("ext.sound")));
    assert!(r.packed.iter().any(|p| p == "maps/test_level_sounds.txt") || r.warnings.iter().any(|w| w.contains("bspzip")));
    // particles: effect lookup, stock skipped, manifest generated, pcf deps
    assert!(has(&out, "particles/custom.pcf") && has(&out, "particles/other.pcf"), "custom pcfs copied");
    assert!(!has(&out, "particles/stock.pcf"), "stock pcf not copied");
    assert!(has(&out, "materials/particle/custom_fx.vmt") && has(&out, "models/props/fxmodel.mdl"), "pcf dependencies");
    assert_eq!(r.unresolved.effects, ["ghost_effect"]);
    let manifest = std::fs::read_to_string(out.join("maps/test_particles.txt")).unwrap();
    assert!(manifest.contains("particles/custom.pcf") && manifest.contains("particles/other.pcf") && !manifest.contains("stock.pcf"));
    // misc files, stock vs missing classification, bsp
    for f in ["maps/test.nav", "maps/test.bsp", "scenes/test/intro.vcd", "materials/correction/test.raw"] {
        assert!(has(&out, f), "{f}");
    }
    assert!(!has(&out, "detail.vbsp"), "stock detail.vbsp skipped");
    assert!(r.stock.iter().any(|s| s == "models/props_c17/oildrum001.mdl") && r.stock.iter().any(|s| s == "materials/tools/toolsnodraw.vmt"), "stock detected via vpk");
    assert!(r.missing.iter().any(|s| s == "models/props/missing.mdl"), "missing model reported");
    assert!(r.missing.iter().any(|s| s == "materials/effects/flashlight001.vtf"), "texturename reported");
    assert!(!r.missing.iter().any(|s| s == "materials/effects/flashlight001.vmt"), "optional vmt not reported");
    assert!(!r.missing.iter().any(|m| m.contains("some free text")), "free text ignored");
    // files a workshop .gma cannot hold are embedded in the output BSP by the native pakfile writer
    let bsp = Bsp::open(&out.join("maps/test.bsp")).unwrap();
    let pak = bsp.pak().unwrap();
    for f in ["maps/test_level_sounds.txt", "scripts/soundscapes_test.txt", "maps/test_particles.txt", "materials/correction/test.raw", "scripts/game_sounds_custom.txt"] {
        assert!(pak.has(f), "{f} embedded in the BSP");
    }
    assert!(String::from_utf8_lossy(&pak.read("maps/test_particles.txt").unwrap()).contains("particles/custom.pcf"));
    let (mut a, mut b) = (r.packed.clone(), r.not_gma_allowed.clone());
    a.sort();
    b.sort();
    assert_eq!(a, b);
    drop(bsp);

    // extract toggles are respected
    let r2 = run_with(&game, &cache, &PathBuf::from(format!("{}2", out.display())), Some(&vmf_path), None, |o| {
        o.extract = Extract { materials: false, models: true, sounds: false, others: false };
    })
    .unwrap();
    assert_eq!(r2.stats.materials, 0);
    assert!(r2.stats.models > 0);
    assert_eq!(r2.stats.sounds, 0);
    assert_eq!(r2.stats.particles, 0);
}

// ---------- test/features.js: BSP mode, workshop, incremental ----------

struct Feat {
    root: Tmp,
    game: PathBuf,
    content: PathBuf,
    cache: PathBuf,
    bsp_file: PathBuf,
}

impl Feat {
    fn w(&self, rel: &str, data: impl AsRef<[u8]>) -> PathBuf {
        put(&self.game, rel, data)
    }
    fn out(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }
    fn scrape(&self, name: &str, f: impl FnOnce(&mut ScraperOptions)) -> (Summary, PathBuf) {
        let out = self.out(name);
        (run_with(&self.game, &self.cache, &out, None, Some(&self.bsp_file), f).unwrap(), out)
    }
}

fn feat() -> Feat {
    let root = Tmp::new("feat");
    let game = root.path().join("steamapps/common/GarrysMod/garrysmod");
    let content = root.path().join("steamapps/workshop/content/4000");
    let cache = root.path().join("cache");
    let raw_gma = make_gma("Raw Addon", &vec![("materials/ws/raw.vmt", vmt("ws/raw", "").into_bytes()), ("materials/ws/raw.vtf", b"RAW-VTF-DATA".to_vec())], 1);
    let own_gma = make_gma("My Content Pack", &vec![("materials/brick/wall.vtf", b"same path, other bytes".to_vec())], 1);
    put(&content, "111/raw.gma", raw_gma);
    put(&content, "222/123_legacy.bin", lzma_vector());
    put(&content, "333/pack.gma", own_gma);
    put(&game, "materials/.keep", "");
    let f = Feat { root, game, content, cache, bsp_file: PathBuf::new() };
    f.w("models/props/multi.mdl", make_mdl(&["skin_a", "skin_b", "shared"], &["models/props/"], &[], Some(vec![vec![0, 2], vec![1, 2]]), None));
    f.w("models/props/multi.vvd", "vvd");
    f.w("models/props/multi.dx90.vtx", "vtx");
    f.w("models/props/dyn.mdl", make_mdl(&["dyn_a", "dyn_b"], &["models/props/"], &[], Some(vec![vec![0], vec![1]]), None));
    f.w("models/props/dyn.vvd", "vvd");
    f.w("models/props/dyn.dx80.vtx", "old vtx only");
    for t in ["skin_a", "skin_b", "shared", "dyn_a", "dyn_b"] {
        f.w(&format!("materials/models/props/{t}.vmt"), vmt(&format!("models/props/{t}"), ""));
        f.w(&format!("materials/models/props/{t}.vtf"), t);
    }
    f.w("materials/brick/wall.vmt", vmt("brick/wall", "\t\"$bumpmap\" \"brick/wall_n\"\n"));
    f.w("materials/brick/wall.vtf", "wall");
    f.w("materials/brick/wall_n.vtf", "wall normal");
    f.w("scripts/soundscapes_other.txt", "\"t2.room\" { \"playlooping\" { \"wave\" \"amb/room.wav\" } }");
    f.w("sound/amb/room.wav", "wav");
    let bsp = make_bsp(&BspSpec {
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
            ("materials/maps/test2/brick/wall_10_20_30.vmt", b"\"patch\"\n{\n\t\"include\" \"materials/BRICK/WALL.vmt\"\n\t\"replace\"\n\t{\n\t\t\"$envmap\" \"maps/test2/c10_20_30\"\n\t}\n}\n".to_vec()),
            ("materials/maps/test2/c10_20_30.vtf", b"CUBEMAP".to_vec()),
        ],
        pak_last: true,
    });
    let bsp_file = f.w("maps/test2.bsp", bsp);
    Feat { bsp_file, ..f }
}

#[test]
fn bsp_mode_used_skins_only_skin_inputs_keep_every_skin_pak_not_duplicated() {
    let f = feat();
    let (r, out) = f.scrape("out_bsp", |_| {});
    assert!(has(&out, "models/props/multi.mdl") && has(&out, "materials/models/props/skin_b.vmt") && has(&out, "materials/models/props/shared.vtf"));
    assert!(!has(&out, "materials/models/props/skin_a.vmt"), "material of the unused skin is skipped");
    assert_eq!(r.stats.skin_pruned, 1);
    assert!(has(&out, "materials/models/props/dyn_a.vmt") && has(&out, "materials/models/props/dyn_b.vmt"), "entity targeted by a Skin input keeps all skins");
    assert!(has(&out, "models/props/dyn.dx80.vtx"), "falls back to the only .vtx available");
    assert!(has(&out, "materials/brick/wall.vmt") && has(&out, "materials/brick/wall.vtf") && has(&out, "materials/brick/wall_n.vtf"), "texdata + include of the patched material");
    assert!(!has(&out, "materials/maps/test2/c10_20_30.vtf") && !has(&out, "materials/maps/test2/brick/wall_10_20_30.vmt"), "pak files are not copied");
    assert_eq!(r.stats.in_bsp, 2);
    assert!(r.normal_maps.iter().any(|n| n == "materials/brick/wall_n.vtf"));
    assert!(has(&out, "sound/amb/room.wav"));
    let b = Bsp::open(&out.join("maps/test2.bsp")).unwrap();
    let pak = b.pak().unwrap();
    assert!(String::from_utf8_lossy(&pak.read("scripts/soundscapes_other.txt").unwrap()).contains("t2.room"));
    assert_eq!(pak.size(), 3);
    assert_eq!(r.packed, ["scripts/soundscapes_other.txt"]);
    let info = r.bsp.as_ref().unwrap();
    assert_eq!((info.version, info.compressed, info.pak_files, info.only_in_bsp.is_none()), (20, false, 2, true));
}

#[test]
fn the_bsp_step_reports_its_phase() {
    let f = feat();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let s2 = seen.clone();
    let mut o = ScraperOptions::new(&f.game);
    o.bsp = Some(f.bsp_file.clone());
    o.output_dir = Some(f.out("out_bsp_ui"));
    o.cache_dir = Some(f.cache.clone());
    let cb = Callbacks { on_status: Some(Box::new(move |m| s2.lock().unwrap().push(m.to_string()))), on_progress: None };
    let t = T::new("en");
    Scraper::new(o, t, cb).unwrap().run().unwrap();
    let seen = seen.lock().unwrap();
    assert!(seen.contains(&t.t("phase.pack", &[])), "{seen:?}");
    assert_eq!(seen.first().unwrap(), &t.t("phase.indexing", &[]));
}

fn content(name: &str) -> Vec<u8> {
    format!("content of {name} ").repeat(40).into_bytes()
}

/// maps/Lit.bsp: lit, with the given pakfile and one env_cubemap at each position.
fn lit_bsp(f: &Feat, lit: Option<usize>, cubemaps: &[[i32; 3]], pak: &[&str]) -> PathBuf {
    let mut b = make_bsp(&BspSpec { pak: pak.iter().map(|n| (*n, content(n))).collect(), pak_last: false, ..Default::default() });
    let mut lump = |i: usize, data: &[u8]| {
        let at = b.len() as u32;
        b[8 + i * 16..12 + i * 16].copy_from_slice(&at.to_le_bytes());
        b[12 + i * 16..16 + i * 16].copy_from_slice(&(data.len() as u32).to_le_bytes());
        b.extend_from_slice(data);
    };
    if let Some(i) = lit {
        lump(i, &[1; 16]);
    }
    let samples: Vec<u8> = cubemaps.iter().flat_map(|[x, y, z]| [*x, *y, *z, 6]).flat_map(i32::to_le_bytes).collect();
    lump(42, &samples);
    f.w("maps/Lit.bsp", b)
}

#[test]
fn a_bsp_without_lighting_or_with_missing_or_renamed_cubemaps_is_pointed_out() {
    let f = feat();
    let t = T::new("en");
    let notes = |lit: Option<usize>, cubemaps: &[[i32; 3]], pak: &[&str]| {
        let bsp = lit_bsp(&f, lit, cubemaps, pak);
        run_with(&f.game, &f.cache, &f.out("out_lit"), None, Some(&bsp), |o| o.dry_run = true).unwrap().notes
    };
    let will_fix = |old: &str, n: &str| t.t("note.cubemapsWillFix", &[("old", old), ("map", "lit"), ("n", n)]);
    let two = [[1, 2, 3], [-4, 5, 6]];
    assert_eq!(notes(None, &[], &[]), [t.t("note.noLighting", &[])]);
    assert_eq!(notes(Some(8), &[], &[]), [""; 0]);
    assert_eq!(notes(Some(53), &[[0, -96, -12032]], &["materials/maps/lit/c0_-96_-12032.hdr.vtf"]), [""; 0]);
    // the default cubemap of VBSP and the patched materials are there before buildcubemaps
    assert_eq!(notes(Some(8), &two, &["materials/maps/lit/cubemapdefault.vtf", "materials/maps/lit/brick/wall_1_2_3.vmt"]), [t.t("note.noCubemaps", &[])]);
    let old = ["materials/maps/lit_v2/c1_2_3.vtf", "materials/maps/lit_v2/c-4_5_6.vtf"];
    assert_eq!(notes(Some(8), &two, &old), [will_fix("lit_v2", "2")]);
    // rebuilt under the new name: what the old one left is harmless
    assert_eq!(notes(Some(8), &two, &[old[0], old[1], "materials/maps/lit/c1_2_3.vtf", "materials/maps/lit/c-4_5_6.vtf"]), [""; 0]);
    // renamed twice: the name that has the most of them, whatever else it holds
    assert_eq!(notes(Some(8), &two, &["materials/maps/lit_v1/c1_2_3.vtf", "materials/maps/lit_v1/c9_9_9.vtf", old[0], old[1], "materials/maps/lit_v3/c1_2_3.vtf"]), [will_fix("lit_v2", "2")]);
}

#[test]
fn the_cubemaps_of_a_renamed_map_are_copied_under_its_current_name() {
    let f = feat();
    let t = T::new("en");
    let pak = [
        "materials/maps/lit_v2/c1_2_3.vtf",
        "materials/maps/lit_v2/c1_2_3.hdr.vtf",
        "materials/maps/lit_v2/c-4_5_6.vtf",
        "materials/maps/lit_v2/c-4_5_6.hdr.vtf",
        "materials/maps/lit_v2/cubemapdefault.vtf",
        "materials/maps/lit_v2/c7_7_7.vtf", // no env_cubemap there
        "materials/maps/lit_v2/brick/wall_1_2_3.vmt",
        "materials/maps/lit/c1_2_3.vtf", // there already: must not be replaced
    ];
    let src = lit_bsp(&f, Some(8), &[[1, 2, 3], [-4, 5, 6]], &pak);
    let source = std::fs::read(&src).unwrap();
    let out = f.out("out_renamed");
    let run = |change: &dyn Fn(&mut ScraperOptions)| {
        run_with(&f.game, &f.cache, &out, None, Some(&src), |o| {
            o.incremental = true;
            change(o);
        })
        .unwrap()
    };
    let vars = [("old", "lit_v2"), ("map", "lit"), ("n", "4")];
    let fixed = [t.t("note.cubemapsFixed", &vars)];
    let r = run(&|_| {});
    assert_eq!((r.notes.as_slice(), r.warnings.len(), r.packed.len()), (&fixed[..], 0, 0));
    assert_eq!(std::fs::read(&src).unwrap(), source, "the BSP of the game folder is never touched");

    let bsp = out.join("maps/lit.bsp");
    let check = || {
        let p = Bsp::open(&bsp).unwrap().pak().unwrap();
        for n in pak {
            assert_eq!(p.read(n).unwrap(), content(n));
        }
        for file in ["c1_2_3.hdr.vtf", "c-4_5_6.vtf", "c-4_5_6.hdr.vtf", "cubemapdefault.vtf"] {
            assert_eq!(p.read(&format!("materials/maps/lit/{file}")).unwrap(), content(&format!("materials/maps/lit_v2/{file}")));
        }
        assert_eq!(p.size(), pak.len() + 4);
    };
    check();
    let r = run(&|_| {});
    assert_eq!((r.stats.written, r.notes.as_slice()), (0, &fixed[..]), "kept by an incremental run");
    let r = run(&|o| o.compress_bsp = true);
    assert!(r.notes.contains(&fixed[0]) && r.bsp_compression.is_some(), "{:?}", r.notes);
    check();

    // the output is what gets published: scraping it again finds nothing left to fix
    let again = f.w("maps/Lit.bsp", std::fs::read(&bsp).unwrap());
    let r = run_with(&f.game, &f.cache, &f.out("out_again"), None, Some(&again), |o| o.dry_run = true).unwrap();
    assert!(r.notes.is_empty(), "{:?}", r.notes);
}

#[test]
fn cubemaps_that_cannot_be_copied_are_not_said_to_be_fixed() {
    let f = feat();
    let src = lit_bsp(&f, Some(8), &[[1, 2, 3]], &["materials/maps/lit_v2/c1_2_3.vtf"]);
    let mut b = std::fs::read(&src).unwrap();
    let cd = b.windows(4).position(|w| w == [0x50, 0x4b, 1, 2]).unwrap();
    b[cd + 8] = 8; // a data descriptor: the pakfile can be read, not rewritten
    std::fs::write(&src, &b).unwrap();
    let r = run_with(&f.game, &f.cache, &f.out("out_stuck"), None, Some(&src), |_| {}).unwrap();
    assert_eq!(r.notes, [T::new("en").t("note.cubemapsRenamed", &[("old", "lit_v2"), ("map", "lit")])]);
    assert_eq!(std::fs::read(f.out("out_stuck/maps/lit.bsp")).unwrap(), b);

    // a cubemap lump that says it is compressed and is not: the check is skipped, the map is still extracted
    let src = lit_bsp(&f, Some(8), &[[i32::from_le_bytes(*b"LZMA"), 100, 5], [-1, -1, -1]], &["materials/maps/lit_v2/c1_2_3.vtf"]);
    assert!(Bsp::open(&src).unwrap().cubemap_names().is_err());
    let r = run_with(&f.game, &f.cache, &f.out("out_damaged"), None, Some(&src), |_| {}).unwrap();
    assert!(r.notes.is_empty() && has(&f.out("out_damaged"), "maps/lit.bsp"), "{:?}", r.notes);
}

#[test]
fn compress_bsp_needs_no_tool_reports_its_progress_and_is_kept_by_incremental_runs() {
    let f = feat();
    f.w("scripts/soundscapes_other.txt", format!("\"t2.room\" {{ \"playlooping\" {{ \"wave\" \"amb/room.wav\" }} }}\n{}", "// filler\n".repeat(500)));
    let seen = std::sync::Arc::new(std::sync::Mutex::new((0u64, 0u64)));
    let out = f.out("out_lzma");
    let run = || {
        let mut o = ScraperOptions::new(&f.game);
        o.bsp = Some(f.bsp_file.clone());
        o.output_dir = Some(out.clone());
        o.cache_dir = Some(f.cache.clone());
        o.incremental = true;
        o.compress_bsp = true;
        o.threads = 1;
        let s2 = seen.clone();
        let cb = Callbacks { on_status: None, on_progress: Some(Box::new(move |p| *s2.lock().unwrap() = (p.done_bytes, p.total_bytes))) };
        Scraper::new(o, T::new("en"), cb).unwrap().run().unwrap()
    };
    let bsp = out.join("maps/test2.bsp");
    let r1 = run();
    let c = r1.bsp_compression.clone().unwrap();
    assert_eq!((c.after, c.tool.as_str()), (std::fs::metadata(&bsp).unwrap().len(), "LZMA"));
    assert!(c.after < c.before && r1.warnings.iter().all(|w| !w.contains("bspzip")), "{:?}", r1.warnings);
    let (done, total) = *seen.lock().unwrap();
    assert!(done == total && total > 5000, "{done}/{total}");
    let b = Bsp::open(&bsp).unwrap();
    assert!(b.is_compressed().unwrap());
    assert!(String::from_utf8_lossy(&b.pak().unwrap().read("scripts/soundscapes_other.txt").unwrap()).contains("t2.room"));

    let r2 = run();
    assert_eq!((r2.stats.written, r2.bsp_compression), (0, r1.bsp_compression));

    // up to 3.3 the option without a bspzip left the BSP uncompressed, under a signature that says `true`
    let state = f.out("out_lzma_state.json");
    let text = std::fs::read_to_string(&state).unwrap();
    assert!(text.contains("\\\"lzma\\\""), "{text}");
    std::fs::write(&state, text.replace("\\\"lzma\\\"", "true")).unwrap();
    std::fs::copy(&f.bsp_file, &bsp).unwrap();
    assert_eq!(run().stats.written, 1);
    assert!(Bsp::open(&bsp).unwrap().is_compressed().unwrap());
}

#[test]
fn all_skins_copies_every_skin() {
    let f = feat();
    let (r, out) = f.scrape("out_allskins", |o| o.all_skins = true);
    assert!(has(&out, "materials/models/props/skin_a.vmt"));
    assert_eq!(r.stats.skin_pruned, 0);
}

#[test]
fn workshop_files_are_attributed_to_their_item() {
    let f = feat();
    let (r, out) = f.scrape("out_ws", |_| {});
    assert_eq!(r.workshop_missing, ["materials/ws/packed.vmt", "materials/ws/raw.vmt"]);
    let mut ids: Vec<&str> = r.workshop.required.iter().map(|a| a.id.as_str()).collect();
    ids.sort();
    assert_eq!(ids, ["111", "222"]);
    assert!(r.workshop_providers.iter().find(|(k, _)| k == "materials/ws/raw.vmt").unwrap().1.starts_with("111 "));
    assert!(!has(&out, "materials/ws/raw.vmt"));
    assert_eq!(r.missing.iter().filter(|m| !m.starts_with("materials/skybox/sky_x")).count(), 0, "only the (absent) skybox is really missing");
    assert_eq!(r.missing.len(), 6);
}

#[test]
fn from_workshop_extracts_and_follows_dependencies() {
    let f = feat();
    let (r, out) = f.scrape("out_fromws", |o| o.from_workshop = true);
    for p in ["materials/ws/raw.vmt", "materials/ws/raw.vtf", "materials/ws/packed.vmt", "materials/ws/packed.vtf", "materials/ws/packed_n.vtf"] {
        assert!(has(&out, p), "{p}");
    }
    assert_eq!(std::fs::read_to_string(out.join("materials/ws/raw.vtf")).unwrap(), "RAW-VTF-DATA");
    let mut ids: Vec<&str> = r.workshop.extracted.iter().map(|a| a.id.as_str()).collect();
    ids.sort();
    assert_eq!(ids, ["111", "222"]);
    assert!(r.workshop_missing.is_empty());
}

#[test]
fn exclude_workshop_leaves_out_what_the_item_provides() {
    let f = feat();
    let (r, out) = f.scrape("out_exclude", |o| o.exclude_workshop = vec!["333".into()]);
    assert!(!has(&out, "materials/brick/wall.vtf") && has(&out, "materials/brick/wall.vmt") && has(&out, "materials/brick/wall_n.vtf"));
    let ex: Vec<(&str, &str, u64)> = r.workshop.excluded.iter().map(|a| (a.id.as_str(), a.name.as_str(), a.files)).collect();
    assert_eq!(ex, [("333", "My Content Pack", 1)]);
}

#[test]
fn incremental_keeps_what_did_not_change_and_removes_stale_files() {
    let f = feat();
    let vmf = f.out("src/inc.vmf");
    let out_dir = f.out("out_inc");
    let run = || {
        let mut o = ScraperOptions::new(&f.game);
        o.vmf = Some(vmf.clone());
        o.output_dir = Some(out_dir.clone());
        o.cache_dir = Some(f.cache.clone());
        o.incremental = true;
        Scraper::new(o, T::new("en"), Callbacks::default()).unwrap().run().unwrap()
    };
    put(&f.out("src"), "inc.vmf", ent("prop_static", &[("model", "models/props/multi.mdl"), ("skin", "0")]) + &ent("prop_dynamic", &[("model", "models/props/dyn.mdl")]));
    let r1 = run();
    assert!(r1.stats.written > 5 && r1.stats.kept == 0 && !r1.incremental);
    assert!(has(&out_dir, "materials/models/props/skin_a.vtf") && !has(&out_dir, "materials/models/props/skin_b.vtf"));
    let stamp = std::fs::metadata(out_dir.join("models/props/multi.mdl")).unwrap().modified().unwrap();
    let r2 = run();
    assert_eq!(r2.stats.written, 0);
    assert_eq!(r2.stats.kept, r1.stats.written);
    assert_eq!(std::fs::metadata(out_dir.join("models/props/multi.mdl")).unwrap().modified().unwrap(), stamp);
    put(&f.out("src"), "inc.vmf", ent("prop_static", &[("model", "models/props/multi.mdl"), ("skin", "1")]));
    let r3 = run();
    assert!(r3.stats.stale >= 4, "stale={}", r3.stats.stale);
    assert!(!has(&out_dir, "models/props/dyn.mdl") && !has(&out_dir, "materials/models/props/skin_a.vtf"));
    assert!(has(&out_dir, "materials/models/props/skin_b.vtf"));
    assert!(!has(&out_dir, "models/props/dyn.vvd") && has(&out_dir, "materials/models/props"));
}

#[test]
fn a_leftover_temporary_file_never_survives_an_incremental_run() {
    // The JS test makes the third copy die half-way; here the killed run is simulated by what it leaves behind: a
    // truncated file under the temporary name, and no state for it.
    let f = feat();
    let out_dir = f.out("out_cut");
    put(&f.out("src"), "inc.vmf", ent("prop_static", &[("model", "models/props/multi.mdl"), ("skin", "0")]) + &ent("prop_dynamic", &[("model", "models/props/dyn.mdl")]));
    let vmf = f.out("src/inc.vmf");
    let make = |incremental: bool| {
        let mut o = ScraperOptions::new(&f.game);
        o.vmf = Some(vmf.clone());
        o.output_dir = Some(out_dir.clone());
        o.cache_dir = Some(f.cache.clone());
        o.incremental = incremental;
        o.copy_threads = 2;
        Scraper::new(o, T::new("en"), Callbacks::default()).unwrap()
    };
    make(false).run().unwrap();
    // a copy that died: the destination holds junk under the temporary name and the real file is gone
    std::fs::remove_file(out_dir.join("models/props/dyn.mdl")).unwrap();
    put(&out_dir, "models/props/dyn.mdl.mstmp", "TRUNC");
    put(&out_dir, "materials/leftover.vmt.mstmp", "left by a killed run");
    let r = make(true).run().unwrap();
    let mut bad = Vec::new();
    fn walk(d: &Path, out_dir: &Path, game: &Path, bad: &mut Vec<String>) {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            let rel = p.strip_prefix(out_dir).unwrap().to_string_lossy().replace('\\', "/");
            if p.is_dir() {
                walk(&p, out_dir, game, bad);
            } else if rel.ends_with(".mstmp") || (game.join(&rel).exists() && std::fs::read(game.join(&rel)).unwrap() != std::fs::read(&p).unwrap()) {
                bad.push(rel);
            }
        }
    }
    walk(&out_dir, &out_dir, &f.game, &mut bad);
    assert!(bad.is_empty(), "{bad:?}");
    assert!(r.stats.written >= 1, "what the failed run did not copy is copied now");
    assert!(has(&out_dir, "models/props/dyn.mdl"));
}

#[test]
fn refuses_to_wipe_a_folder_that_holds_foreign_files() {
    let f = feat();
    let out_dir = f.out("documents");
    put(&out_dir, "thesis.docx", "precious");
    put(&f.out("src"), "inc.vmf", ent("prop_static", &[("model", "models/props/multi.mdl")]));
    let e = run_with(&f.game, &f.cache, &out_dir, Some(&f.out("src/inc.vmf")), None, |_| {}).unwrap_err();
    assert!(e.contains("Refusing to clear"), "{e}");
    assert_eq!(std::fs::read_to_string(out_dir.join("thesis.docx")).unwrap(), "precious");
}

#[test]
fn conditional_vmt_keys_fallbackmaterial_startexture_and_gib_models() {
    let f = feat();
    f.w("materials/cov/wall.vmt", "\"LightmappedGeneric\"\n{\n\t\"srgb?$basetexture\" \"cov/wall_srgb\"\n\t\"$fallbackmaterial\" \"cov/wall_dx8\"\n}\n");
    f.w("materials/cov/wall_srgb.vtf", "x");
    f.w("materials/cov/wall_dx8.vmt", vmt("cov/wall_dx8", ""));
    f.w("materials/cov/wall_dx8.vtf", "x");
    f.w("materials/skybox/stars.vtf", "stars");
    let mut crate_mdl = make_mdl(&["skin_a"], &["models/props/"], &[], None, None);
    let text = b"mdlkeyvalue { prop_data { base Wooden.Large } break { \"model\" \"models/gibs/crate_gib1.mdl\" } }\0";
    crate_mdl[6000..6000 + text.len()].copy_from_slice(text);
    crate_mdl[312..316].copy_from_slice(&6000i32.to_le_bytes());
    crate_mdl[316..320].copy_from_slice(&(text.len() as i32).to_le_bytes());
    f.w("models/props/breakable.mdl", crate_mdl);
    f.w("models/props/breakable.vvd", "v");
    f.w("models/props/breakable.dx90.vtx", "v");
    f.w("models/gibs/crate_gib1.mdl", make_mdl(&[], &[], &[], None, None));
    f.w("models/gibs/crate_gib1.vvd", "v");
    f.w("models/gibs/crate_gib1.dx90.vtx", "v");
    let file = put(&f.out("src"), "cov.vmf", format!("world\n{{\n\t\"id\" \"1\"\n\t\"classname\" \"worldspawn\"\n\tsolid\n\t{{\n\t\t\"id\" \"2\"\n\t\tside\n\t\t{{\n\t\t\t\"material\" \"COV/WALL\"\n\t\t}}\n\t}}\n}}\n{}{}", ent("env_sun", &[("startexture", "skybox/stars")]), ent("prop_physics", &[("model", "models/props/breakable.mdl")])));
    let out = f.out("out_cov");
    let r = run_with(&f.game, &f.cache, &out, Some(&file), None, |_| {}).unwrap();
    for p in ["materials/cov/wall_srgb.vtf", "materials/cov/wall_dx8.vmt", "materials/cov/wall_dx8.vtf", "materials/skybox/stars.vtf", "models/gibs/crate_gib1.mdl", "models/gibs/crate_gib1.vvd"] {
        assert!(has(&out, p), "{p}");
    }
    assert!(!r.missing.iter().any(|m| m.contains("stars")), "optional material of startexture is not reported");
}

#[test]
fn names_with_spaces_accents_or_hash_are_extracted_invalid_ones_reported() {
    let f = feat();
    f.w("materials/mur béton/brique rouge.vmt", vmt("mur béton/brique rouge", ""));
    f.w("materials/mur béton/brique rouge.vtf", "x");
    f.w("models/props/max.mdl", make_mdl(&["material #25"], &["models/props/"], &[], None, None));
    f.w("models/props/max.vvd", "v");
    f.w("models/props/max.dx90.vtx", "v");
    f.w("materials/models/props/material #25.vmt", vmt("models/props/material #25", ""));
    f.w("materials/models/props/material #25.vtf", "x");
    let world = "world\n{\n\t\"id\" \"1\"\n\t\"classname\" \"worldspawn\"\n\tsolid\n\t{\n\t\t\"id\" \"2\"\n\t\tside\n\t\t{\n\t\t\t\"material\" \"MUR BÉTON/BRIQUE ROUGE\"\n\t\t}\n\t}\n}\n";
    let file = put(&f.out("src"), "names.vmf", format!("{world}{}{}", ent("prop_static", &[("model", "models/props/max.mdl")]), ent("infodecal", &[("texture", "decals/bad*name")])));
    let out = f.out("out_names");
    let r = run_with(&f.game, &f.cache, &out, Some(&file), None, |_| {}).unwrap();
    for p in ["materials/mur béton/brique rouge.vmt", "materials/mur béton/brique rouge.vtf", "materials/models/props/material #25.vmt", "materials/models/props/material #25.vtf"] {
        assert!(has(&out, p), "{p}");
    }
    assert!(r.unsafe_paths.iter().any(|p| p == "materials/decals/bad*name"), "{:?}", r.unsafe_paths);
}

#[test]
fn particles_only_used_systems_followed_and_stock_names_recognised() {
    let f = feat();
    let pcf = make_pcf(&[
        Sys { name: "portal_main", material: "particle/used_a.vmt", children: &["portal_child"] },
        Sys { name: "portal_child", material: "particle\\used_b.vmt", children: &[] },
        Sys { name: "unrelated_fx", material: "particle/never_used.vmt", children: &[] },
    ]);
    f.w("particles/custom_fx.pcf", pcf);
    for m in ["used_a", "used_b", "never_used"] {
        f.w(&format!("materials/particle/{m}.vmt"), vmt(&format!("particle/{m}"), ""));
        f.w(&format!("materials/particle/{m}.vtf"), m);
    }
    f.w("materials/tex/ext.vmt", "\"LightmappedGeneric\"\n{\n\t\"$basetexture\" \"tex/ext_color.vmt\"\n}\n");
    f.w("materials/tex/ext_color.vtf", "x");
    let stock_pcf = make_pcf(&[Sys { name: "striderbuster_break", material: "particle/x.vmt", children: &[] }]);
    f.w(
        "hl2_stock_dir.vpk",
        make_vpk_with_files(&[
            ("scripts/sounds/hl2_game_sounds_world.txt", b"\"Doors.Move17\"\n{\n\t\"wave\" \"doors/door17.wav\"\n}\n"),
            ("scripts/soundscapes/soundscapes_stock.txt", b"\"Nothing\"\n{\n}\n"),
            ("particles/stock_fx.pcf", &stock_pcf),
        ]),
    );
    let file = put(
        &f.out("src"),
        "pfx.vmf",
        format!("world\n{{\n\t\"id\" \"1\"\n\t\"classname\" \"worldspawn\"\n\tsolid\n\t{{\n\t\t\"id\" \"2\"\n\t\tside\n\t\t{{\n\t\t\t\"material\" \"TEX/EXT\"\n\t\t}}\n\t}}\n}}\n{}{}{}{}{}{}",
            ent("info_particle_system", &[("effect_name", "portal_main")]),
            ent("info_particle_system", &[("effect_name", "striderbuster_break")]),
            ent("info_particle_system", &[("effect_name", "ghost_fx")]),
            ent("func_door", &[("noise1", "Doors.Move17")]),
            ent("func_door", &[("noise1", "Custom.Unknown")]),
            ent("env_soundscape", &[("soundscape", "Nothing")]),
        ),
    );
    let out = f.out("out_pfx");
    let r = run_with(&f.game, &f.cache, &out, Some(&file), None, |_| {}).unwrap();
    assert!(has(&out, "particles/custom_fx.pcf") && has(&out, "materials/particle/used_a.vmt") && has(&out, "materials/particle/used_b.vtf"));
    assert!(!has(&out, "materials/particle/never_used.vmt"), "a system the map does not use brings nothing");
    assert!(has(&out, "materials/tex/ext_color.vtf"), "an extension written in $basetexture is ignored, like the engine does");
    assert_eq!((r.unresolved.soundscripts.as_slice(), r.unresolved.soundscapes.as_slice(), r.unresolved.effects.as_slice()), (&["custom.unknown".to_string()][..], &[][..], &["ghost_fx".to_string()][..]));
    for n in ["soundscript:doors.move17", "soundscape:nothing", "effect:striderbuster_break"] {
        assert!(r.stock.iter().any(|s| s == n), "{n}");
    }
    assert_eq!(r.stats.pcf_systems, 1);
}

#[test]
fn a_content_folder_without_workshop_is_fine() {
    let f = feat();
    let (r, _) = f.scrape("out_nows", |o| o.workshop = false);
    assert!(r.workshop_missing.is_empty() && r.workshop.addons == 0);
    assert!(r.missing.iter().any(|m| m == "materials/ws/raw.vmt"));
    let _ = &f.content;
}

// ---------- test/ux.js: the engine, "used by" chains, security ----------

struct Ux {
    root: Tmp,
    game: PathBuf,
    cache: PathBuf,
    vmf: PathBuf,
    vmf_a: String,
}

fn ux() -> Ux {
    let root = Tmp::new("ux");
    let game = root.path().join("steamapps/common/GarrysMod/garrysmod");
    let cache = root.path().join("cache");
    let w = |rel: &str, data: &[u8]| put(&game, rel, data);
    w("materials/wall/real.vmt", b"\"LightmappedGeneric\"\n{\n\t\"$basetexture\" \"wall/ghosttex\"\n}\n");
    w("materials/ok/floor.vmt", b"\"LightmappedGeneric\"\n{\n\t\"$basetexture\" \"ok/floor\"\n}\n");
    w("materials/ok/floor.vtf", &vec![7u8; 300000]);
    w("materials/ok/extra.vmt", b"\"LightmappedGeneric\"\n{\n\t\"$basetexture\" \"ok/extra\"\n}\n");
    w("materials/ok/extra.vtf", &vec![9u8; 200000]);
    w("models/props/broken.mdl", &make_mdl(&["ghost"], &["models/props/"], &[], None, None));
    w("models/props/broken.vvd", b"vvd");
    w("models/props/broken.dx90.vtx", b"vtx");
    let vmf_a = [
        block("world", &[("id", "1"), ("classname", "worldspawn")], &solid(5, &["MISSING/BRUSHMAT", "WALL/REAL", "OK/FLOOR"])),
        block("entity", &[("id", "77"), ("classname", "prop_static"), ("model", "models/props/broken.mdl"), ("origin", "1 2 3")], ""),
        block("entity", &[("id", "9"), ("classname", "func_detail")], &solid(12, &["MISSING/DETAIL"])),
        block("entity", &[("id", "30"), ("classname", "env_soundscape"), ("targetname", "amb"), ("soundscape", "nowhere.place"), ("origin", "8 8 8")], ""),
        "entity {\n\t\"id\" \"31\"\n\t\"classname\" \"prop_dynamic\"\n\t\"model\" \"models/props/ghostmodel.mdl\"\n\t\"origin\" \"4 5 6\"\n}\n".to_string(), // name and brace on one line
    ]
    .concat();
    let vmf = put(root.path(), "src/uxmap.vmf", &vmf_a);
    Ux { root, game, cache, vmf, vmf_a }
}

impl Ux {
    fn out(&self) -> PathBuf {
        self.root.path().join("out")
    }
    fn scraper(&self, f: impl FnOnce(&mut ScraperOptions)) -> Scraper {
        let mut o = ScraperOptions::new(&self.game);
        o.vmf = Some(self.vmf.clone());
        o.output_dir = Some(self.out());
        o.cache_dir = Some(self.cache.clone());
        f(&mut o);
        Scraper::new(o, T::new("en"), Callbacks::default()).unwrap()
    }
}

#[test]
fn plan_writes_nothing_and_execute_reports_byte_accurate_progress() {
    let u = ux();
    let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::<ProgressEvent>::new()));
    let e2 = events.clone();
    let mut o = ScraperOptions::new(&u.game);
    o.vmf = Some(u.vmf.clone());
    o.output_dir = Some(u.out());
    o.cache_dir = Some(u.cache.clone());
    let mut s = Scraper::new(o, T::new("en"), Callbacks { on_status: None, on_progress: Some(Box::new(move |p| e2.lock().unwrap().push(p.clone()))) }).unwrap();
    let plan = s.plan(&default_fmt).unwrap();
    assert!(!u.out().exists(), "nothing written by plan()");
    assert_eq!(plan.write_files, plan.files);
    assert!(plan.write_bytes >= 300000 && plan.free.is_some());
    let first = s.execute().unwrap();
    assert!(has(&u.out(), "materials/ok/floor.vtf"));
    let events = events.lock().unwrap();
    assert!(events.len() >= 2);
    let last = events.last().unwrap();
    assert_eq!(last.done_bytes, last.total_bytes);
    assert_eq!(last.total_bytes, plan.write_bytes);
    assert_eq!(last.done_files, plan.write_files);
    assert!(events.windows(2).all(|w| w[1].done_bytes >= w[0].done_bytes), "monotonic");
    assert_eq!(first.stats.written, plan.write_files);
    assert!(first.diff.is_none(), "no previous run to compare with");
}

#[test]
fn used_by_chains_lead_from_a_missing_file_to_the_hammer_entity() {
    let u = ux();
    let t = T::new("en");
    let r = u.scraper(|_| {}).run().unwrap();
    assert_eq!(r.missing, ["materials/missing/brushmat.vmt", "materials/missing/detail.vmt", "materials/models/props/ghost.vmt", "materials/wall/ghosttex.vtf", "models/props/ghostmodel.mdl"]);
    let chain = |k: &str| describe_chain(&r.missing_refs.iter().find(|(x, _)| x == k).unwrap().1, &t);
    assert_eq!(chain("materials/models/props/ghost.vmt"), "models/props/broken.mdl  \u{2190}  prop_static #77 at (1 2 3)");
    assert_eq!(chain("materials/wall/ghosttex.vtf"), "materials/wall/real.vmt  \u{2190}  brush #5");
    assert_eq!(chain("materials/missing/brushmat.vmt"), "brush #5");
    assert_eq!(chain("materials/missing/detail.vmt"), "brush #12 (func_detail #9)");
    assert_eq!(chain("models/props/ghostmodel.mdl"), "prop_dynamic #31 at (4 5 6)");
    let fr = T::new("fr");
    let c = &r.unresolved_refs.iter().find(|(x, _)| x == "soundscape:nowhere.place").unwrap().1;
    assert_eq!(describe_chain(c, &fr), "env_soundscape #30 \"amb\" en (8 8 8)");
    assert_eq!(describe_ref(&ChainRef::Text("effect:x y".into()), &t), "effect \"x y\"");
    assert_eq!(describe_ref(&ChainRef::Text("soundscape:a\nb".into()), &t), "soundscape:a\nb");
}

#[test]
fn the_next_run_lists_what_changed_since_the_previous_one() {
    let u = ux();
    u.scraper(|_| {}).run().unwrap();
    std::fs::write(&u.vmf, u.vmf_a.replace("\"OK/FLOOR\"", "\"OK/EXTRA\"")).unwrap();
    let r = u.scraper(|_| {}).run().unwrap();
    let d = r.diff.unwrap();
    assert_eq!(d.added, ["materials/ok/extra.vmt", "materials/ok/extra.vtf"]);
    assert_eq!(d.removed, ["materials/ok/floor.vmt", "materials/ok/floor.vtf"]);
    assert!(d.added_bytes > 200000 && d.removed_bytes > 300000);
    let dry = u.scraper(|o| o.dry_run = true).run().unwrap();
    let d = dry.diff.unwrap();
    assert_eq!((d.added.len(), d.removed.len(), d.changed.len()), (0, 0, 0));
}

#[test]
fn refuses_to_start_when_the_disk_is_too_small_before_touching_the_output() {
    let u = ux();
    let marker = put(&u.out(), "materials/marker.vmt", "still here");
    let mut o = ScraperOptions::new(&u.game);
    o.vmf = Some(u.vmf.clone());
    o.output_dir = Some(u.out());
    o.cache_dir = Some(u.cache.clone());
    o.incremental = true;
    o.free_space = Some(10 * 4096);
    let e = Scraper::new(o, T::new("fr"), Callbacks::default()).unwrap().run().unwrap_err();
    assert!(e.contains("Espace disque insuffisant"), "{e}");
    assert!(marker.exists());
}

#[test]
fn is_safe_rel_refuses_every_escape() {
    for bad in ["../x.wav", "sound/../../x.wav", "sound/a/../../../x.wav", "c:/windows/x.wav", "/etc/x.wav", "sound//x.wav", "sound/./x.wav", "sound/x\0.wav", "sound/a|b.wav", ""] {
        assert!(!is_safe_rel(bad), "{bad:?}");
    }
    for ok in ["sound/a b/c.wav", "materials/models/x-1/y_2.vmt", "maps/graphs/m.ain"] {
        assert!(is_safe_rel(ok), "{ok}");
    }
}

#[test]
fn a_crafted_map_cannot_read_outside_the_game_folder_nor_write_outside_the_output() {
    let u = ux();
    let secret = put(u.root.path(), "secret/passwords.wav", "TOP SECRET");
    put(u.root.path(), "secret/skin.vmt", "\"x\" {}");
    let evil = put(
        u.root.path(),
        "src/evil.vmf",
        [
            block("entity", &[("id", "1"), ("classname", "ambient_generic"), ("message", "../../../../../secret/passwords.wav")], ""),
            block("entity", &[("id", "2"), ("classname", "infodecal"), ("texture", "../../../../../secret/skin")], ""),
            block("entity", &[("id", "3"), ("classname", "prop_static"), ("model", "models/../../../../../secret/x.mdl")], ""),
        ]
        .concat(),
    );
    let out = u.root.path().join("evil_out/deep/er");
    let r = run_with(&u.game, &u.cache, &out, Some(&evil), None, |_| {}).unwrap();
    assert_eq!(r.stats.files, 0);
    assert!(r.unsafe_paths.iter().any(|p| p == "sound/../../../../../secret/passwords.wav") && r.unsafe_paths.len() >= 3, "{:?}", r.unsafe_paths);
    assert!(r.warnings.iter().any(|w| w.contains("leave the game folder")), "{:?}", r.warnings);
    fn walk(d: &Path, secret: &Path, leaked: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, secret, leaked);
            } else {
                let n = p.file_name().unwrap().to_string_lossy().into_owned();
                if (n.contains("passwords") || n == "skin.vmt") && !p.starts_with(secret.parent().unwrap()) {
                    leaked.push(p);
                }
            }
        }
    }
    let mut leaked = Vec::new();
    walk(u.root.path(), &secret, &mut leaked);
    assert!(leaked.is_empty(), "{leaked:?}");
}

#[test]
fn terminal_escape_sequences_from_map_files_are_neutralised() {
    let u = ux();
    let esc = '\x1b';
    let file = put(u.root.path(), "src/esc.vmf", block("entity", &[("id", "5"), ("classname", "prop_static"), ("targetname", &format!("evil{esc}[2J{esc}]0;pwned")), ("model", &format!("models/props/no{esc}[31mpe.mdl")), ("origin", "0 0 0")], ""));
    let r = run_with(&u.game, &u.cache, &u.root.path().join("esc_out"), Some(&file), None, |_| {}).unwrap();
    let dump = r.to_json().compact();
    assert!(!dump.contains(esc) && !dump.contains("\\u001b"), "no escape character reaches the output");
    assert_eq!(r.stats.models, 0, "a model name with illegal characters is ignored");
    let file = put(
        u.root.path(),
        "src/esc2.vmf",
        [
            block("entity", &[("id", "1"), ("classname", "env_soundscape"), ("soundscape", &format!("evil{esc}[2Jscape"))], ""),
            block("entity", &[("id", "2"), ("classname", "info_particle_system"), ("effect_name", &format!("fx{esc}]0;pwn"))], ""),
            block("entity", &[("id", "3"), ("classname", "func_instance"), ("file", &format!("inst{esc}[31m.vmf"))], ""),
        ]
        .concat(),
    );
    let r = run_with(&u.game, &u.cache, &u.root.path().join("esc2_out"), Some(&file), None, |o| {
        o.dry_run = true;
        o.workshop = false;
    })
    .unwrap();
    let dump = r.to_json().compact();
    assert!(!dump.contains(esc) && !dump.contains("\\u001b"), "no escape character reaches the output");
    assert_eq!((r.unresolved.soundscapes.len(), r.unresolved.effects.len(), !r.warnings.is_empty()), (1, 1, true), "the names themselves are still reported");
}

#[test]
fn file_lookups_are_case_insensitive_and_keep_the_real_name_on_disk() {
    let u = ux();
    put(&u.game, "materials/CaseTest/Wall_A.VMT", "\"LightmappedGeneric\"\n{\n\t\"$basetexture\" \"casetest/WALL_a\"\n}\n");
    put(&u.game, "materials/CaseTest/wall_a.vtf", "x");
    let file = put(u.root.path(), "src/case.vmf", block("world", &[("id", "1"), ("classname", "worldspawn")], &solid(2, &["CASETEST/WALL_A"])));
    run_with(&u.game, &u.cache, &u.root.path().join("case_out"), Some(&file), None, |_| {}).unwrap();
    let mut names: Vec<String> = std::fs::read_dir(u.root.path().join("case_out/materials/casetest")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, ["wall_a.vmt", "wall_a.vtf"], "found, and written in lower case");
}

#[test]
fn a_damaged_pakfile_entry_is_reported_and_skipped() {
    let u = ux();
    let mut bsp = make_bsp(&BspSpec { entities: vec![vec![("classname", "worldspawn")]], pak: vec![("particles/particles_manifest.txt", b"particles_manifest\n{\n}\n".to_vec())], ..BspSpec::default() });
    let find = |b: &[u8], pat: &[u8]| b.windows(4).position(|w| w == pat).unwrap();
    let local = find(&bsp, &[0x50, 0x4b, 0x03, 0x04]);
    bsp[local + 8..local + 10].copy_from_slice(&8u16.to_le_bytes());
    let central = find(&bsp, &[0x50, 0x4b, 0x01, 0x02]);
    bsp[central + 10..central + 12].copy_from_slice(&8u16.to_le_bytes());
    let file = put(u.root.path(), "src/damaged.bsp", bsp);
    let r = run_with(&u.game, &u.cache, &u.root.path().join("damaged_out"), None, Some(&file), |o| {
        o.dry_run = true;
        o.workshop = false;
    })
    .unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("damaged") && w.contains("particles/particles_manifest.txt")), "{:?}", r.warnings);
}

#[test]
fn looking_a_file_up_finds_every_material_among_many_addons() {
    let u = ux();
    let pg = u.root.path().join("perf/garrysmod");
    for i in 0..25 {
        put(&pg, &format!("addons/a{i}/materials/only{i}/x.txt"), "");
    }
    let names: Vec<String> = (0..30).map(|i| format!("deep{}/m{i}", i % 3)).collect();
    for (i, n) in names.iter().enumerate() {
        put(&pg, &format!("materials/deep{}/m{i}.vmt", i % 3), "\"LightmappedGeneric\"\n{\n}\n");
        let _ = n;
    }
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let vmf = put(u.root.path(), "src/perf.vmf", block("world", &[("id", "1"), ("classname", "worldspawn")], &solid(2, &refs)));
    let r = run_with(&pg, &u.cache, &u.root.path().join("perf_out"), Some(&vmf), None, |o| {
        o.dry_run = true;
        o.workshop = false;
    })
    .unwrap();
    assert_eq!(r.stats.materials, 30, "every material is still found");
}

// ---------- test/qol.js: workshop duplicates ----------

#[test]
fn files_shipped_although_a_workshop_item_holds_them_are_reported_per_item() {
    let root = Tmp::new("qol");
    let game2 = root.path().join("ws2/steamapps/common/GarrysMod/garrysmod");
    let content2 = root.path().join("ws2/steamapps/workshop/content/4000");
    let big = vec![7u8; 21 * 1048576];
    let vmt_of = |tex: &str| format!("\"LightmappedGeneric\"\n{{\n\t\"$basetexture\" \"{tex}\"\n}}\n");
    put(&game2, "materials/dup/big.vmt", vmt_of("dup/big"));
    put(&game2, "materials/dup/big.vtf", &big);
    put(&game2, "materials/own/small.vmt", vmt_of("own/small"));
    put(&game2, "materials/own/small.vtf", "abc");
    put(&content2, "444/pack.gma", make_gma("Big Pack", &vec![("materials/dup/big.vmt", vmt_of("dup/big").into_bytes()), ("materials/dup/big.vtf", big.clone())], 1));
    put(&content2, "555/other.gma", make_gma("Other Pack", &vec![("materials/own/small.vtf", b"abcdef".to_vec())], 1));
    put(&content2, "666/only.gma", make_gma("Only Here", &vec![("materials/ws/only.vmt", vmt_of("ws/only").into_bytes()), ("materials/ws/only.vtf", "X".repeat(1000).into_bytes())], 1));
    let vmf = put(root.path(), "src/wsmap.vmf", block("world", &[("id", "1"), ("classname", "worldspawn")], &solid(2, &["DUP/BIG", "OWN/SMALL", "WS/ONLY"])));
    let cache = root.path().join("cache2");
    let mut n = 0;
    let mut scrape = |f: &dyn Fn(&mut ScraperOptions)| {
        n += 1;
        run_with(&game2, &cache, &root.path().join(format!("ws_out{n}")), Some(&vmf), None, |o| {
            o.dry_run = true;
            f(o);
        })
        .unwrap()
    };
    let r = scrape(&|_| {});
    let dup: Vec<(&str, &str, u64)> = r.workshop.duplicates.iter().map(|a| (a.id.as_str(), a.name.as_str(), a.files)).collect();
    assert_eq!(dup, [("444", "Big Pack", 2)], "the item with another version of the file is not a twin");
    assert!(r.workshop.duplicates[0].bytes >= big.len() as u64);
    let only = r.workshop.required.iter().find(|a| a.id == "666").unwrap();
    assert!(only.bytes > 0, "a required item stands for a size, not 0");
    assert!(r.missing.is_empty(), "nothing is lost: the workshop files are listed as required, not missing");

    let ex = scrape(&|o| o.exclude_workshop = vec!["444".into()]);
    assert!(ex.workshop.duplicates.is_empty());
    assert_eq!(ex.workshop.excluded.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["444"]);
    let fw = scrape(&|o| o.from_workshop = true);
    assert_eq!(fw.workshop.extracted.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["666"]);
    assert_eq!(fw.workshop.duplicates.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["444"], "only the loose files");
}

// ---------- the --json shape ----------

#[test]
fn the_json_summary_has_the_keys_of_the_js_one_in_order() {
    let u = ux();
    let r = u.scraper(|o| o.dry_run = true).run().unwrap();
    let j = r.to_json().pretty();
    let v: serde_json::Value = serde_json::from_str(&j).unwrap();
    let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    assert!(keys.contains(&"missingRefs") && keys.contains(&"referenced"));
    // serde_json sorts keys (no preserve_order): the order is checked on the text
    let pos = |k: &str| j.find(&format!("\n  \"{k}\":")).unwrap();
    let order = ["mapname", "outputDir", "searchPaths", "vpkFiles", "stats", "bytes", "largest", "dryRun", "incremental", "plan", "diff", "bigTextures", "normalMaps", "packed", "notGmaAllowed", "bsp", "bspCompression", "missing", "missingRefs", "unresolvedRefs", "stock", "workshopMissing", "workshopProviders", "workshop", "incompleteModels", "unsafePaths", "unresolved", "warnings", "notes", "ms", "timings", "referenced"];
    assert!(order.windows(2).all(|w| pos(w[0]) < pos(w[1])), "key order");
    assert!(v["plan"]["free"].is_number() || v["plan"]["free"].is_null());
    assert_eq!(v["missingRefs"]["materials/missing/brushmat.vmt"][0], serde_json::json!({"kind": "brush", "id": "5", "ent": {"kind": "entity", "cls": "worldspawn", "id": "1", "origin": "", "name": ""}}));
}
