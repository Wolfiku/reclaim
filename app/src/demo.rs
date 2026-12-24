//! Only used in dev mode: synthetic sample data for screenshots and videos.
use crate::programs::{Program, Source};
use crate::scan::{category, Dir, Drive, File};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

pub static FREED: AtomicU64 = AtomicU64::new(0);
const MB: f64 = 1048576.0;

pub fn on() -> bool {
    std::env::var("SK_DEMO").is_ok()
}

pub fn drives() -> Vec<Drive> {
    let gb = |g: f64| (g * 1024.0 * MB) as u64;
    vec![Drive { root: "C:\\".into(), total: gb(359.0), free: gb(4.9) + FREED.load(Relaxed), ntfs: true }]
}

/// Files as "name:GB", subfolders as prebuilt directories.
fn d(name: &str, extra_files: u64, items: &str, dirs: Vec<Dir>) -> Dir {
    let mut o = Dir { name: name.into(), files: extra_files, ..Default::default() };
    for i in items.split('|').filter(|s| !s.is_empty()) {
        let (n, s) = i.rsplit_once(':').unwrap();
        let size = (s.parse::<f64>().unwrap() * 1024.0 * MB) as u64;
        let cat = category(n, size);
        o.size += size;
        o.cats[cat as usize] += size;
        o.files += 1;
        o.items.push(File { name: n.into(), size, cat });
    }
    for c in &dirs {
        o.size += c.size;
        o.files += c.files;
        for k in 0..8 {
            o.cats[k] += c.cats[k];
        }
    }
    o.dirs = dirs;
    o.dirs.sort_by(|a, b| b.size.cmp(&a.size));
    o.items.sort_by(|a, b| b.size.cmp(&a.size));
    o
}

pub fn tree() -> Dir {
    let games = d("Games", 0, "", vec![
        d("Nebula Drift", 412, "NebulaDrift.exe:0.4", vec![
            d("Content", 180, "world_01.pak:22.4|world_02.pak:17.8|textures_hi.pak:14.6|characters.pak:9.1|audio.pak:6.3|shaders.pak:2.2", vec![]),
            d("Movies", 24, "intro.mp4:4.8|ending.mp4:3.9|chapter_3.mp4:2.7", vec![]),
        ]),
        d("Iron Harbor", 2210, "harbor.exe:0.6", vec![d("data", 90, "maps.pak:15.2|units.pak:9.4|voices.wem:5.1|sound.wem:2.4", vec![])]),
        d("Pixel Farm", 640, "farm.pak:3.1|PixelFarm.exe:0.5", vec![]),
    ]);
    let alex = d("Alex", 120, "", vec![
        d("Videos", 60, "Vacation_2025.mp4:21.5|Drone_Alps.mp4:16.2|Wedding.mov:12.8|Stream_Archive.mkv:9.7|Clip_04.mp4:4.4|Clip_07.mp4:3.2", vec![]),
        d("Downloads", 310, "backup_old.zip:14.2|windows.iso:6.1|project.7z:4.7|music.zip:2.9|setup_pack.exe:1.8", vec![]),
        d("Pictures", 14200, "", vec![d("2025", 5200, "IMG_2201.dng:3.1|IMG_2202.dng:2.9|IMG_2210.dng:2.6|Panorama.tif:2.2|Lake.psd:1.9", vec![]), d("2024", 4100, "RAW_0101.cr3:2.4|RAW_0102.cr3:2.1|Album.psd:1.6", vec![])]),
        d("Music", 5100, "Set_Live.flac:2.6|Mixtape.wav:1.9|Album_A.flac:1.2", vec![]),
        d("Documents", 8800, "Archive.pdf:2.3|Scans.pdf:1.7|Notes.docx:0.6", vec![]),
        d("AppData", 214000, "", vec![d("Local", 180000, "cache.bin:7.2|browser.db:4.6|temp.log:2.1|thumbs.data:1.3", vec![])]),
    ]);
    d("C:\\", 0, "pagefile.sys:16.0|hiberfil.sys:6.4", vec![
        games,
        d("Users", 0, "", vec![alex]),
        d("Windows", 1200, "", vec![d("WinSxS", 610000, "store.dll:9.8|payload.cab:3.6", vec![]), d("System32", 320000, "drivers.sys:7.4|libs.dll:5.2", vec![]), d("Installer", 9000, "cache.msi:4.1", vec![])]),
        d("Program Files", 0, "", vec![
            d("Cutline Studio", 41000, "cutline.exe:3.2|codecs.dll:2.6|presets.pack:4.9|luts.zip:1.7", vec![]),
            d("Office Kit", 92000, "suite.dll:4.4|writer.exe:1.9|help.pdf:0.7", vec![]),
            d("Modelbox", 31000, "engine.dll:3.7|assets.pack:5.8", vec![]),
        ]),
        d("ProgramData", 88000, "packages.cab:5.2|state.db:2.4", vec![]),
    ])
}

pub fn programs() -> Vec<Program> {
    [
        ("Nebula Drift", "Farpoint Games", "1.8.2", "12.03.2026", "C:\\Games\\Nebula Drift"),
        ("Iron Harbor", "Saltworks", "4.1", "02.11.2025", "C:\\Games\\Iron Harbor"),
        ("Pixel Farm", "Turnip Lab", "2.0.7", "19.06.2025", "C:\\Games\\Pixel Farm"),
        ("Cutline Studio", "Cutline", "11.3", "28.01.2026", "C:\\Program Files\\Cutline Studio"),
        ("Modelbox", "Modelbox", "5.2.0", "07.09.2025", "C:\\Program Files\\Modelbox"),
        ("Office Kit", "Kitworks", "26.1", "15.02.2026", "C:\\Program Files\\Office Kit"),
    ]
    .iter()
    .map(|&(name, publisher, version, date, loc)| Program {
        name: name.into(),
        publisher: publisher.into(),
        version: version.into(),
        date: date.into(),
        location: Some(loc.into()),
        uninstall: format!("\"{loc}\\uninstall.exe\""),
        source: Source::Machine,
        key: format!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{name}"),
        size: 0,
        measured: false,
    })
    .collect()
}
