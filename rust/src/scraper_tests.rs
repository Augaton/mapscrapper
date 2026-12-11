//! Tests that need the private parts of the scraper (the integration tests are in tests/scraper.rs).

use super::*;

fn scraper(game: &Path, vmf: &Path) -> Scraper {
    let mut o = ScraperOptions::new(game);
    o.vmf = Some(vmf.to_path_buf());
    o.output_dir = Some(game.join("../out"));
    Scraper::new(o, T::new("en"), Callbacks::default()).unwrap()
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("mapscraper-unit-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn a_megabyte_of_path_characters_cannot_freeze_the_asset_scan() {
    let dir = tmp("redos");
    let mut s = scraper(&dir.join("garrysmod"), &dir.join("x.vmf"));
    let t0 = Instant::now();
    s.scan_text(&"a".repeat(100000));
    s.scan_text(&format!("{}b", "a/".repeat(50000)));
    s.scan_text(&"a".repeat(1_000_000));
    assert!(t0.elapsed().as_millis() < 2000, "took {} ms", t0.elapsed().as_millis());
    s.scan_text("see models/props/x.mdl and sound/a.wav");
    assert!(s.models.contains("models/props/x.mdl") && s.waves.has("a.wav"), "real paths are still found");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn scan_text_matches_the_js_regex() {
    let dir = tmp("scan");
    let mut s = scraper(&dir.join("garrysmod"), &dir.join("x.vmf"));
    // \b after the extension: "x.mdl2" is not a model, "x.MDL." is; the run is bounded, so only the last 260 characters count
    s.scan_text("a/x.mdl2 b/y.MDL. c/z.wav_ d\\e\\f.ogg");
    assert!(!s.models.contains("a/x.mdl2") && s.models.contains("b/y.mdl"), "{:?}", s.models);
    assert_eq!(s.waves.to_vec(), ["d/e/f.ogg"]);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn folders_reached_through_a_symlink_are_searched_whatever_the_case() {
    let root = tmp("link");
    let pg = root.join("garrysmod");
    fs::create_dir_all(pg.join("materials")).unwrap();
    let target = root.join("linked_target");
    fs::create_dir_all(target.join("Tex")).unwrap();
    fs::write(target.join("Tex/x.vmt"), "\"x\"\n{\n}\n").unwrap();
    fs::create_dir_all(pg.join("addons/a3/materials")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, pg.join("addons/a3/materials/wall")).unwrap();
    #[cfg(windows)]
    if std::os::windows::fs::symlink_dir(&target, pg.join("addons/a3/materials/wall")).is_err() {
        return; // no permission to link on this machine
    }
    let mut s = scraper(&pg, &root.join("x.vmf"));
    s.init_search_paths();
    let found = s.resolve("materials/wall/tex/x.vmt").map(|i| s.resolved[i as usize].path.clone());
    assert!(found.as_ref().is_some_and(|p| p.file_name().unwrap() == "x.vmt"), "{found:?}");
    assert!(s.resolve("materials/wall/tex/nope.vmt").is_none());
    assert!(s.resolve("materials/wall/x.vmt/y").is_none(), "a file is not a folder");
    assert!(s.resolve("materials/../../x").is_none() && s.unsafe_paths.has("materials/../../x"));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn vmf_lines_are_split_like_a_js_multiline_regex() {
    let mut seen = Vec::new();
    for_each_line("a\r\nb\u{2028}c\rd\ne", |l| {
        seen.push(l.to_string());
        Ok(())
    })
    .unwrap();
    assert_eq!(seen, ["a", "", "b", "c", "d", "e"]);
    assert!(matches!(parse_line("\t\"k\" \t\"v w\"  "), Some(Line::Pair("k", "v w"))));
    assert!(parse_line("\"k\"\"v\"").is_none(), "the JS needs white space between key and value");
    assert!(parse_line("\"k\" \"v\" x").is_none());
    assert!(matches!(parse_line("entity {"), Some(Line::Name("entity", true))));
    assert!(matches!(parse_line(" side"), Some(Line::Name("side", false))));
    assert!(parse_line("a b").is_none() && parse_line("1abc").is_none() && parse_line("{ x").is_none());
    assert!(matches!(parse_line("{"), Some(Line::Open)) && matches!(parse_line("}"), Some(Line::Close)));
}

#[test]
fn parse_int_is_js_parse_int() {
    for (s, n) in [("2", Some(2)), (" 3abc", Some(3)), ("-1", Some(-1)), ("+5", Some(5)), ("0x10", Some(0)), ("", None), ("x", None), ("99999999999999999999", Some(i32::MAX as i64))] {
        assert_eq!(parse_int(s), n, "{s:?}");
    }
}

#[test]
fn the_stock_script_name_patterns() {
    assert!(is_stock_sounds_script("scripts/sounds/x.txt") && is_stock_sounds_script("scripts/hl2_game_sounds_world.txt") && is_stock_sounds_script("scripts/npc_sounds_x.txt"));
    assert!(!is_stock_sounds_script("scripts/sounds/.txt") && !is_stock_sounds_script("scripts/a/game_sounds.txt") && !is_stock_sounds_script("scripts/other.txt"));
}

#[test]
fn latin1_lowercase() {
    assert_eq!(js_lower_latin1("ABC\u{c0}\u{d7}\u{de}\u{df}"), "abc\u{e0}\u{d7}\u{fe}\u{df}");
}
