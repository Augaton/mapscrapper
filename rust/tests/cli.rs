//! Ports of the CLI tests of test/ux.js and test/qol.js: argument parsing, settings, config, recent maps, and end to end
//! runs of the compiled binary.

#[path = "common/scraper_fixtures.rs"]
mod fx;

use fx::*;
use mapscraper::cli::*;
use mapscraper::i18n::T;
use mapscraper::scraper_util::J;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn args(l: &[&str]) -> Args {
    parse_args(&l.iter().map(|s| s.to_string()).collect::<Vec<_>>())
}

fn cfg_of(text: &str) -> Obj {
    match J::parse(text) {
        Some(J::Obj(o)) => Obj(o),
        _ => panic!("not an object"),
    }
}

#[test]
fn parse_args_forms() {
    let a = args(&["map.vmf", "--out=dir", "--game", "g", "--dry-run", "--no-open", "--max-texture", "512"]);
    assert_eq!(a.opts.get("vmf").map(String::as_str), Some("map.vmf"), "drag & drop");
    assert_eq!(a.opts.get("out").map(String::as_str), Some("dir"));
    assert_eq!(a.opts.get("game").map(String::as_str), Some("g"));
    assert!(a.flag("dry-run") && a.flag("no-open") && a.errors.is_empty());
    assert_eq!(args(&["X.BSP"]).opts.get("bsp").map(String::as_str), Some("X.BSP"));
    // a typo is refused, never silently another job
    assert_eq!(args(&["--dryrun", "--optimise-textures", "--dry-run=1", "nonsense.txt"]).errors, ["--dryrun", "--optimise-textures", "--dry-run=1", "nonsense.txt"]);
    // a value option followed by an option, or by nothing, has no value
    assert_eq!(args(&["--out", "--yes"]).no_value, ["--out"]);
    assert_eq!(args(&["--game"]).no_value, ["--game"]);
    assert!(args(&["--out=", "--yes"]).no_value.is_empty(), "--out= is a value (an empty one)");
    assert!(args(&["--no-gma", "--gma", "--no-check-updates", "--open"]).errors.is_empty());
}

#[test]
fn two_maps_of_the_same_kind_are_an_error() {
    assert_eq!(args(&["a.vmf", "b.vmf"]).two_maps.len(), 1);
    assert_eq!(args(&["--vmf", "a.vmf", "b.vmf"]).two_maps.len(), 1);
    assert_eq!(args(&["a.bsp", "--bsp=b.bsp"]).two_maps.len(), 1);
    assert!(args(&["a.vmf", "a.bsp"]).two_maps.is_empty());
    let a = args(&["a.vmf", "b.vmf"]);
    assert_eq!(a.opts.get("vmf").map(String::as_str), Some("a.vmf"), "the first one is kept");
    assert_eq!(a.two_maps, ["a.vmf  /  b.vmf"]);
}

#[test]
fn settings_defaults_config_and_command_line() {
    let none = Obj::default();
    let s = resolve_settings(&args(&[]), &none);
    assert!(s.workshop && s.open_report && s.check_updates && !s.gma && !s.optimize_textures);
    assert_eq!((s.max_texture, s.threads, s.split_mb), (2048, 0, 0));
    assert_eq!(s.tags, ["roleplay"]);
    assert!(!resolve_settings(&args(&["--no-check-updates"]), &none).check_updates);
    assert!(!resolve_settings(&args(&[]), &cfg_of(r#"{"defaults":{"checkUpdates":false}}"#)).check_updates);
    // the command line wins over the config, --no-x over --x
    let cfg = cfg_of(r#"{"defaults":{"gma":true,"maxTexture":512,"tags":["fun","build","water"],"excludeWorkshop":["1"]}}"#);
    let s = resolve_settings(&args(&["--no-gma", "--optimize-textures", "--no-optimize-textures", "--keep-normals"]), &cfg);
    assert!(!s.gma && !s.optimize_textures && s.keep_normals);
    assert_eq!((s.max_texture, s.tags.clone(), s.exclude_workshop.clone()), (512, vec!["fun".to_string(), "build".to_string()], vec!["1".to_string()]), "two tags at most");
    let s = resolve_settings(&args(&["--max-texture", "12abc", "--threads", "-5", "--split-mb=x", "--exclude-workshop", "1, 2;3,,", "--tags", "scenic water movie"]), &cfg);
    assert_eq!((s.max_texture, s.threads, s.split_mb), (12, 0, 0), "parseInt: 12abc is 12, negatives and NaN keep the setting");
    assert_eq!(s.exclude_workshop, ["1", "2", "3"]);
    assert_eq!(s.tags, ["scenic", "water"]);
    assert_eq!(resolve_settings(&args(&["--max-texture", "0"]), &cfg).max_texture, 0, "0 = no cap");
}

#[test]
fn hand_edited_config_values_cannot_crash_the_start() {
    let s = resolve_settings(&args(&[]), &cfg_of(r#"{"defaults":{"tags":"fun","excludeWorkshop":"all","maxTexture":"big","threads":null}}"#));
    assert_eq!(s.tags, ["roleplay"], "a string instead of a list");
    assert!(s.exclude_workshop.is_empty());
    assert_eq!((s.max_texture, s.threads), (2048, 0));
    let s = resolve_settings(&args(&[]), &cfg_of(r#"{"defaults":[1,2]}"#));
    assert!(s.workshop);
    let s = resolve_settings(&args(&[]), &cfg_of(r#"{"defaults":{"tags":["nonsense"]}}"#));
    assert_eq!(s.tags, ["roleplay"]);
}

#[test]
fn presets_menu_eligibility_and_language() {
    let base = resolve_settings(&args(&[]), &Obj::default());
    assert_eq!((apply_preset(&base, "analyse").dry_run, apply_preset(&base, "extract").dry_run), (true, false));
    let p = apply_preset(&base, "publish");
    assert!(p.optimize_textures && p.compress_bsp && p.gma);
    let w = apply_preset(&Settings { gma: true, compress_bsp: true, ..base.clone() }, "watch");
    assert!(w.incremental && w.watch && !w.gma && !w.compress_bsp);
    assert!(apply_preset(&base, "update").incremental);
    assert!(wants_menu(&args(&["a.vmf"]), true), "drag & drop");
    assert!(!wants_menu(&args(&["a.vmf", "--gma"]), true), "scripted");
    assert!(!wants_menu(&args(&["a.vmf"]), false), "no terminal");
    assert!(wants_menu(&args(&["--lang", "fr", "--game", "g"]), true));
    assert!(!wants_menu(&args(&["a.vmf", "--out", "x"]), true));
    assert_eq!(pick_lang(&args(&["--lang", "FR"]), &cfg_of(r#"{"lang":"en"}"#)), "fr");
    assert_eq!(pick_lang(&args(&[]), &cfg_of(r#"{"lang":"en"}"#)), "en");
    assert_eq!(pick_lang(&args(&[]), &cfg_of(r#"{"lang":"FR"}"#)), "fr");
}

#[test]
fn read_config_tells_missing_or_empty_from_broken() {
    let tmp = Tmp::new("rc");
    let f = |text: &str| put(tmp.path(), &format!("rc-{}.json", text.len()), text);
    assert_eq!(read_config(&tmp.path().join("nowhere.json")), (Obj::default(), false));
    assert_eq!(read_config(&f("")), (Obj::default(), false));
    assert_eq!(read_config(&f("  \n")), (Obj::default(), false));
    let (c, broken) = read_config(&f(r#"{"lang":"fr"}"#));
    assert!(!broken && c.str("lang") == Some("fr"));
    for text in ["{ \"lang\": \"fr\", ", "null", "[]", "\"text\"", "42"] {
        assert!(read_config(&f(text)).1, "{text}");
    }
}

#[test]
fn config_keeps_unknown_keys_in_order_and_is_written_with_two_spaces() {
    let tmp = Tmp::new("cfgsave");
    let file = tmp.path().join("deep").join("config.json");
    let mut cfg = cfg_of(r#"{"zeta":{"a":[1,2.5]},"lang":"fr","defaults":{"mine":true,"maxTexture":512},"alpha":null}"#);
    remember_map(&mut cfg, "x.vmf");
    cfg.set("lang", J::from("en"));
    cfg.set("defaults", merged_defaults(&cfg).to_j());
    save_config(&cfg, &file);
    let text = std::fs::read_to_string(&file).unwrap();
    let keys: Vec<&str> = cfg.0.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["zeta", "lang", "defaults", "alpha", "recent"], "a key keeps its place, a new one goes last");
    assert!(text.starts_with("{\n  \"zeta\": {\n    \"a\": [\n      1,\n      2.5\n    ]\n  },\n  \"lang\": \"en\""), "{text}");
    assert!(!text.ends_with('\n'), "JSON.stringify does not end with a newline");
    assert!(!tmp.path().join("deep").join("config.json.tmp").exists());
    // the merged defaults: built-in keys first, then the unknown ones; the saved values win
    let d = merged_defaults(&cfg);
    let keys: Vec<&str> = d.0.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys[0], "optimizeTextures");
    assert_eq!(keys.last(), Some(&"mine"));
    assert_eq!(d.get("maxTexture").and_then(J::as_f64), Some(512.0));
    assert_eq!(read_config(&file).0, cfg_of(&text));
}

#[test]
fn a_broken_config_is_copied_aside() {
    let tmp = Tmp::new("broken");
    let file = put(tmp.path(), "config.json", "{ \"lang\": ");
    let copy = keep_broken_config(&file);
    assert!(copy.contains("config.json.broken-"), "{copy}");
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "{ \"lang\": ");
    assert_eq!(keep_broken_config(&tmp.path().join("gone.json")), "", "a copy that cannot be made is not reported");
}

fn touch_age(p: &Path, secs: u64) {
    let f = std::fs::OpenOptions::new().write(true).open(p).unwrap();
    f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(secs)).unwrap();
}

fn names(l: &[RecentMap]) -> Vec<String> {
    l.iter().map(|m| Path::new(&m.file).file_name().unwrap().to_string_lossy().into_owned()).collect()
}

#[test]
fn recent_maps_used_first_then_newest_siblings_then_compiled_maps() {
    let tmp = Tmp::new("recent");
    let dir = tmp.path().join("maps");
    let _a = put(&dir, "a.vmf", "");
    let b = put(&dir, "b.vmf", "");
    let c = put(&dir, "c.vmf", "");
    touch_age(&b, 86400);
    touch_age(&c, 3600);
    let mut cfg = Obj::default();
    let b_s = b.to_string_lossy().into_owned();
    remember_map(&mut cfg, &b_s);
    remember_map(&mut cfg, &dir.join("gone.vmf").to_string_lossy());
    remember_map(&mut cfg, &b_s);
    let recent: Vec<String> = match cfg.get("recent") {
        Some(J::Arr(a)) => a.iter().map(|x| Path::new(x.as_str().unwrap()).file_name().unwrap().to_string_lossy().into_owned()).collect(),
        _ => vec![],
    };
    assert_eq!(recent, ["b.vmf", "gone.vmf"]);
    assert_eq!(names(&recent_maps(&cfg, 9)), ["b.vmf", "a.vmf", "c.vmf"].map(String::from), "used first, then newest siblings");
    for i in 0..12 {
        remember_map(&mut cfg, &format!("m{i}.vmf"));
    }
    assert!(matches!(cfg.get("recent"), Some(J::Arr(a)) if a.len() == 10), "ten at most");

    // compiled maps of the game folder: 5 at most, not those whose VMF is listed
    let gp = tmp.path().join("gp");
    for i in 0..7u64 {
        touch_age(&put(&gp, &format!("maps/map{i}.bsp"), "BSP"), (i + 1) * 86400);
    }
    touch_age(&put(&gp, "maps/same.bsp", "BSP"), 43200);
    put(&gp, "maps/notes.txt", "x");
    put(&gp, "maps/graphs/g.bsp", "x");
    let vmf = put(&tmp.path().join("bspsrc"), "same.vmf", "").to_string_lossy().into_owned();
    let list = |game: Option<&Path>, recent: &[&str]| {
        let mut o = Obj::default();
        if let Some(g) = game {
            o.set("gamepath", J::from(g.to_string_lossy().into_owned()));
        }
        o.set("recent", J::Arr(recent.iter().map(|r| J::from(*r)).collect()));
        names(&recent_maps(&o, 9))
    };
    assert_eq!(list(Some(&gp), &[&vmf]), ["same.vmf", "map0.bsp", "map1.bsp", "map2.bsp", "map3.bsp", "map4.bsp"]);
    assert_eq!(list(Some(&gp), &[]), ["same.bsp", "map0.bsp", "map1.bsp", "map2.bsp", "map3.bsp"], "no history: the newest compiled maps");
    assert_eq!(list(None, &[&vmf]), ["same.vmf"], "without a game folder nothing changes");
    assert!(list(Some(&tmp.path().join("nogame")), &[]).is_empty());
}

#[test]
fn diff_missing_is_added_and_fixed() {
    let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(diff_missing(&l(&["a", "b"]), &l(&["b", "c", "d"])), (l(&["c", "d"]), l(&["a"])));
    assert_eq!(diff_missing(&[], &[]), (vec![], vec![]));
    assert_eq!(diff_missing(&l(&["a"]), &l(&["a"])), (vec![], vec![]));
}

#[test]
fn versions_compare_by_number_not_by_text() {
    assert!(is_newer("2.10.0", "2.9.1") && is_newer("3", "2.9") && is_newer("2.7.1", "2.7"));
    assert!(!is_newer("2.7.0", "2.7") && !is_newer("2.6.9", "2.7.0"));
    for ok in ["2", "2.7.0", "1.2.3.4"] {
        assert!(looks_like_version(ok), "{ok}");
    }
    for bad in ["", "v2.7", "2..7", "1.2.3.4.5", "2.7\n", "<script>"] {
        assert!(!looks_like_version(bad), "{bad:?}");
    }
}

#[test]
fn workshop_limit_is_strict() {
    assert_eq!(WORKSHOP_LIMIT, 4 * 1073741824);
    let sizes = [WORKSHOP_LIMIT, WORKSHOP_LIMIT + 1, 10];
    assert_eq!(too_big(&sizes, |s| *s, WORKSHOP_LIMIT), [WORKSHOP_LIMIT + 1]);
    assert_eq!(too_big(&sizes, |s| *s, 5).len(), 3);
}

fn jpeg(w: u16, h: u16) -> Vec<u8> {
    let mut v = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08];
    v.extend(h.to_be_bytes());
    v.extend(w.to_be_bytes());
    v.extend([0x01, 0x01, 0x11, 0x00]);
    v
}

#[test]
fn check_icon_missing_and_non_jpeg_are_fatal_a_wrong_size_only_warns() {
    let tmp = Tmp::new("icons");
    let t = T::new("en");
    let ok = put(tmp.path(), "i512.jpg", jpeg(512, 512));
    let small = put(tmp.path(), "i100.jpg", jpeg(100, 50));
    let fake = put(tmp.path(), "fake.jpg", "this is not an image");
    assert_eq!(check_icon(&ok, &t), None);
    assert!(check_icon(&tmp.path().join("nowhere.jpg"), &t).unwrap().fatal);
    assert!(check_icon(&fake, &t).unwrap().fatal);
    let p = check_icon(&small, &t).unwrap();
    assert!(!p.fatal && p.msg.contains("100x50"), "{}", p.msg);
}

// ---------- the compiled binary ----------

struct Session {
    tmp: Tmp,
    game: PathBuf,
    vmf: PathBuf,
    config: PathBuf,
}

const BIN: &str = env!("CARGO_BIN_EXE_mapscraper");

fn session() -> Session {
    let tmp = Tmp::new("cli");
    let game = tmp.path().join("steamapps/common/GarrysMod/garrysmod");
    put(&game, "materials/ok/floor.vmt", "\"LightmappedGeneric\"\n{\n\t\"$basetexture\" \"ok/floor\"\n}\n");
    put(&game, "materials/ok/floor.vtf", vec![7u8; 3000]);
    let world = block("world", &[("id", "1"), ("classname", "worldspawn")], &solid(5, &["MISSING/BRUSHMAT", "OK/FLOOR"]));
    let vmf = put(tmp.path(), "src/climap.vmf", world);
    let config = tmp.path().join("cfg/config.json");
    Session { tmp, game, vmf, config }
}

impl Session {
    fn run(&self, args: &[&str], input: &str) -> Output {
        let cwd = self.tmp.path().join("cwd");
        std::fs::create_dir_all(&cwd).unwrap();
        let mut child = Command::new(BIN)
            .args(args)
            .current_dir(&cwd)
            .env("MAPSCRAPER_CONFIG", &self.config)
            .env("MAPSCRAPER_OFFLINE", "1")
            .env("MAPSCRAPER_LANG", "en")
            .env("FORCE_COLOR", "0")
            .env("XDG_CACHE_HOME", self.tmp.path().join("cache"))
            .env("LOCALAPPDATA", self.tmp.path().join("cache"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        use std::io::Write;
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        child.wait_with_output().unwrap()
    }
    fn s(&self, p: &Path) -> String {
        p.to_string_lossy().into_owned()
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn version_line_and_invalid_map_error_the_ci_smoke_test_looks_for() {
    let s = session();
    let o = s.run(&["missing.vmf", "--no-wait"], "");
    let all = format!("{}{}", text(&o.stdout), text(&o.stderr));
    assert!(all.contains(&format!("Version: {}", env!("CARGO_PKG_VERSION"))), "{all}");
    assert!(all.contains("Invalid map file"), "{all}");
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o.stdout).contains("Made by SpySpaille"));
    assert!(text(&o.stdout).contains(r" |_|  |_|\__,_| .__/____/ \___|_|  \__,_| .__/ \___|_|"), "the banner");
}

#[test]
fn help_prints_the_usage_and_exits_0() {
    let s = session();
    let o = s.run(&["--help"], "");
    assert_eq!(o.status.code(), Some(0));
    let out = text(&o.stdout);
    assert!(out.contains("Usage: mapscraper") && out.contains(&s.config.to_string_lossy().into_owned()) && out.contains("fun, roleplay"), "{out}");
    for lang in ["en", "fr"] {
        assert!(text(&s.run(&["--help", "--lang", lang], "").stdout).contains("mapscraper --gma-from <"), "{lang}");
    }
}

#[test]
fn bad_arguments_exit_1_and_run_nothing() {
    let s = session();
    let vmf = s.s(&s.vmf);
    let bad = s.run(&["nonsense.txt"], "");
    assert_eq!(bad.status.code(), Some(1));
    assert!(text(&bad.stderr).contains("nonsense.txt"));
    let typo = s.run(&[&vmf, "--dryrun", "--no-wait"], ""); // used to run a full extraction instead of a dry run
    assert!(typo.status.code() == Some(1) && text(&typo.stderr).contains("--dryrun"), "{}", text(&typo.stderr));
    let watch_gma = s.run(&[&vmf, "--watch", "--gma", "--no-wait"], "");
    assert!(watch_gma.status.code() == Some(1) && text(&watch_gma.stderr).contains("--watch"));
    let json = s.run(&[&vmf, "--json"], "");
    assert!(json.status.code() == Some(1) && text(&json.stderr).contains("--json"));
    let two = s.run(&[&vmf, "other.vmf", "--no-wait"], "");
    assert!(two.status.code() == Some(1) && text(&two.stderr).contains("one map at a time") && text(&two.stderr).contains("other.vmf"));
    assert!(!s.tmp.path().join("cwd/climap").exists(), "nothing was run");
}

#[test]
fn json_is_written_with_its_folder_and_strict_gives_exit_code_2() {
    let s = session();
    let target = s.tmp.path().join("json_out/deep/result.json");
    let (vmf, game, t) = (s.s(&s.vmf), s.s(&s.game), s.s(&target));
    let o = s.run(&[&vmf, "--dry-run", "--json", &t, "--game", &game, "--no-wait", "--no-open", "--no-workshop"], "");
    assert_eq!(o.status.code(), Some(0), "{}{}", text(&o.stderr), text(&o.stdout));
    let j: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&target).unwrap()).unwrap();
    assert_eq!(j["mapname"], "climap");
    assert_eq!(j["dryRun"], true);
    assert!(j["reports"]["html"].as_str().unwrap().ends_with("climap_report.html"));
    assert!(std::fs::read_to_string(&target).unwrap().ends_with("}\n"));
    // MISSING/BRUSHMAT does not exist: --strict makes it an error code 2 (1 stays "error")
    let strict = s.run(&[&vmf, "--dry-run", "--strict", "--game", &game, "--no-wait", "--no-open", "--no-workshop"], "");
    assert_eq!(strict.status.code(), Some(2));
    assert!(text(&strict.stderr).contains("--strict: 1 missing file(s)"), "{}", text(&strict.stderr));
    assert!(text(&strict.stdout).contains("Analysis completed"));
}

#[test]
fn menu_with_piped_answers_french_output_reports_and_remembered_map() {
    let s = session();
    let (vmf, game) = (s.s(&s.vmf), s.s(&s.game));
    let cwd = s.tmp.path().join("cwd");
    // Extract (2), then type the path (no recent map yet)
    let first = s.run(&["--game", &game, "--lang", "fr", "--no-wait", "--no-workshop"], &format!("2\n{vmf}\n"));
    let out = text(&first.stdout);
    assert_eq!(first.status.code(), Some(0), "{}{out}", text(&first.stderr));
    assert!(out.contains("Que veux-tu faire ?") && out.contains("Extraction terminée"), "{out}");
    assert!(out.contains("utilisé par"), "{out}");
    assert!(cwd.join("climap/materials/ok/floor.vtf").exists());
    for f in ["climap_report.txt", "climap_report.html", "climap_state.json"] {
        assert!(cwd.join(f).exists(), "{f}");
    }
    let saved = cfg_of(&std::fs::read_to_string(&s.config).unwrap());
    assert_eq!(saved.str("lang"), Some("fr"));
    assert!(matches!(saved.get("recent"), Some(J::Arr(a)) if a.len() == 1));
    assert_eq!(saved.str("gamepath").map(Path::new), Some(Path::new(&game))); // as paths: the config keeps the platform's separators

    // Analyse, Enter = most recent map; language and game come from the config
    let second = s.run(&["--no-wait", "--no-workshop"], "1\n\nn\n");
    let out = text(&second.stdout);
    assert_eq!(second.status.code(), Some(0), "{}{out}", text(&second.stderr));
    assert!(out.contains("Quelle map ?") && out.contains("climap.vmf") && out.contains("Analyse terminée"), "{out}");

    let scripted = s.run(&[&vmf, "--dry-run", "--lang", "en", "--no-wait", "--no-workshop"], "");
    let out = text(&scripted.stdout);
    assert!(scripted.status.code() == Some(0) && out.contains("Analysis completed") && !out.contains("What do you want to do"), "{out}");
}

#[test]
fn closing_the_input_in_the_middle_of_the_menu_is_an_error() {
    let s = session();
    let game = s.s(&s.game);
    let o = s.run(&["--game", &game, "--no-wait"], "");
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o.stderr).contains("Input closed"), "{}", text(&o.stderr));
}

#[test]
fn an_unreadable_config_is_kept_as_a_copy_before_the_defaults_are_saved_over_it() {
    let s = session();
    let broken = "{ \"lang\": \"fr\", \"recent\": [\"x.vmf\"], ";
    put(s.config.parent().unwrap(), "config.json", broken);
    let (vmf, game) = (s.s(&s.vmf), s.s(&s.game));
    let args = [vmf.as_str(), "--dry-run", "--no-wait", "--no-open", "--no-workshop", "--game", &game, "--lang", "en"];
    let o = s.run(&args, "");
    assert_eq!(o.status.code(), Some(0), "{}{}", text(&o.stderr), text(&o.stdout));
    assert!(text(&o.stdout).contains("not a valid JSON object") && text(&o.stdout).contains("kept as"));
    let dir = s.config.parent().unwrap();
    let copies: Vec<_> = std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().starts_with("config.json.broken-")).collect();
    assert_eq!(copies.len(), 1);
    assert_eq!(std::fs::read_to_string(copies[0].path()).unwrap(), broken, "the user's text, untouched");
    assert!(cfg_of(&std::fs::read_to_string(&s.config).unwrap()).get("defaults").is_some(), "the config is valid again");
    let again = s.run(&args, "");
    assert!(!text(&again.stdout).contains("not a valid JSON"), "a valid file is left alone");
    put(dir, "config.json", "null"); // used to crash the start
    assert_eq!(s.run(&args, "").status.code(), Some(0));
}

#[test]
fn save_defaults_keeps_the_config_compatible() {
    let s = session();
    let (vmf, game) = (s.s(&s.vmf), s.s(&s.game));
    put(s.config.parent().unwrap(), "config.json", r#"{"mine":[1],"defaults":{"extra":"x"}}"#);
    let o = s.run(&[&vmf, "--dry-run", "--game", &game, "--no-wait", "--no-open", "--no-workshop", "--save-defaults", "--max-texture", "1024", "--tags", "fun,build,water"], "");
    assert_eq!(o.status.code(), Some(0), "{}", text(&o.stderr));
    let t = std::fs::read_to_string(&s.config).unwrap();
    let c = cfg_of(&t);
    assert_eq!(c.0[0].0, "mine");
    let d = match c.get("defaults") {
        Some(J::Obj(d)) => d.clone(),
        _ => panic!("defaults"),
    };
    let keys: Vec<&str> = d.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["optimizeTextures", "maxTexture", "keepNormals", "threads", "incremental", "allSkins", "compressBsp", "workshop", "fromWorkshop", "excludeWorkshop", "gma", "splitMb", "tags", "openReport", "checkUpdates"]);
    assert!(t.contains("\"maxTexture\": 1024") && t.contains("\"workshop\": false") && t.contains("      \"fun\",\n      \"build\""), "{t}");
}

#[test]
fn optimize_folder_and_gma_from() {
    let s = session();
    let dir = s.tmp.path().join("folder");
    put(&dir, "materials/a.vmt", "x");
    let o = s.run(&["--optimize", &s.s(&dir), "--no-wait"], "");
    let out = text(&o.stdout);
    assert_eq!(o.status.code(), Some(0), "{}{out}", text(&o.stderr));
    assert!(out.contains("Texture optimisation completed") && out.contains("_optimize_report.txt"), "{out}");
    assert!(PathBuf::from(format!("{}_optimize_report.txt", s.s(&dir))).exists());
    let gone = s.run(&["--optimize", &s.s(&s.tmp.path().join("nowhere")), "--no-wait"], "");
    assert_eq!(gone.status.code(), Some(1));
    assert!(text(&gone.stderr).contains("Folder not found"));
    // --gma-from needs the addon.json this tool wrote
    let missing = s.run(&["--gma-from", &s.s(&dir), "--no-wait"], "");
    assert_eq!(missing.status.code(), Some(1));
    put(&dir, "addon.json", r#"{"title":"T","tags":["fun"]}"#);
    put(&dir, "maps/m.bsp", "BSP");
    let ok = s.run(&["--gma-from", &s.s(&dir), "--no-wait"], "");
    assert_eq!(ok.status.code(), Some(0), "{}{}", text(&ok.stderr), text(&ok.stdout));
    assert!(text(&ok.stdout).contains("Workshop archive ready") && PathBuf::from(format!("{}.gma", s.s(&dir))).exists(), "{}", text(&ok.stdout));
}
