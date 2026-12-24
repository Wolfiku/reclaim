//! Moves files and folders to the Recycle Bin, never touching core Windows directories.
use kit::Lang;
use windows::core::HSTRING;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::*;

/// Folders and files required for Windows or the user account to keep working.
pub fn protected(path: &str) -> bool {
    let low = path.to_lowercase();
    let p: Vec<&str> = low.split('\\').filter(|s| !s.is_empty()).collect();
    let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()).to_lowercase();
    if p.len() < 2 {
        return true;
    }
    // On every drive: NTFS metadata, Recycle Bin, and recovery files.
    if p[1].starts_with('$') || matches!(p[1], "system volume information" | "recovery" | "boot" | "efi" | "bootmgr" | "pagefile.sys" | "hiberfil.sys" | "swapfile.sys") {
        return true;
    }
    if p[0] != system {
        return false;
    }
    match p[1] {
        "windows" => true,
        "program files" | "program files (x86)" => p.len() == 2 || matches!(p[2], "windowsapps" | "common files" | "windows defender" | "windows nt"),
        "programdata" => p.len() == 2 || (p[2] == "microsoft" && p.len() < 5) || p[2] == "package cache",
        // User profile root, AppData and its three main subfolders, and the account registry hive
        "users" => p.len() <= 3 || p[3].starts_with("ntuser") || (p[3] == "appdata" && (p.len() <= 5 || (p[5] == "microsoft" && p.len() == 6))),
        _ => false,
    }
}

pub fn recycle(path: &str, lang: Lang) -> Result<(), String> {
    if protected(path) {
        return Err(lang.t("Windows needs this item.", "Windows braucht diesen Eintrag.").into());
    }
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let r = (|| -> windows::core::Result<bool> {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            // If an item does not fit in the Recycle Bin, Windows prompts before permanently deleting it.
            op.SetOperationFlags(FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOFX_RECYCLEONDELETE)?;
            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
            op.DeleteItem(&item, None)?;
            op.PerformOperations()?;
            Ok(op.GetAnyOperationsAborted()?.as_bool())
        })();
        if init.is_ok() {
            CoUninitialize();
        }
        match r {
            Err(e) => Err(e.message()),
            Ok(_) if std::fs::symlink_metadata(path).is_ok() => Err(lang
                .t("The operation was canceled or the item is still in use.", "Es wurde abgebrochen oder ist noch in Benutzung.")
                .into()),
            Ok(_) => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn system_paths_are_protected() {
        for p in ["C:\\", "C:\\Windows", "c:\\windows\\Temp\\x", "C:\\Program Files", "C:\\Program Files\\WindowsApps\\A", "C:\\Users", "C:\\Users\\a", "C:\\Users\\a\\AppData", "C:\\Users\\a\\AppData\\Local", "C:\\Users\\a\\NTUSER.DAT", "C:\\pagefile.sys", "C:\\$MFT", "D:\\$RECYCLE.BIN\\x", "C:\\ProgramData"] {
            assert!(protected(p), "{p}");
        }
        for p in ["C:\\Program Files\\Foo", "C:\\Users\\a\\Downloads\\x.zip", "C:\\Users\\a\\AppData\\Local\\Programs\\Antigravity", "D:\\Windows", "C:\\Games"] {
            assert!(!protected(p), "{p}");
        }
    }
    /// Places a tiny test folder in the real Recycle Bin; opt-in only.
    #[test]
    #[ignore]
    fn really_recycles() {
        let d = std::env::temp_dir().join("reclaim_recycle_test");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("test.txt"), "test").unwrap();
        recycle(d.to_str().unwrap(), Lang::En).unwrap();
        assert!(!d.exists());
    }
}
