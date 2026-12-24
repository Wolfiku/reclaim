//! Installer and uninstaller logic. Only touches files created by the installer itself.
use kit::Lang;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use windows::core::{Interface, GUID, HSTRING};
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::*;
use winreg::enums::*;
use winreg::RegKey;

/// Build `reclaim` first, then `setup` (see build.ps1).
static APP: &[u8] = include_bytes!("../../target/release/reclaim.exe");
const EXE: &str = "Reclaim.exe";
const REMOVER: &str = "Uninstall.exe";
const LANG_FILE: &str = "lang.txt";
const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Reclaim";

fn hive() -> RegKey {
    RegKey::predef(if cfg!(feature = "dev") { HKEY_CURRENT_USER } else { HKEY_LOCAL_MACHINE })
}

fn known(id: &GUID) -> Option<PathBuf> {
    #[cfg(feature = "dev")]
    if let Ok(t) = std::env::var("SK_TEST") {
        return Some(PathBuf::from(t).join(format!("{:x}", id.data1)));
    }
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s.map(PathBuf::from)
    }
}

fn links() -> [Option<PathBuf>; 2] {
    [&FOLDERID_CommonPrograms, &FOLDERID_PublicDesktop].map(|f| known(f).map(|p| p.join("Reclaim.lnk")))
}

/// Directory of an existing installation.
pub fn existing() -> Option<PathBuf> {
    let p: String = hive().open_subkey(KEY).ok()?.get_value("InstallLocation").ok()?;
    let p = PathBuf::from(p);
    p.join(EXE).is_file().then_some(p)
}

pub fn default_dir() -> PathBuf {
    known(&FOLDERID_ProgramFiles).unwrap_or_else(|| "C:\\Program Files".into()).join("Reclaim")
}

pub fn needed() -> u64 {
    APP.len() as u64 + std::env::current_exe().and_then(fs::metadata).map_or(0, |m| m.len())
}

fn explain(what: &str, e: std::io::Error, lang: Lang) -> String {
    match e.raw_os_error() {
        Some(32) | Some(5) if what == EXE => lang
            .t(
                "Reclaim is still running. Close the app and try again.",
                "Reclaim läuft noch. Schließe das Programm und versuche es noch einmal.",
            )
            .into(),
        Some(112) => lang
            .t(
                "There is not enough free space on this drive.",
                "Auf dem Laufwerk ist nicht genug Platz.",
            )
            .into(),
        _ => format!("{what}: {e}"),
    }
}

pub fn install(dir: &Path, desktop: bool, lang: Lang) -> Result<(), String> {
    if !dir.is_absolute() {
        return Err(lang
            .t(
                "Enter a full path, for example C:\\Program Files\\Reclaim.",
                "Gib einen vollständigen Pfad an, zum Beispiel C:\\Program Files\\Reclaim.",
            )
            .into());
    }
    let mk = lang.t("Create folder", "Ordner anlegen");
    fs::create_dir_all(dir).map_err(|e| explain(mk, e, lang))?;
    let exe = dir.join(EXE);
    fs::write(&exe, APP).map_err(|e| explain(EXE, e, lang))?;
    let _ = lang.save_to(dir);
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let remover = dir.join(REMOVER);
    if me != remover {
        fs::copy(&me, &remover).map_err(|e| explain(REMOVER, e, lang))?;
    }
    let [menu, desk] = links();
    if let Some(l) = menu {
        let lbl = lang.t("Start Menu", "Startmenü");
        shortcut(&l, &exe, lang).map_err(|e| format!("{lbl}: {}", e.message()))?;
    }
    if let (true, Some(l)) = (desktop, desk) {
        shortcut(&l, &exe, lang).map_err(|e| format!("Desktop: {}", e.message()))?;
    }
    register(dir, &exe, &remover).map_err(|e| explain("Registry", e, lang))
}

fn register(dir: &Path, exe: &Path, remover: &Path) -> std::io::Result<()> {
    let (k, _) = hive().create_subkey(KEY)?;
    let s = |p: &Path| p.to_string_lossy().into_owned();
    k.set_value("DisplayName", &"Reclaim")?;
    k.set_value("DisplayVersion", &env!("CARGO_PKG_VERSION"))?;
    k.set_value("DisplayIcon", &s(exe))?;
    k.set_value("InstallLocation", &s(dir))?;
    k.set_value("UninstallString", &format!("\"{}\" /uninstall", s(remover)))?;
    k.set_value("EstimatedSize", &((needed() / 1024) as u32))?;
    k.set_value("NoModify", &1u32)?;
    k.set_value("NoRepair", &1u32)
}

fn shortcut(link: &Path, exe: &Path, lang: Lang) -> windows::core::Result<()> {
    if let Some(p) = link.parent() {
        let _ = fs::create_dir_all(p);
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        l.SetPath(&HSTRING::from(exe))?;
        l.SetWorkingDirectory(&HSTRING::from(exe.parent().unwrap_or(exe)))?;
        l.SetDescription(&HSTRING::from(lang.t(
            "Shows what takes up your disk space",
            "Zeigt, was deinen Speicher belegt",
        )))?;
        l.cast::<IPersistFile>()?.Save(&HSTRING::from(link), true)
    }
}

pub fn remove(dir: &Path, lang: Lang) -> Result<(), String> {
    match fs::remove_file(dir.join(EXE)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(explain(EXE, e, lang)),
        _ => {}
    }
    let _ = fs::remove_file(dir.join(LANG_FILE));
    for l in links().into_iter().flatten() {
        let _ = fs::remove_file(l);
    }
    match hive().delete_subkey_all(KEY) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(explain("Registry", e, lang)),
        _ => Ok(()),
    }
}

/// Deletes the uninstaller itself after exit, plus the folder if it is empty.
pub fn remove_self(dir: &Path) {
    let me = dir.join(REMOVER);
    if std::env::current_exe().ok().as_deref() != Some(&me) {
        return;
    }
    let sys = PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into())).join("System32");
    let line = format!("/d /s /c \"\"{0}\\ping.exe\" -n 3 127.0.0.1 >nul & del /f /q \"{1}\" & rmdir \"{2}\"\"", sys.display(), me.display(), dir.display());
    let _ = std::process::Command::new(sys.join("cmd.exe")).raw_arg(line).current_dir(&sys).creation_flags(0x0800_0000).spawn();
}

pub fn launch(dir: &Path) {
    let _ = std::process::Command::new(dir.join(EXE)).current_dir(dir).spawn();
}
