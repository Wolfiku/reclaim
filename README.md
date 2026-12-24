# Reclaim

A fast, lightweight Windows disk usage analyzer and program uninstaller built in Rust with `eframe` / `egui`.

Reclaim reads NTFS drives directly from the Master File Table (MFT) for near-instant scans (falling back to a parallel directory walk on non-NTFS drives), maps disk space as a color-coded squarified treemap, and lets you safely move files to the Recycle Bin or launch official uninstallers for classic and Microsoft Store apps.

## Features

- **Fast NTFS Scanning** — Reads the MFT sequentially (read-only) with a parallel directory-walk fallback. Hardlinks are counted only once, and junctions/symlinks/cloud-only folders are skipped safely.
- **Interactive Folder Treemap** — Explore disk usage by folder tree and topographic color-coded treemap with category breakdown (Programs, Videos, Images, Music, Archives, Documents, Data packs, Other).
- **Installed Programs View** — Lists machine-wide, per-user, and Microsoft Store apps from the Windows Registry, enriches them with measured folder sizes, and lets you uninstall directly.
- **Largest Files View** — Quickly jump from the biggest files on a drive straight to their location on the map.
- **Safe Recycle Bin Protection** — Moves selected items to the Windows Recycle Bin while blocking deletion of core Windows, Program Files, ProgramData, and user profile system paths.
- **Installer Language Selection (English / German)** — Choose **English** or **Deutsch** directly in the installer. The selected language is saved to `lang.txt` alongside `Reclaim.exe`, so the installed app and uninstaller run in your chosen language.
- **Clean Self-Contained Installer** — Bundles `Reclaim.exe` into `Reclaim-Setup.exe` with Start Menu/Desktop shortcuts, Windows Apps & Features registration, and clean self-removal.

## Project Structure

- `kit/` — Shared UI theme, typography (`Bahnschrift` / `Segoe UI`), treemap layout (`squarify`), size/count formatters, and English/German localization helpers.
- `app/` — The main Reclaim desktop application (`reclaim` crate): MFT reader, parallel scanner, Windows Registry program loader, Recycle Bin integration, and UI.
- `setup/` — The Windows installer/uninstaller (`setup` crate) with embedded `Reclaim.exe` and language selection.
- `assets/` — Application icon (`icon.ico`, `icon.png`).
- `brand/` — SVG logo marks, wordmarks, and lockups.
- `build.rs` — Embeds icon, version metadata, and Windows UAC manifest (`requireAdministrator` for release builds, `asInvoker` with the `dev` feature).
- `build.ps1` — Builds both `Reclaim.exe` and `Reclaim-Setup.exe` into `dist/`.

## Requirements (Building from Source)

- Windows 10/11 (x64)
- Rust toolchain (edition 2021, tested with MinGW-w64)
- `windres` and `gcc` available on `PATH` (used by `build.rs` to embed resources and override the default manifest)

## Build

```powershell
.\build.ps1
```

This produces:

- `dist\Reclaim.exe`
- `dist\Reclaim-Setup.exe`

The installer (`setup`) embeds `target\release\reclaim.exe`, so always build `reclaim` before `setup` (which `build.ps1` handles automatically).

## Run Tests

```powershell
cargo test --workspace --features reclaim/dev,setup/dev
```

> Passing the `dev` features sets the embedded manifest to `asInvoker` so tests run without elevation. A test in `app/src/trash.rs` (`really_recycles`) moves a temporary folder into the real Recycle Bin and is marked `#[ignore]` by default.

## Language Configuration

During installation, **Reclaim Setup** lets you choose between **English** and **Deutsch** and saves your choice (`en` or `de`) to `lang.txt` inside the install folder.

If you run `Reclaim.exe` standalone without the installer, it checks:

1. `lang.txt` next to `Reclaim.exe`
2. `%APPDATA%\Reclaim\lang.txt`
3. Defaults to English (`en`)

## Permissions & Safety

- Release builds request administrator privileges (`requireAdministrator`) via the embedded manifest so Reclaim can read the NTFS Master File Table (read-only) and measure protected folders.
- Per-user (`HKCU`) uninstallers are deliberately launched **without** elevation using the desktop shell token.
- Unquoted uninstall command strings are carefully parsed to prevent launching unintended executables.
- Core Windows and profile directories cannot be sent to the Recycle Bin from within the app.

## License

This project is licensed under the [MIT License](LICENSE).
