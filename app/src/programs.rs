//! Reads installed programs from the Windows Registry and launches their uninstallers.
use crate::scan::wide;
use kit::Lang;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Security::*;
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::SHLoadIndirectString;
use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId, SW_HIDE};
use winreg::enums::*;
use winreg::RegKey;

const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
const UNINSTALL32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";
const STORE: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Source {
    Machine,
    User,
    Store,
}

#[derive(Clone, Debug)]
pub struct Program {
    pub name: String,
    pub publisher: String,
    pub version: String,
    pub date: String,
    pub location: Option<String>,
    pub uninstall: String,
    pub source: Source,
    pub key: String,
    pub size: u64,
    pub measured: bool,
}

impl Program {
    pub fn origin(&self, lang: Lang) -> &'static str {
        match self.source {
            Source::Machine => lang.t("Installed for all users", "Für alle Benutzer installiert"),
            Source::User => lang.t("Installed only for you", "Nur für dich installiert"),
            Source::Store => "Microsoft Store",
        }
    }
    pub fn registry(&self) -> String {
        format!("{}\\{}", if self.source == Source::Machine { "HKLM" } else { "HKCU" }, self.key)
    }
    pub fn still_there(&self) -> bool {
        let hive = if self.source == Source::Machine { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER };
        RegKey::predef(hive).open_subkey_with_flags(&self.key, KEY_READ | KEY_WOW64_64KEY).is_ok()
    }
}

pub fn load() -> Vec<Program> {
    let mut v = vec![];
    for (hive, path, source) in [
        (HKEY_LOCAL_MACHINE, UNINSTALL, Source::Machine),
        (HKEY_LOCAL_MACHINE, UNINSTALL32, Source::Machine),
        (HKEY_CURRENT_USER, UNINSTALL, Source::User),
    ] {
        let Ok(k) = RegKey::predef(hive).open_subkey_with_flags(path, KEY_READ | KEY_WOW64_64KEY) else { continue };
        for id in k.enum_keys().flatten() {
            if let Some(p) = k.open_subkey(&id).ok().and_then(|s| classic(&s, id, path, source)) {
                v.push(p);
            }
        }
    }
    if let Ok(k) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(STORE) {
        for id in k.enum_keys().flatten() {
            if let Some(p) = k.open_subkey(&id).ok().and_then(|s| store(&s, id)) {
                v.push(p);
            }
        }
    }
    v.sort_by_key(|p| p.name.to_lowercase());
    v
}

fn classic(k: &RegKey, id: String, base: &str, source: Source) -> Option<Program> {
    let s = |n: &str| k.get_value::<String, _>(n).unwrap_or_default().trim().trim_matches('\0').to_string();
    let n = |n: &str| k.get_value::<u32, _>(n).unwrap_or(0);
    let name = s("DisplayName");
    if name.is_empty() || n("SystemComponent") == 1 || !s("ParentKeyName").is_empty() {
        return None;
    }
    let uninstall = if n("WindowsInstaller") == 1 && id.starts_with('{') { format!("MsiExec.exe /X{id}") } else { expand(&s("UninstallString")) };
    if uninstall.is_empty() {
        return None;
    }
    let clean = |p: String| expand(&p).trim().trim_matches('"').trim_end_matches('\\').to_string();
    let mut location = Some(clean(s("InstallLocation"))).filter(|p| usable(p));
    if location.is_none() {
        // No install location stored: infer it from the icon or uninstaller path.
        let icon = s("DisplayIcon");
        let icon = icon.rsplit_once(',').map_or(icon.as_str(), |x| x.0).to_string();
        location = [clean(icon), split(&uninstall).0]
            .iter()
            .filter_map(|p| Path::new(p).parent().map(|p| p.to_string_lossy().into_owned()))
            .find(|p| usable(p));
    }
    let d = s("InstallDate");
    let date = if d.len() == 8 && d.is_ascii() { format!("{}.{}.{}", &d[6..8], &d[4..6], &d[..4]) } else { String::new() };
    Some(Program {
        name,
        publisher: s("Publisher"),
        version: s("DisplayVersion"),
        date,
        location,
        uninstall,
        source,
        key: format!("{base}\\{id}"),
        size: n("EstimatedSize") as u64 * 1024,
        measured: false,
    })
}

/// Shared parent folders do not belong to any single program.
fn usable(p: &str) -> bool {
    let l = p.to_lowercase();
    let parts: Vec<&str> = l.split('\\').filter(|s| !s.is_empty()).collect();
    if parts.len() < 2 || !Path::new(p).is_absolute() {
        return false;
    }
    if matches!(parts[1], "windows" | "users") && (parts[1] == "windows" || parts.len() < 5) {
        return false;
    }
    let last = parts[parts.len() - 1];
    let shared = ["program files", "program files (x86)", "programdata", "common files", "package cache", "programs", "local", "roaming", "installer", "microsoft"];
    !shared.contains(&last) && !l.contains("\\package cache\\") && !l.contains("\\installshield installation information") && Path::new(p).is_dir()
}

fn store(k: &RegKey, id: String) -> Option<Program> {
    let root: String = k.get_value("PackageRootFolder").ok()?;
    let low = root.to_lowercase();
    // Only user apps: skip Windows system components and shared runtime libraries.
    if !low.contains("\\windowsapps\\") {
        return None;
    }
    let hidden = ["Microsoft.VCLibs", "Microsoft.NET.", "Microsoft.UI.Xaml", "Microsoft.WindowsAppRuntime", "MicrosoftCorporationII.WinAppRuntime", "Microsoft.WinAppRuntime", "Microsoft.Services.Store", "Microsoft.DirectX", "Microsoft.LanguageExperiencePack", "Microsoft.WinJS", "Microsoft.WindowsStore_", "Microsoft.DesktopAppInstaller"];
    if hidden.iter().any(|h| id.starts_with(h)) || !valid_package(&id) {
        return None;
    }
    let raw: String = k.get_value("DisplayName").unwrap_or_default();
    let mut parts = id.split('_');
    let short = parts.next().unwrap_or("").to_string();
    let version = parts.next().unwrap_or("").to_string();
    let name = if raw.starts_with('@') {
        indirect(&raw)
    } else if let Some(r) = raw.strip_prefix("ms-resource:") {
        let full = if r.starts_with("//") { r.to_string() } else if r.contains('/') { format!("//{short}/{}", r.trim_start_matches('/')) } else { format!("//{short}/Resources/{r}") };
        indirect(&format!("@{{{id}?ms-resource:{full}}}"))
    } else {
        Some(raw)
    };
    let name = name.filter(|n| !n.is_empty() && !n.starts_with("ms-resource")).unwrap_or_else(|| short.rsplit('.').next().unwrap_or(&short).to_string());
    Some(Program {
        name,
        publisher: short.split('.').next().filter(|_| short.contains('.')).unwrap_or("").trim_start_matches(|c: char| c.is_ascii_digit()).to_string(),
        version,
        date: String::new(),
        location: Some(root.trim_end_matches('\\').to_string()),
        uninstall: format!("Remove-AppxPackage -Package '{id}'"),
        source: Source::Store,
        key: format!("{STORE}\\{id}"),
        size: 0,
        measured: false,
    })
}

fn valid_package(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-~".contains(&b))
}

fn indirect(s: &str) -> Option<String> {
    let w = wide(s);
    let mut b = [0u16; 512];
    unsafe { SHLoadIndirectString(PCWSTR(w.as_ptr()), &mut b, None).ok()? };
    Some(String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0)?]))
}

fn expand(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let w = wide(s);
    let mut b = vec![0u16; 4096];
    let n = unsafe { ExpandEnvironmentStringsW(PCWSTR(w.as_ptr()), Some(&mut b)) } as usize;
    if n == 0 || n > b.len() { s.to_string() } else { String::from_utf16_lossy(&b[..n - 1]) }
}

fn system32() -> PathBuf {
    PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into())).join("System32")
}

/// Splits executable path and arguments, even when paths with spaces are unquoted.
/// Without this check, Windows could launch an unrelated `C:\Program.exe` for `C:\Program Files\...`.
fn split(cmd: &str) -> (String, String) {
    let cmd = cmd.trim();
    let (exe, args) = if let Some(rest) = cmd.strip_prefix('"') {
        rest.split_once('"').unwrap_or((rest, ""))
    } else {
        let low = cmd.to_ascii_lowercase();
        let end = low
            .match_indices(".exe")
            .map(|(i, _)| i + 4)
            .filter(|&i| matches!(low.as_bytes().get(i), None | Some(b' ')))
            .find(|&i| !cmd[..i].contains('\\') || Path::new(&cmd[..i]).is_file())
            .or_else(|| cmd.find(' '))
            .unwrap_or(cmd.len());
        cmd.split_at(end)
    };
    let mut exe = exe.to_string();
    if !exe.contains('\\') {
        let name = if exe.to_ascii_lowercase().ends_with(".exe") { exe.clone() } else { format!("{exe}.exe") };
        let sys = system32().join(name);
        if sys.is_file() {
            exe = sys.to_string_lossy().into_owned();
        }
    }
    (exe, args.trim().to_string())
}

/// Starts the uninstaller. Only blocks for Store apps until Windows finishes removing them.
pub fn uninstall(p: &Program, lang: Lang) -> Result<(), String> {
    if p.source == Source::Store {
        let ps = system32().join("WindowsPowerShell\\v1.0\\powershell.exe");
        let out = Command::new(ps)
            .args(["-NoProfile", "-NonInteractive", "-Command", &format!("$ErrorActionPreference='Stop'; {}", p.uninstall)])
            .creation_flags(CREATE_NO_WINDOW.0)
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            return Ok(());
        }
        return Err(lang
            .t(
                "Windows refused to remove this app. Close it and try again.",
                "Windows hat das Entfernen abgelehnt. Schließe die App und versuche es noch einmal.",
            )
            .into());
    }
    let (exe, args) = split(&p.uninstall);
    if !Path::new(&exe).is_file() {
        return Err(match lang {
            Lang::En => format!("The uninstaller is missing: {exe}"),
            Lang::De => format!("Das Deinstallationsprogramm fehlt: {exe}"),
        });
    }
    if p.source == Source::Machine {
        return Command::new(&exe).raw_arg(&args).spawn().map(drop).map_err(|e| e.to_string());
    }
    // Any non-elevated process can write HKCU entries, so run them without admin rights.
    let line = format!("\"{exe}\" {args}");
    match spawn_as_user(&line, false) {
        Err(e) if e.code() == ERROR_ELEVATION_REQUIRED.to_hresult() => {
            // The uninstaller itself requests elevation: let Windows prompt for it.
            let cmd = system32().join("cmd.exe");
            spawn_as_user(&format!("\"{}\" /s /c \"start \"\" {line}\"", cmd.display()), true)
        }
        r => r,
    }
    .map_err(|e| e.message())
}

/// Launches a process with the standard privileges of the Windows desktop shell.
fn spawn_as_user(line: &str, hidden: bool) -> windows::core::Result<()> {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(GetShellWindow(), Some(&mut pid));
        let shell = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?;
        let mut token = HANDLE::default();
        let r = OpenProcessToken(shell, TOKEN_DUPLICATE, &mut token);
        let _ = CloseHandle(shell);
        r?;
        let mut primary = HANDLE::default();
        let access = TOKEN_QUERY | TOKEN_ASSIGN_PRIMARY | TOKEN_DUPLICATE | TOKEN_ADJUST_DEFAULT | TOKEN_ADJUST_SESSIONID;
        let r = DuplicateTokenEx(token, access, None, SecurityImpersonation, TokenPrimary, &mut primary);
        let _ = CloseHandle(token);
        r?;
        let mut si = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
        if hidden {
            si.dwFlags = STARTF_USESHOWWINDOW;
            si.wShowWindow = SW_HIDE.0 as u16;
        }
        let mut pi = PROCESS_INFORMATION::default();
        let mut w = wide(line);
        let r = CreateProcessWithTokenW(primary, CREATE_PROCESS_LOGON_FLAGS(0), PCWSTR::null(), Some(PWSTR(w.as_mut_ptr())), PROCESS_CREATION_FLAGS(0), None, PCWSTR::null(), &si, &mut pi);
        let _ = CloseHandle(primary);
        r?;
        let _ = CloseHandle(pi.hProcess);
        let _ = CloseHandle(pi.hThread);
        Ok(())
    }
}

pub fn show_in_explorer(path: &str) {
    let win = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let _ = Command::new(format!("{win}\\explorer.exe")).raw_arg(format!("/select,\"{path}\"")).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn splits_commands() {
        let (e, a) = split("MsiExec.exe /X{ABC}");
        assert!(e.to_lowercase().ends_with("system32\\msiexec.exe"));
        assert_eq!(a, "/X{ABC}");
        assert_eq!(split("\"C:\\A B\\un.exe\" /S"), ("C:\\A B\\un.exe".into(), "/S".into()));
        let real = "C:\\Windows\\System32\\cmd.exe /c x";
        assert_eq!(split(real).1, "/c x");
        let dir = std::env::temp_dir().join("sk split test");
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("un inst.exe");
        std::fs::write(&exe, "").unwrap();
        let r = split(&format!("{} /S", exe.display()));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(r, (exe.display().to_string(), "/S".into()));
    }
    #[test]
    fn shared_folders_are_not_owned() {
        assert!(!usable("C:\\Program Files"));
        assert!(!usable("C:\\Windows\\System32"));
        assert!(!usable("C:\\"));
        assert!(valid_package("A.B_1.0_x64__abc") && !valid_package("a'; rm"));
    }
    #[test]
    fn loads_programs() {
        assert!(!load().is_empty());
    }
}
