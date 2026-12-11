//! Ports of the report tests of test/ux.js (text and HTML reports, the CSP of the HTML report).

use mapscraper::i18n::T;
use mapscraper::optimize::{Converted, OptimizeResult, Skipped};
use mapscraper::publish::{Archive, BuildResult};
use mapscraper::report::*;
use mapscraper::scraper::*;
use mapscraper::ui::make_fmt;
use sha2::{Digest, Sha256};

fn run_summary() -> Summary {
    let entity = EntityRef { cls: "prop_static".into(), id: "77".into(), origin: "1 2 3".into(), name: String::new(), file: None };
    Summary {
        mapname: "uxmap".into(),
        output_dir: std::env::temp_dir().join("report_test_out").to_string_lossy().into_owned(),
        search_paths: vec![],
        vpk_files: vec![],
        stats: Stats::default(),
        bytes: Bytes::default(),
        largest: vec![],
        dry_run: false,
        incremental: false,
        plan: PlanInfo { files: 0, bytes: 0, write_files: 0, write_bytes: 0, kept_files: 0, free: None },
        diff: None,
        big_textures: vec![],
        normal_maps: vec![],
        packed: vec![],
        not_gma_allowed: vec![],
        bsp: None,
        bsp_compression: None,
        missing: vec!["materials/models/props/ghost.vmt".into()],
        missing_refs: vec![("materials/models/props/ghost.vmt".into(), vec![ChainRef::Text("models/props/broken.mdl".into()), ChainRef::Entity(entity)])],
        unresolved_refs: vec![],
        stock: vec![],
        workshop_missing: vec![],
        workshop_providers: vec![],
        workshop: WorkshopSummary::default(),
        incomplete_models: vec![],
        unsafe_paths: vec![],
        unresolved: Unresolved::default(),
        warnings: vec![],
        notes: vec![],
        ms: 1500,
        timings: vec![],
        referenced: Referenced::default(),
    }
}

fn extras<'a>(lang: &str, opt: Option<&'a OptimizeResult>, gma: Option<&'a BuildResult>) -> Extras<'a> {
    Extras { opt_res: opt, gma_res: gma, t: T::new(lang), fmt: make_fmt(lang), version: "0.0.0" }
}

/// Text between `<script>` and `</script>` (the report has exactly one).
fn script_of(html: &str) -> &str {
    let a = html.find("<script>").unwrap() + "<script>".len();
    &html[a..html[a..].find("</script>").unwrap() + a]
}

/// The HTML without its `<style>` and `<script>` blocks.
fn body_of(html: &str) -> String {
    let mut s = html.to_string();
    for (open, close) in [("<style>", "</style>"), ("<script>", "</script>")] {
        while let Some(a) = s.find(open) {
            let b = s[a..].find(close).map_or(s.len(), |b| a + b + close.len());
            s.replace_range(a..b, "");
        }
    }
    s
}

#[test]
fn text_and_html_reports_both_languages_escaping_working_script() {
    for lang in ["en", "fr"] {
        let mut r = run_summary();
        r.warnings = vec!["<script>alert(1)</script>".into()];
        r.diff = Some(Diff { added: vec!["a".into()], removed: vec![], changed: vec![], added_bytes: 5, removed_bytes: 0 });
        let e = extras(lang, None, None);
        let (txt, html) = (text_report(&r, &e), html_report(&r, &e));
        assert!(txt.contains("materials/models/props/ghost.vmt") && txt.contains("<- models/props/broken.mdl  <-  prop_static #77"), "{txt}");
        assert!(txt.contains(&e.t.t("rep.diff", &[])) && txt.contains("+ a"));
        assert!(html.starts_with("<!doctype html>") && html.contains(&format!("lang=\"{lang}\"")));
        assert!(html.contains("id=\"missing\"") && html.contains("data-copy=\"1 2 3\"") && html.contains("prop_static #77"));
        assert!(!html.contains("<script>alert(1)") && html.contains("&lt;script&gt;alert(1)"), "escaped");
        // no unfilled {placeholder}
        let body = body_of(&html);
        assert!(!body.split('{').skip(1).any(|p| p.split('}').next().is_some_and(|w| p.contains('}') && !w.is_empty() && w.chars().all(|c| c.is_ascii_alphabetic()))), "unfilled placeholder");
        assert!(script_of(&html).contains("addEventListener"));
    }
}

#[test]
fn html_report_csp_lets_exactly_its_own_script_run() {
    let mut r = run_summary();
    r.warnings = vec!["<img src=x onerror=alert(1)>".into()];
    let html = html_report(&r, &extras("en", None, None));
    let marker = "<meta http-equiv=\"Content-Security-Policy\" content=\"";
    let a = html.find(marker).unwrap();
    let csp = &html[a + marker.len()..a + marker.len() + html[a + marker.len()..].find('"').unwrap()];
    assert!(a < html.find("<script>").unwrap() && a < html.find("<style>").unwrap(), "a CSP before any script or style");
    assert!(csp.starts_with("default-src 'none';") && csp.contains("base-uri 'none'") && csp.contains("form-action 'none'"));
    assert!(!csp.contains("unsafe-eval") && !csp.contains('*') && !csp.contains("http"), "no way around the script hash");
    assert_eq!(html.matches("<script").count(), 1, "one script only");
    // What a browser computes: base64(sha256(script text)).
    let digest = Sha256::digest(script_of(&html).as_bytes());
    let b64 = {
        const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut o = String::new();
        for c in digest.chunks(3) {
            let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
            for (i, sh) in [18, 12, 6, 0].iter().enumerate() {
                o.push(if i <= c.len() { A[(n >> sh) as usize & 63] as char } else { '=' });
            }
        }
        o
    };
    assert!(csp.contains(&format!("script-src 'sha256-{b64}';")), "the hash is the one of the script text");
    assert!(!script_of(&html).contains('\r'), "a CR would be normalised by the HTML parser and break the hash");
    let body = body_of(&html).to_lowercase();
    assert!(!body.contains("javascript:") && !body.contains(" onerror=\"") && !body.contains(" onclick"), "no inline handler");
    for tag in ["<link", "<img", "<iframe", "<frame", "<object", "<embed", "<form", "<base"] {
        assert!(!body.contains(tag), "nothing to load: {tag}");
    }
    let css = &html[html.find("<style>").unwrap()..html.find("</style>").unwrap()];
    assert!(!css.contains("url(") && !css.contains("@import"), "the CSS loads nothing");
}

#[test]
fn optimisation_and_archive_sections() {
    let opt = OptimizeResult {
        converted: vec![Converted { rel: "materials/a.vtf".into(), before: 5_242_880, after: 1_048_576, from: "DXT5".into(), to: "DXT1".into() }],
        skipped: vec![Skipped { rel: "materials/b.vtf".into(), reason: "small".into(), size: 100 }],
        before: 5_242_980,
        after: 1_048_676,
        saved: 4_194_304,
        ..Default::default()
    };
    let gma = BuildResult { archives: vec![Archive { file: "/x/out.gma".into(), size: 2048, count: 3 }], rejected: vec![] };
    let e = extras("en", Some(&opt), Some(&gma));
    let txt = text_report(&run_summary(), &e);
    assert!(txt.contains("5.0 MB ->     1.0 MB  materials/a.vtf  (DXT5 -> DXT1)"), "{txt}");
    assert!(txt.contains("    2.0 KB  3 files  /x/out.gma"), "{txt}");
    let html = html_report(&run_summary(), &e);
    assert!(html.contains("id=\"optimisation\"") && html.contains("id=\"archives\"") && html.contains("-4.0 MB"));
}

#[test]
fn write_reports_returns_both_paths() {
    let dir = std::env::temp_dir().join(format!("report_write_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut r = run_summary();
    r.output_dir = dir.join("out").to_string_lossy().into_owned();
    let p = write_reports(&r, &extras("en", None, None)).unwrap();
    assert_eq!(p.txt, dir.join("out_report.txt"));
    assert_eq!(p.html, dir.join("out_report.html"));
    assert!(std::fs::read_to_string(&p.txt).unwrap().starts_with("MapScraper report: uxmap"));
    assert!(std::fs::read_to_string(&p.html).unwrap().starts_with("<!doctype html>"));
    let _ = std::fs::remove_dir_all(&dir);
}
