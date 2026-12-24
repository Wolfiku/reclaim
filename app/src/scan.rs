//! Parallel folder scan. Reads whole directory blocks per handle and counts
//! allocated disk space; hardlinks are counted only once.
use rayon::prelude::*;
use std::cell::RefCell;
use std::collections::HashSet;
use std::os::windows::ffi::OsStrExt;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Security::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

pub type Key = Vec<u32>;

pub struct File {
    pub name: Box<str>,
    pub size: u64,
    pub cat: u8,
}

#[derive(Default)]
pub struct Dir {
    pub name: Box<str>,
    pub size: u64,
    pub files: u64,
    pub cats: [u64; 8],
    pub dirs: Vec<Dir>,
    pub items: Vec<File>,
    pub denied: bool,
}

#[derive(Clone, Copy)]
pub enum Node<'a> {
    Dir(&'a Dir),
    File(&'a File),
}

impl<'a> Node<'a> {
    pub fn name(&self) -> &'a str {
        match self {
            Node::Dir(d) => &d.name,
            Node::File(f) => &f.name,
        }
    }
    pub fn size(&self) -> u64 {
        match self {
            Node::Dir(d) => d.size,
            Node::File(f) => f.size,
        }
    }
    pub fn cat(&self) -> usize {
        match self {
            Node::Dir(d) => (0..8).max_by_key(|&i| d.cats[i]).unwrap_or(7),
            Node::File(f) => f.cat as usize,
        }
    }
}

impl Dir {
    /// Indices 0..dirs.len() are subfolders, followed by files.
    pub fn child(&self, i: u32) -> Option<Node<'_>> {
        let i = i as usize;
        match self.dirs.get(i) {
            Some(d) => Some(Node::Dir(d)),
            None => self.items.get(i - self.dirs.len()).map(Node::File),
        }
    }
    pub fn node(&self, key: &[u32]) -> Option<Node<'_>> {
        let mut n = Node::Dir(self);
        for &i in key {
            n = match n {
                Node::Dir(d) => d.child(i)?,
                Node::File(_) => return None,
            };
        }
        Some(n)
    }
    pub fn path(&self, key: &[u32]) -> String {
        let mut p = self.name.to_string();
        for n in 1..=key.len() {
            if let Some(c) = self.node(&key[..n]) {
                if !p.ends_with('\\') {
                    p.push('\\');
                }
                p.push_str(c.name());
            }
        }
        p
    }
    /// Children sorted by size, at most `cap` items.
    pub fn children(&self, cap: usize) -> Vec<u32> {
        let (mut d, mut f) = (0, 0);
        let mut out = vec![];
        while out.len() < cap {
            match (self.dirs.get(d), self.items.get(f)) {
                (Some(a), Some(b)) if a.size < b.size => {
                    out.push((self.dirs.len() + f) as u32);
                    f += 1;
                }
                (Some(_), _) => {
                    out.push(d as u32);
                    d += 1;
                }
                (None, Some(_)) => {
                    out.push((self.dirs.len() + f) as u32);
                    f += 1;
                }
                _ => break,
            }
        }
        out
    }
    /// Finds a directory by its full path.
    pub fn find(&self, path: &str) -> Option<Key> {
        let root = self.name.trim_end_matches('\\');
        if !path.get(..root.len())?.eq_ignore_ascii_case(root) {
            return None;
        }
        let mut key = vec![];
        let mut dir = self;
        for part in path[root.len()..].split('\\').filter(|s| !s.is_empty()) {
            let low = part.to_lowercase();
            let i = dir.dirs.iter().position(|d| d.name.to_lowercase() == low)?;
            key.push(i as u32);
            dir = &dir.dirs[i];
        }
        Some(key)
    }
    /// Like `find`, but also matches files.
    pub fn locate(&self, path: &str) -> Option<Key> {
        if let Some(k) = self.find(path) {
            return Some(k);
        }
        let (parent, name) = path.rsplit_once('\\')?;
        let mut key = self.find(parent)?;
        let Node::Dir(d) = self.node(&key)? else { return None };
        let i = d.items.iter().position(|f| &*f.name == name)?;
        key.push((d.dirs.len() + i) as u32);
        Some(key)
    }
    /// Removes a folder or file and subtracts its size from all ancestors.
    pub fn remove(&mut self, key: &[u32]) -> Option<Dir> {
        let i = *key.first()? as usize;
        let gone = if i >= self.dirs.len() {
            let i = i - self.dirs.len();
            if key.len() > 1 || i >= self.items.len() {
                return None;
            }
            let f = self.items.remove(i);
            let mut d = Dir { size: f.size, files: 1, ..Default::default() };
            d.cats[f.cat as usize] = f.size;
            d
        } else if key.len() == 1 {
            self.dirs.remove(i)
        } else {
            self.dirs[i].remove(&key[1..])?
        };
        self.size -= gone.size;
        self.files -= gone.files;
        for c in 0..8 {
            self.cats[c] -= gone.cats[c];
        }
        self.dirs.sort_by(|a, b| b.size.cmp(&a.size));
        Some(gone)
    }
    pub fn largest(&self, n: usize) -> Vec<(u64, Key)> {
        fn walk(d: &Dir, key: &mut Key, n: usize, out: &mut Vec<(u64, Key)>, min: &mut u64) {
            for (i, f) in d.items.iter().enumerate() {
                if f.size <= *min {
                    break;
                }
                let mut k = key.clone();
                k.push((d.dirs.len() + i) as u32);
                out.push((f.size, k));
                if out.len() >= n * 2 {
                    out.sort_by(|a, b| b.0.cmp(&a.0));
                    out.truncate(n);
                    *min = out[n - 1].0;
                }
            }
            for (i, c) in d.dirs.iter().enumerate() {
                if c.size <= *min {
                    break;
                }
                key.push(i as u32);
                walk(c, key, n, out, min);
                key.pop();
            }
        }
        let (mut out, mut min) = (vec![], 0);
        walk(self, &mut vec![], n, &mut out, &mut min);
        out.sort_by(|a, b| b.0.cmp(&a.0));
        out.truncate(n);
        out
    }
}

pub fn category(name: &str, size: u64) -> u8 {
    let ext = name.rsplit_once('.').map(|x| x.1.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        // `.ts` is usually TypeScript, while large files are typically TV recordings.
        "ts" if size > 5 << 20 => 1,
        "exe" | "dll" | "sys" | "msi" | "msix" | "appx" | "ocx" | "so" | "node" | "pyd" | "lib" | "a" | "rlib" | "pdb" | "jar" | "apk" | "mui" | "msp" | "efi" | "winmd" => 0,
        "mp4" | "mkv" | "avi" | "mov" | "wmv" | "webm" | "flv" | "m4v" | "mpg" | "mpeg" | "m2ts" => 1,
        "jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp" | "heic" | "tif" | "tiff" | "raw" | "cr2" | "cr3" | "nef" | "arw" | "dng" | "psd" | "svg" | "ico" | "avif" => 2,
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "opus" | "wma" | "aif" | "aiff" | "bnk" | "wem" => 3,
        "zip" | "rar" | "7z" | "gz" | "tar" | "xz" | "bz2" | "zst" | "cab" | "iso" | "img" | "vhd" | "vhdx" | "vmdk" | "vdi" | "wim" | "esd" | "tgz" | "nupkg" | "whl" => 4,
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "odt" | "ods" | "csv" | "epub" | "rtf" | "json" | "xml" | "html" | "log" | "pst" | "ost" => 5,
        "pak" | "bin" | "dat" | "db" | "sqlite" | "ucas" | "utoc" | "assets" | "bundle" | "ress" | "vpk" | "bsa" | "ba2" | "rpf" | "wad" | "forge" | "gguf" | "safetensors" | "ckpt" | "onnx" | "pt" | "pack" | "asar" | "edb" | "cas" | "big" | "arc" | "data" => 6,
        _ => 7,
    }
}

#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    pub denied: AtomicU64,
    pub current: Mutex<String>,
}

struct Ctx<'a> {
    prog: &'a Progress,
    /// File IDs used to deduplicate hardlinks. Only unique on NTFS.
    seen: Option<Vec<Mutex<HashSet<u64>>>>,
}

pub fn wide(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s).encode_wide().chain([0]).collect()
}

thread_local!(static BUF: RefCell<Vec<u64>> = RefCell::new(vec![0; 16384]));

struct Raw {
    name: Vec<u16>,
    size: u64,
    id: u64,
    dir: bool,
}

fn list(path: &[u16]) -> Option<Vec<Raw>> {
    let mut p = path.to_vec();
    p.push(0);
    let h = unsafe {
        CreateFileW(PCWSTR(p.as_ptr()), FILE_LIST_DIRECTORY.0, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, None, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, None)
    }
    .ok()?;
    let mut out = vec![];
    let ok = BUF.with(|b| {
        let mut buf = b.borrow_mut();
        let len = (buf.len() * 8) as u32;
        loop {
            let r = unsafe { GetFileInformationByHandleEx(h, FileIdBothDirectoryInfo, buf.as_mut_ptr().cast(), len) };
            if let Err(e) = r {
                return e.code() == ERROR_NO_MORE_FILES.to_hresult() || !out.is_empty();
            }
            let mut p = buf.as_ptr().cast::<u8>();
            // SAFETY: Windows fills the buffer with a linked list of this struct.
            unsafe {
                loop {
                    let e = p.cast::<FILE_ID_BOTH_DIR_INFO>();
                    let n = std::slice::from_raw_parts(std::ptr::addr_of!((*e).FileName).cast::<u16>(), (*e).FileNameLength as usize / 2);
                    let attr = (*e).FileAttributes;
                    let dot = n == [46] || n == [46, 46];
                    // Junctions and symlinks point elsewhere; cloud folders trigger downloads on open.
                    let tag = (*e).EaSize;
                    let link = attr & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 && (tag == 0xA0000003 || tag == 0xA000000C);
                    let recall = attr & FILE_ATTRIBUTE_RECALL_ON_OPEN.0 != 0;
                    let dir = attr & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
                    if !dot && !link && !(dir && recall) {
                        out.push(Raw { name: n.to_vec(), size: if dir { 0 } else { (*e).AllocationSize.max(0) as u64 }, id: (*e).FileId as u64, dir });
                    }
                    if (*e).NextEntryOffset == 0 {
                        break;
                    }
                    p = p.add((*e).NextEntryOffset as usize);
                }
            }
        }
    });
    unsafe {
        let _ = CloseHandle(h);
    }
    ok.then_some(out)
}

fn walk(path: Vec<u16>, name: Box<str>, ctx: &Ctx) -> Dir {
    let mut d = Dir { name, ..Default::default() };
    let Some(raw) = list(&path) else {
        ctx.prog.denied.fetch_add(1, Relaxed);
        d.denied = true;
        return d;
    };
    if let Ok(mut c) = ctx.prog.current.try_lock() {
        *c = String::from_utf16_lossy(&path[4..]);
    }
    let mut subs = vec![];
    for r in raw {
        let name: Box<str> = String::from_utf16_lossy(&r.name).into();
        if r.dir {
            let mut p = path.clone();
            if p.last() != Some(&92) {
                p.push(92);
            }
            p.extend(&r.name);
            subs.push((p, name));
            continue;
        }
        let dup = r.size > 0 && ctx.seen.as_ref().is_some_and(|s| !s[(r.id % 64) as usize].lock().unwrap().insert(r.id));
        let size = if dup { 0 } else { r.size };
        let cat = category(&name, size);
        d.size += size;
        d.cats[cat as usize] += size;
        d.files += 1;
        d.items.push(File { name, size, cat });
    }
    ctx.prog.files.fetch_add(d.files, Relaxed);
    ctx.prog.bytes.fetch_add(d.size, Relaxed);
    d.dirs = subs.into_par_iter().map(|(p, n)| walk(p, n, ctx)).collect();
    for c in &d.dirs {
        d.size += c.size;
        d.files += c.files;
        for i in 0..8 {
            d.cats[i] += c.cats[i];
        }
    }
    d.dirs.sort_by(|a, b| b.size.cmp(&a.size));
    d.items.sort_by(|a, b| b.size.cmp(&a.size));
    d.dirs.shrink_to_fit();
    d.items.shrink_to_fit();
    d
}

/// Uses the MFT when available, otherwise falls back to walking all folders. `root` e.g. "C:\\".
pub fn scan(root: &str, ntfs: bool, prog: &Progress) -> Dir {
    if ntfs {
        let (root, r) = (root.to_string(), root);
        let fast = std::thread::scope(|s| std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(s, move || crate::mft::scan(&root, prog)).ok()?.join().ok()?);
        if let Some(d) = fast {
            return d;
        }
        prog.files.store(0, Relaxed);
        prog.bytes.store(0, Relaxed);
        return walk_all(r, true, prog);
    }
    walk_all(root, ntfs, prog)
}

pub fn walk_all(root: &str, ntfs: bool, prog: &Progress) -> Dir {
    let threads = std::thread::available_parallelism().map_or(8, |n| n.get() * 2).clamp(4, 32);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).stack_size(32 << 20).build().unwrap();
    let ctx = Ctx { prog, seen: ntfs.then(|| (0..64).map(|_| Mutex::default()).collect()) };
    let mut path = wide(&format!("\\\\?\\{root}"));
    path.pop();
    pool.install(|| walk(path, root.into(), &ctx))
}

/// Allows administrators to list protected directories.
pub fn enable_backup_privilege() {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token).is_err() {
            return;
        }
        let mut tp = TOKEN_PRIVILEGES { PrivilegeCount: 1, ..Default::default() };
        tp.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
        if LookupPrivilegeValueW(None, SE_BACKUP_NAME, &mut tp.Privileges[0].Luid).is_ok() {
            let _ = AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None);
        }
        let _ = CloseHandle(token);
    }
}

#[derive(Clone)]
pub struct Drive {
    pub root: String,
    pub total: u64,
    pub free: u64,
    pub ntfs: bool,
}

pub fn drives() -> Vec<Drive> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .filter_map(|i| {
            let root = format!("{}:\\", (b'A' + i) as char);
            let w = wide(&root);
            let p = PCWSTR(w.as_ptr());
            unsafe {
                // 2 = removable drive, 3 = fixed disk
                if !matches!(GetDriveTypeW(p), 2 | 3) {
                    return None;
                }
                let (mut total, mut free) = (0, 0);
                GetDiskFreeSpaceExW(p, None, Some(&mut total), Some(&mut free)).ok()?;
                let mut fs = [0u16; 32];
                let _ = GetVolumeInformationW(p, None, None, None, None, Some(&mut fs));
                Some(Drive { root, total, free, ntfs: String::from_utf16_lossy(&fs).starts_with("NTFS") })
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tree() -> Dir {
        let f = |n: &str, s| File { name: n.into(), size: s, cat: 7 };
        let sub = Dir { name: "Sub".into(), size: 30, files: 1, cats: [0, 0, 0, 0, 0, 0, 0, 30], items: vec![f("a", 30)], ..Default::default() };
        Dir { name: "C:\\".into(), size: 50, files: 2, cats: [0, 0, 0, 0, 0, 0, 0, 50], dirs: vec![sub], items: vec![f("b", 20)], denied: false }
    }
    #[test]
    fn find_path_remove() {
        let mut t = tree();
        let k = t.find("c:\\SUB").unwrap();
        assert_eq!(t.path(&k), "C:\\Sub");
        assert_eq!(t.path(&[0, 0]), "C:\\Sub\\a");
        assert_eq!(t.children(9), vec![0, 1]);
        assert_eq!(t.largest(1)[0].0, 30);
        t.remove(&k).unwrap();
        assert_eq!((t.size, t.files, t.cats[7]), (20, 1, 20));
        t.remove(&[0]).unwrap();
        assert_eq!((t.size, t.files, t.items.len()), (0, 0, 0));
    }
    #[test]
    fn hardlinks_count_once() {
        let base = std::env::temp_dir().join(format!("sk_test_{}", std::process::id()));
        std::fs::create_dir_all(base.join("x")).unwrap();
        std::fs::write(base.join("one.mp4"), vec![1u8; 100_000]).unwrap();
        std::fs::hard_link(base.join("one.mp4"), base.join("x/two.mp4")).unwrap();
        let p = Progress::default();
        let d = walk_all(base.to_str().unwrap(), true, &p);
        std::fs::remove_dir_all(&base).unwrap();
        assert_eq!(d.files, 2);
        assert!(d.size >= 100_000 && d.size < 200_000, "{}", d.size);
        assert_eq!(d.cats[1], d.size);
    }
}
