//! Windows Explorer integration: a right-click "Extract with MapScraper" entry on .vmf / .bsp files.
//! Per-user keys only (HKCU), nothing needs administrator rights and uninstall removes everything.
//! Goes through the `reg` command, like the JS version. Compiles everywhere; the functions refuse to run off Windows.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const BASE: &str = "HKCU\\Software\\Classes\\SystemFileAssociations";
const EXTENSIONS: [&str; 2] = [".vmf", ".bsp"];
const ENTRY: &str = "MapScraper";

pub struct RegResult {
    pub ok: bool,
    pub out: String,
}

pub struct Launch {
    pub exe: String,
    pub command: String,
}

/// Absolute path inside the Windows folder. A bare "reg" or "explorer.exe" is looked up in the current folder first, which
/// is the folder of the map when Explorer starts us: an archive downloaded next to a .vmf could plant its own reg.exe there.
pub fn system_path(parts: &[&str]) -> PathBuf {
    let root = ["SystemRoot", "windir"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty())).unwrap_or_else(|| "C:\\Windows".into());
    let mut p = PathBuf::from(root);
    p.extend(parts);
    p
}

/// Runs reg.exe (10 s limit). stdout and stderr are returned together, trimmed.
pub fn reg(args: &[&str]) -> RegResult {
    let mut cmd = Command::new(system_path(&["System32", "reg.exe"]));
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000); // CREATE_NO_WINDOW
    let Ok(mut child) = cmd.spawn() else { return RegResult { ok: false, out: String::new() } };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < Duration::from_secs(10) => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return RegResult { ok: false, out: String::new() };
            }
        }
    }
    match child.wait_with_output() {
        Ok(o) => RegResult { ok: o.status.success(), out: format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)).trim().to_string() },
        Err(_) => RegResult { ok: false, out: String::new() },
    }
}

/// Command line Explorer runs: this executable with the clicked file.
pub fn launch_command() -> Launch {
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    Launch { command: format!("\"{exe}\" \"%1\""), exe }
}

pub fn supported() -> bool {
    cfg!(windows)
}

pub fn install(label: &str, base: &str, launch: &Launch) -> Result<(), String> {
    if !supported() {
        return Err("windows only".into());
    }
    for ext in EXTENSIONS {
        let key = format!("{base}\\{ext}\\shell\\{ENTRY}");
        let command_key = format!("{key}\\command");
        let steps: [Vec<&str>; 3] = [
            vec!["add", &key, "/ve", "/d", label, "/f"],
            vec!["add", &key, "/v", "Icon", "/d", &launch.exe, "/f"],
            vec!["add", &command_key, "/ve", "/d", &launch.command, "/f"],
        ];
        for s in &steps {
            let r = reg(s);
            if !r.ok {
                return Err(if r.out.is_empty() { "reg add failed".into() } else { r.out });
            }
        }
    }
    Ok(())
}

pub fn uninstall(base: &str) -> Result<(), String> {
    if !supported() {
        return Err("windows only".into());
    }
    for ext in EXTENSIONS {
        reg(&["delete", &format!("{base}\\{ext}\\shell\\{ENTRY}"), "/f"]); // missing key = already removed
    }
    Ok(())
}

/// The command currently registered for .vmf files, or None.
pub fn installed_command(base: &str) -> Option<String> {
    if !supported() {
        return None;
    }
    let r = reg(&["query", &format!("{base}\\.vmf\\shell\\{ENTRY}\\command"), "/ve"]);
    if !r.ok {
        return None;
    }
    parse_reg_sz(&r.out)
}

/// The data of the first REG_SZ line of `reg query` output.
pub fn parse_reg_sz(out: &str) -> Option<String> {
    let re = regex::Regex::new(r"(?m)REG_SZ\s+(.+?)\s*$").ok()?;
    re.captures(out).map(|c| c[1].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reg_output_is_parsed() {
        assert_eq!(parse_reg_sz("HKEY\\x\\command\r\n    (Default)    REG_SZ    \"C:\\a b.exe\" \"%1\"\r\n").as_deref(), Some("\"C:\\a b.exe\" \"%1\""));
        assert_eq!(parse_reg_sz("nothing"), None);
    }

    #[test]
    fn refuses_off_windows() {
        if !supported() {
            assert_eq!(install("x", BASE, &launch_command()).unwrap_err(), "windows only");
            assert_eq!(uninstall(BASE).unwrap_err(), "windows only");
            assert_eq!(installed_command(BASE), None);
        }
    }

    #[test]
    fn system_path_is_absolute_under_the_windows_folder() {
        let p = system_path(&["System32", "reg.exe"]);
        assert!(p.ends_with(std::path::Path::new("System32").join("reg.exe")));
    }

    /// Throwaway registry key, like the JS test; only runs on Windows.
    #[test]
    fn installs_and_removes_the_entry() {
        if !supported() {
            return;
        }
        let base = format!("HKCU\\Software\\MapScraperSelfTest_{}", std::process::id());
        let launch = Launch { exe: "C:\\Program Files\\Map Scraper\\MapScraper.exe".into(), command: "\"C:\\Program Files\\Map Scraper\\MapScraper.exe\" \"%1\"".into() };
        assert_eq!(installed_command(&base), None);
        let r = install("Extraire avec MapScraper", &base, &launch);
        let got = installed_command(&base);
        let q = reg(&["query", &format!("{base}\\.bsp\\shell\\MapScraper"), "/ve"]);
        uninstall(&base).unwrap();
        reg(&["delete", &base, "/f"]);
        r.unwrap();
        assert_eq!(got.as_deref(), Some(launch.command.as_str()));
        assert!(q.out.contains("Extraire avec MapScraper"));
        assert_eq!(installed_command(&base), None);
    }
}
