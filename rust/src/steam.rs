//! Finds the Garry's Mod "garrysmod" folder through Steam (registry + libraryfolders.vdf), so the user is not asked for it.

use crate::kv;
use crate::winshell;
use std::path::{Path, PathBuf};

fn is_dir(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_dir())
}

/// `path.resolve`: absolute, relative to the current folder.
fn resolve(p: &Path) -> PathBuf {
    std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf())
}

fn reg_value(key: &str, name: &str) -> Option<String> {
    if !cfg!(windows) {
        return None;
    }
    let r = winshell::reg(&["query", key, "/v", name]);
    if !r.ok {
        return None;
    }
    let re = regex::Regex::new(&format!(r"(?im)^\s*{}\s+REG_\w+\s+(.+?)\s*$", regex::escape(name))).ok()?;
    re.captures(&r.out).map(|c| c[1].to_string())
}

fn env(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.is_empty())
}

/// Steam installation folders worth looking at.
pub fn steam_roots() -> Vec<PathBuf> {
    let home = env("HOME").map(PathBuf::from);
    let candidates = [
        reg_value("HKCU\\Software\\Valve\\Steam", "SteamPath").map(PathBuf::from),
        reg_value("HKLM\\SOFTWARE\\WOW6432Node\\Valve\\Steam", "InstallPath").map(PathBuf::from),
        env("ProgramFiles(x86)").map(|p| Path::new(&p).join("Steam")),
        env("ProgramFiles").map(|p| Path::new(&p).join("Steam")),
        home.as_ref().map(|h| h.join(".steam").join("steam")),
        home.as_ref().map(|h| h.join(".local").join("share").join("Steam")),
    ];
    let mut roots: Vec<PathBuf> = Vec::new();
    for p in candidates.into_iter().flatten() {
        let p = resolve(&p);
        if !roots.contains(&p) {
            roots.push(p);
        }
    }
    roots.retain(|p| is_dir(p));
    roots
}

/// Library folders listed in steamapps/libraryfolders.vdf (old and new layouts).
pub fn parse_library_folders(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(nodes) = kv::parse(text) else { return out };
    kv::walk(&nodes, &mut |n| {
        if n.children.is_some() || n.value.is_empty() {
            return;
        }
        if n.key == "path" || (!n.key.is_empty() && n.key.bytes().all(|b| b.is_ascii_digit())) {
            out.push(n.value.replace("\\\\", "\\"));
        }
    });
    out
}

/// Absolute path of .../GarrysMod/garrysmod, looked up under the given Steam roots.
pub fn detect_game_path(roots: &[PathBuf]) -> Option<PathBuf> {
    let mut libs: Vec<PathBuf> = Vec::new();
    for root in roots {
        libs.push(resolve(root));
        if let Ok(b) = std::fs::read(root.join("steamapps").join("libraryfolders.vdf")) {
            libs.extend(parse_library_folders(&String::from_utf8_lossy(&b)).iter().map(|l| resolve(Path::new(l))));
        }
    }
    let mut seen: Vec<&PathBuf> = Vec::new();
    for lib in &libs {
        if seen.contains(&lib) {
            continue;
        }
        seen.push(lib);
        let game = lib.join("steamapps").join("common").join("GarrysMod").join("garrysmod");
        if is_dir(&game.join("materials")) {
            return Some(game);
        }
    }
    None
}

/// `detect_game_path` over the Steam folders found on this machine.
pub fn detect_game_path_auto() -> Option<PathBuf> {
    detect_game_path(&steam_roots())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ms_steam_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn finds_garrysmod_through_libraryfolders() {
        let root = tmp("lib");
        let lib = root.join("lib2");
        let steam = root.join("Steam");
        std::fs::create_dir_all(lib.join("steamapps/common/GarrysMod/garrysmod/materials")).unwrap();
        std::fs::create_dir_all(steam.join("steamapps")).unwrap();
        let esc = |p: &Path| p.to_string_lossy().replace('\\', "\\\\");
        let vdf = format!("\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t\t\"apps\" {{ \"4000\" \"123\" }}\n\t}}\n}}\n", esc(&steam), esc(&lib));
        std::fs::write(steam.join("steamapps/libraryfolders.vdf"), vdf).unwrap();
        assert!(parse_library_folders("\"LibraryFolders\" { \"TimeNextStatsReport\" \"1\" \"1\" \"D:\\\\Games\" }").contains(&"D:\\Games".to_string()));
        assert_eq!(detect_game_path(&[steam]), Some(lib.join("steamapps/common/GarrysMod/garrysmod")));
        assert_eq!(detect_game_path(&[root.join("nowhere")]), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn library_parser_survives_garbage() {
        let _ = parse_library_folders("\"a\" {"); // unbalanced: an error inside the parser must not escape
        assert!(parse_library_folders("").is_empty());
    }
}
