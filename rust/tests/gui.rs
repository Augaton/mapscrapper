//! The graphical interface end to end: the real server on a free port of 127.0.0.1, spoken to with plain HTTP.

#[path = "common/scraper_fixtures.rs"]
mod fx;

use fx::*;
use mapscraper::gui::Gui;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

struct Session {
    tmp: Tmp,
    game: PathBuf,
    vmf: PathBuf,
    config: PathBuf,
    host: String,
    token: String,
    /// The address the program would open.
    url: String,
    server: Option<JoinHandle<()>>,
}

fn session(idle: Duration) -> Session {
    session_with(idle, None)
}

/// `announce`: the newest version the update check would have found.
fn session_with(idle: Duration, announce: Option<&str>) -> Session {
    let tmp = Tmp::new("gui");
    let game = tmp.path().join("steamapps/common/GarrysMod/garrysmod");
    put(&game, "materials/ok/floor.vmt", "\"LightmappedGeneric\"\n{\n\t\"$basetexture\" \"ok/floor\"\n}\n");
    put(&game, "materials/ok/floor.vtf", vec![7u8; 3000]);
    let world = block("world", &[("id", "1"), ("classname", "worldspawn")], &solid(5, &["MISSING/BRUSHMAT", "OK/FLOOR"]));
    let vmf = put(tmp.path(), "src/climap.vmf", world);
    let config = tmp.path().join("cfg/config.json");
    let gui = Gui::bind(config.clone(), "en", Some(&game.to_string_lossy()), "", idle).unwrap();
    gui.announce(announce.map(str::to_string));
    let (host, token, url) = (gui.host().to_string(), gui.token().to_string(), gui.url());
    let server = Some(std::thread::spawn(move || gui.serve()));
    Session { tmp, game, vmf, config, host, token, url, server }
}

/// (status, headers, body) of one request, the way a browser would send it.
fn http(host: &str, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (u16, String, String) {
    let mut s = TcpStream::connect(host).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).unwrap();
    s.write_all(body.as_bytes()).unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    (status, head.to_string(), body.to_string())
}

impl Session {
    fn api(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        let (status, _, text) = http(&self.host, method, path, &[("X-Token", &self.token), ("Content-Type", "application/json")], &body.to_string());
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    /// Waits for the job to end and returns its state.
    fn finished(&self) -> Value {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let (_, j) = self.api("GET", "/api/job", json!(null));
            if j["running"] == false {
                return j;
            }
            assert!(Instant::now() < deadline, "the job never ended");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn form(&self, over: Value) -> Value {
        let mut f = json!({
            "map": self.vmf.to_string_lossy(), "game": self.game.to_string_lossy(), "out": self.tmp.path().join("out/climap").to_string_lossy(),
            "dryRun": false, "materials": true, "models": true, "sounds": true, "others": true,
            "optimize": false, "compressBsp": false, "gma": false, "incremental": false,
        });
        for (k, v) in over.as_object().unwrap() {
            f[k] = v.clone();
        }
        f
    }

    fn quit(&mut self) {
        let (status, _) = self.api("POST", "/api/quit", json!({}));
        assert_eq!(status, 200);
        self.server.take().unwrap().join().unwrap();
    }
}

#[test]
fn the_page_is_served_and_the_api_is_closed_to_everything_else() {
    let mut s = session(Duration::from_secs(600));
    let (status, head, page) = http(&s.host, "GET", "/", &[], "");
    assert_eq!(status, 200);
    assert!(page.contains("<title>MapScraper</title>") && !page.contains("__NONCE__"));
    let nonce = head.split("nonce-").nth(1).and_then(|r| r.split('\'').next()).unwrap().to_string();
    assert!(page.contains(&format!("nonce=\"{nonce}\"")), "the page carries the nonce of its CSP");
    assert!(head.contains("default-src 'none'") && head.contains("frame-ancestors 'none'"));

    // another Host name (DNS rebinding) never gets anything, not even the page
    let mut rebound = TcpStream::connect(&s.host).unwrap();
    rebound.write_all(b"GET / HTTP/1.1\r\nHost: evil.example\r\nConnection: close\r\n\r\n").unwrap();
    let mut answer = String::new();
    rebound.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 403"), "{answer}");

    // the API needs the token, and a page of another site is refused even with it
    assert_eq!(http(&s.host, "GET", "/api/state", &[], "").0, 403);
    assert_eq!(http(&s.host, "GET", "/api/state", &[("X-Token", "nope")], "").0, 403);
    assert_eq!(http(&s.host, "POST", "/api/quit", &[], "{}").0, 403, "and it did not quit");
    assert_eq!(http(&s.host, "GET", "/api/state", &[("X-Token", &s.token), ("Origin", "http://evil.example")], "").0, 403);
    assert_eq!(http(&s.host, "GET", "/other", &[], "").0, 404);

    let (status, state) = s.api("GET", "/api/state", json!(null));
    assert_eq!(status, 200);
    assert_eq!(state["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(state["lang"], "en");
    assert_eq!(state["t"]["gui.start"], "Start");
    assert!(state["t"]["ask.optimize"].as_str().unwrap().contains("2048"), "the texts are filled in");
    assert_eq!(state["presets"]["analyse"]["dryRun"], true);
    assert!(state["validTags"].as_array().unwrap().contains(&json!("fun")), "the page draws its tag buttons from the workshop's list: {state}");
    assert_eq!((state["presets"]["publish"]["gma"].clone(), state["presets"]["extract"]["gma"].clone()), (json!(true), json!(false)));
    assert_eq!(Path::new(state["game"].as_str().unwrap()), s.game, "the game folder given is the one shown");
    assert_eq!(s.api("POST", "/api/open", json!({ "what": "report" })).0, 404, "nothing to open before a result");
    s.quit();
}

#[test]
fn a_map_is_checked_before_it_is_run() {
    let mut s = session(Duration::from_secs(600));
    let (_, bad) = s.api("POST", "/api/map", json!({ "path": s.tmp.path().join("nothing.vmf").to_string_lossy() }));
    assert!(bad["error"].as_str().unwrap().contains("Invalid file"), "{bad}");
    let (_, good) = s.api("POST", "/api/map", json!({ "path": s.vmf.to_string_lossy() }));
    assert_eq!((good["ok"].clone(), good["key"].clone(), good["bsp"].clone()), (json!(true), json!("climap"), json!(false)));

    let (status, e) = s.api("POST", "/api/run", s.form(json!({ "map": "missing.vmf" })));
    assert!(status == 400 && e["error"].as_str().unwrap().contains("Invalid file"), "{e}");
    let (status, e) = s.api("POST", "/api/run", s.form(json!({ "game": s.tmp.path().to_string_lossy() })));
    assert!(status == 400 && e["error"].as_str().unwrap().contains("Invalid path"), "{e}");
    let (status, e) = s.api("POST", "/api/run", s.form(json!({ "materials": false, "models": false, "sounds": false, "others": false })));
    assert!(status == 400 && e["error"].as_str().unwrap().contains("at least one"), "{e}");
    let (status, e) = s.api("POST", "/api/run", s.form(json!({ "gma": true, "icon": s.tmp.path().join("no.jpg").to_string_lossy() })));
    assert!(status == 400 && e["error"].as_str().unwrap().contains("Icon not found"), "{e}");
    assert!(!s.tmp.path().join("out").exists(), "nothing was started");
    s.quit();
}

#[test]
fn an_analysis_then_an_extraction_then_a_gma_run_like_the_console() {
    let mut s = session(Duration::from_secs(600));

    let (status, _) = s.api("POST", "/api/run", s.form(json!({ "dryRun": true })));
    assert_eq!(status, 202);
    let job = s.finished();
    assert_eq!(job["error"], Value::Null, "{job}");
    assert!(job["log"].as_str().unwrap().contains("Analysis completed"), "{}", job["log"]);
    assert!(!job["phase"].as_str().unwrap().is_empty(), "the page is told the last step: {job}");
    assert_eq!((job["outcome"]["dryRun"].clone(), job["outcome"]["missing"].clone(), job["outcome"]["mapname"].clone()), (json!(true), json!(1), json!("climap")));
    assert_eq!(job["outcome"]["files"], json!(2), "the result card counts the files: {job}");
    assert!(job["outcome"]["size"].as_str().unwrap().ends_with(" KB"), "and gives their size as the console writes it: {job}");
    assert!(!s.tmp.path().join("out/climap/materials").exists(), "an analysis copies nothing");

    let (status, _) = s.api("POST", "/api/run", s.form(json!({})));
    assert_eq!(status, 202);
    let job = s.finished();
    assert!(job["log"].as_str().unwrap().contains("Extraction completed"), "{}", job["log"]);
    assert!(s.tmp.path().join("out/climap/materials/ok/floor.vtf").exists());
    assert_eq!(job["outcome"]["dryRun"], false);

    let (status, _) = s.api("POST", "/api/run", s.form(json!({ "gma": true, "title": "My map", "description": "Hello", "tags": "fun", "incremental": true })));
    assert_eq!(status, 202);
    let job = s.finished();
    assert_eq!(job["error"], Value::Null, "{job}");
    let log = job["log"].as_str().unwrap();
    let tool = if cfg!(windows) { "gmpublish.exe" } else { "gmpublish_linux" };
    assert!(log.contains(&format!("{tool}\" create -icon")) && log.contains(&format!("{tool}\" update -id")), "{log}");

    // what the console remembers after a run, the interface remembers too
    let (_, state) = s.api("GET", "/api/state", json!(null));
    assert_eq!(state["recent"][0]["name"], "climap.vmf");
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&s.config).unwrap()).unwrap();
    assert_eq!(Path::new(saved["gamepath"].as_str().unwrap()), s.game);
    assert_eq!((saved["publish"]["climap"]["title"].clone(), saved["publish"]["climap"]["description"].clone()), (json!("My map"), json!("Hello")));
    assert_eq!(saved["defaults"]["tags"], json!(["fun"]));
    let (_, known) = s.api("POST", "/api/map", json!({ "path": s.vmf.to_string_lossy() }));
    assert_eq!(known["publish"]["title"], "My map", "the next time, the page is filled in");
    s.quit();
}

#[test]
fn the_folder_browser_lists_folders_then_maps_and_nothing_else() {
    let mut s = session(Duration::from_secs(600));
    put(&s.tmp.path().join("src"), "notes.txt", "x");
    put(&s.tmp.path().join("src"), "a_compiled.BSP", "BSP");
    put(&s.tmp.path().join("src"), "sub/inner.vmf", "");
    put(&s.tmp.path().join("src"), ".hidden/x.vmf", "");
    let dir = s.tmp.path().join("src");
    let (_, l) = s.api("POST", "/api/ls", json!({ "dir": dir.to_string_lossy() }));
    let names: Vec<(&str, bool)> = l["entries"].as_array().unwrap().iter().map(|e| (e["name"].as_str().unwrap(), e["dir"].as_bool().unwrap())).collect();
    assert_eq!(names, [("sub", true), ("a_compiled.BSP", false), ("climap.vmf", false)]);
    assert_eq!(Path::new(l["up"].as_str().unwrap()), s.tmp.path());
    let inner = l["entries"][0]["path"].as_str().unwrap();
    assert_eq!(Path::new(inner), dir.join("sub"));
    let (_, l) = s.api("POST", "/api/ls", json!({ "dir": dir.join("nowhere").to_string_lossy() }));
    assert!(l["error"].is_string() && l["entries"].as_array().unwrap().is_empty());
    s.quit();
}

#[test]
fn the_program_ends_by_itself_when_the_page_is_gone() {
    let mut s = session(Duration::from_millis(300));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !s.server.as_ref().unwrap().is_finished() {
        assert!(Instant::now() < deadline, "it never ended");
        std::thread::sleep(Duration::from_millis(50));
    }
    s.server.take().unwrap().join().unwrap();
}

#[test]
fn the_language_can_be_switched_and_is_remembered() {
    let mut s = session(Duration::from_secs(600));
    assert_eq!(s.api("POST", "/api/lang", json!({ "lang": "de" })).0, 400, "only the languages the program has");
    assert_eq!(s.api("POST", "/api/lang", json!({ "lang": "fr" })).0, 200);
    let (_, state) = s.api("GET", "/api/state", json!(null));
    assert_eq!((state["lang"].clone(), state["t"]["gui.start"].clone()), (json!("fr"), json!("Lancer")));
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&s.config).unwrap()).unwrap();
    assert_eq!(saved["lang"], "fr", "the console starts in it too");
    // the messages of a run follow
    let (status, _) = s.api("POST", "/api/run", s.form(json!({ "dryRun": true })));
    assert_eq!(status, 202);
    let job = s.finished();
    assert!(job["log"].as_str().unwrap().contains("Analyse terminée"), "{}", job["log"]);
    s.quit();
}

#[test]
fn a_newer_version_is_announced_and_an_older_one_is_not() {
    let mut newer = session_with(Duration::from_secs(600), Some("99.0.0"));
    let (_, job) = newer.api("GET", "/api/job", json!(null));
    assert_eq!(job["update"]["version"], "99.0.0");
    assert!(job["update"]["url"].as_str().unwrap().starts_with("https://github.com/"));
    newer.quit();
    let mut older = session_with(Duration::from_secs(600), Some("0.0.1"));
    let (_, job) = older.api("GET", "/api/job", json!(null));
    assert_eq!(job["update"], Value::Null);
    older.quit();
}

#[test]
fn the_token_reaches_the_page_only_through_the_code_of_the_opened_address_and_only_once() {
    let mut s = session(Duration::from_secs(600));
    let code = s.url.split("?c=").nth(1).unwrap().to_string();
    assert!(!s.url.contains(&s.token), "the address does not carry the token: a process list would show it");
    let holds = |page: &str| page.contains(&format!("content=\"{}\"", s.token));
    assert!(!holds(&http(&s.host, "GET", "/", &[], "").2), "no code, no token");
    assert!(!holds(&http(&s.host, "GET", "/?c=wrong", &[], "").2), "a wrong code, no token");
    assert!(holds(&http(&s.host, "GET", &format!("/?c={code}"), &[], "").2), "the code of the address gives it");
    assert!(!holds(&http(&s.host, "GET", &format!("/?c={code}"), &[], "").2), "and only once");
    s.quit();
}

#[test]
fn an_unreadable_config_is_kept_before_it_is_saved_over() {
    let mut s = session(Duration::from_secs(600));
    let broken = "{ \"lang\":\"fr\", \"recent\":[\"/x\",], }";
    let copies = |s: &Session| std::fs::read_dir(s.config.parent().unwrap()).unwrap().filter_map(Result::ok).filter(|e| e.file_name().to_string_lossy().contains(".broken-")).count();
    std::fs::create_dir_all(s.config.parent().unwrap()).unwrap();

    std::fs::write(&s.config, broken).unwrap();
    assert_eq!(s.api("POST", "/api/lang", json!({ "lang": "en" })).0, 200);
    assert_eq!(copies(&s), 1, "the language switch kept what was there");
    let kept = std::fs::read_dir(s.config.parent().unwrap()).unwrap().filter_map(Result::ok).find(|e| e.file_name().to_string_lossy().contains(".broken-")).unwrap();
    assert_eq!(std::fs::read_to_string(kept.path()).unwrap(), broken);

    std::thread::sleep(Duration::from_millis(5)); // the copy is named after the millisecond
    std::fs::write(&s.config, broken).unwrap();
    assert_eq!(s.api("POST", "/api/run", s.form(json!({ "dryRun": true }))).0, 202);
    let job = s.finished();
    assert_eq!(copies(&s), 2, "so did a run");
    assert!(job["log"].as_str().unwrap().contains("not a valid JSON object"), "and says so: {}", job["log"]);
    s.quit();
}

#[test]
fn the_workshop_fields_count_only_when_a_gma_is_built() {
    let mut s = session(Duration::from_secs(600));
    // left over from another map and hidden by the page: no title, no failing icon check
    let (status, e) = s.api("POST", "/api/run", s.form(json!({ "title": "Leftover", "description": "Old text", "tags": "fun", "icon": s.tmp.path().join("gone.jpg").to_string_lossy() })));
    assert_eq!(status, 202, "{e}");
    let job = s.finished();
    assert_eq!(job["error"], Value::Null, "{job}");
    let addon = std::fs::read_to_string(s.tmp.path().join("out/climap/addon.json")).unwrap();
    assert!(!addon.contains("Leftover") && !addon.contains("Old text"), "{addon}");
    s.quit();
}

#[test]
fn a_request_sent_a_byte_at_a_time_does_not_keep_the_connection() {
    let mut s = session(Duration::from_secs(600));
    let mut c = TcpStream::connect(&s.host).unwrap();
    let mut closed = false;
    for _ in 0..10 {
        std::thread::sleep(Duration::from_secs(1));
        if c.write_all(b"G").is_err() {
            closed = true;
            break;
        }
    }
    assert!(closed, "the server gave up on a request that never completes");
    assert_eq!(s.api("GET", "/api/state", json!(null)).0, 200, "and still serves");
    s.quit();
}

#[test]
fn the_console_is_released_only_once_the_page_has_asked_for_something() {
    let tmp = Tmp::new("guiopen");
    let gui = Gui::bind(tmp.path().join("cfg/config.json"), "en", None, "", Duration::from_secs(600)).unwrap();
    let (host, token) = (gui.host().to_string(), gui.token().to_string());
    let opened = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = opened.clone();
    let server = std::thread::spawn(move || gui.serve_with(move || flag.store(true, std::sync::atomic::Ordering::SeqCst)));
    http(&host, "GET", "/", &[], "");
    std::thread::sleep(Duration::from_millis(200));
    assert!(!opened.load(std::sync::atomic::Ordering::SeqCst), "the page alone is not the page being used");
    assert_eq!(http(&host, "GET", "/api/state", &[("X-Token", &token)], "").0, 200);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !opened.load(std::sync::atomic::Ordering::SeqCst) {
        assert!(Instant::now() < deadline, "never told");
        std::thread::sleep(Duration::from_millis(25));
    }
    http(&host, "POST", "/api/quit", &[("X-Token", &token)], "{}");
    server.join().unwrap();
}
