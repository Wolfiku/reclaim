//! Fast path for NTFS: reads the Master File Table sequentially (read-only),
//! instead of opening every folder individually. Requires administrator privileges.
use crate::scan::{category, wide, Dir, File, Progress};
use rayon::prelude::*;
use std::sync::atomic::Ordering::Relaxed;
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Ioctl::{FSCTL_GET_NTFS_VOLUME_DATA, NTFS_VOLUME_DATA_BUFFER};
use windows::Win32::System::IO::{DeviceIoControl, OVERLAPPED};

const CHUNK: u64 = 4 << 20;
const ROOT: u32 = 5;

struct Volume(HANDLE);
// SAFETY: Each read supplies its own offset; the handle is read-only.
unsafe impl Sync for Volume {}
unsafe impl Send for Volume {}
impl Drop for Volume {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn open(root: &str) -> Option<Volume> {
    let w = wide(&format!("\\\\.\\{}", &root[..2]));
    unsafe { CreateFileW(PCWSTR(w.as_ptr()), GENERIC_READ.0, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None) }.ok().map(Volume)
}

fn read(v: &Volume, offset: u64, buf: &mut [u8]) -> Option<()> {
    let mut ov = OVERLAPPED::default();
    ov.Anonymous.Anonymous.Offset = offset as u32;
    ov.Anonymous.Anonymous.OffsetHigh = (offset >> 32) as u32;
    let mut n = 0;
    unsafe { ReadFile(v.0, Some(buf), Some(&mut n), Some(&mut ov)).ok()? };
    (n as usize == buf.len()).then_some(())
}

fn u16_(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?))
}
fn u32_(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
}
fn u64_(b: &[u8], o: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(o..o + 8)?.try_into().ok()?))
}

/// Contiguous extent of the MFT: (starting VCN, starting LCN on disk, length in clusters).
type Run = (u64, u64, u64);

struct Entry {
    rec: u32,
    parent: u32,
    name: Box<str>,
}

#[derive(Default)]
struct Batch {
    names: Vec<Entry>,
    sizes: Vec<(u32, u64)>,
    dirs: Vec<u32>,
    /// Additional extents of the MFT itself.
    runs: Vec<Run>,
}

/// Restores sector end bytes replaced by NTFS update sequence fixups and validates the record.
fn fix_up(r: &mut [u8]) -> Option<()> {
    if r.get(..4)? != b"FILE" {
        return None;
    }
    let (at, n) = (u16_(r, 4)? as usize, u16_(r, 6)? as usize);
    let mark = u16_(r, at)?;
    for i in 1..n {
        let end = i * 512 - 2;
        if u16_(r, end)? != mark {
            return None;
        }
        let v = u16_(r, at + i * 2)?;
        r[end..end + 2].copy_from_slice(&v.to_le_bytes());
    }
    Some(())
}

fn decode_runs(a: &[u8], mut vcn: u64, out: &mut Vec<Run>) -> Option<()> {
    let mut o = u16_(a, 0x20)? as usize;
    let mut lcn = 0i64;
    loop {
        let h = *a.get(o)?;
        if h == 0 {
            return Some(());
        }
        let (ln, on) = ((h & 15) as usize, (h >> 4) as usize);
        if ln > 8 || on > 8 {
            return None;
        }
        let num = |s: &[u8]| s.iter().rev().fold(0u64, |v, b| v << 8 | *b as u64);
        let len = num(a.get(o + 1..o + 1 + ln)?);
        let raw = a.get(o + 1 + ln..o + 1 + ln + on)?;
        if on > 0 {
            let shift = 64 - on as u32 * 8;
            lcn += ((num(raw) << shift) as i64) >> shift;
            out.push((vcn, lcn as u64, len));
        }
        vcn += len;
        o += 1 + ln + on;
    }
}

fn parse(rec: u32, r: &mut [u8], out: &mut Batch) -> Option<()> {
    fix_up(r)?;
    let flags = u16_(r, 0x16)?;
    if flags & 1 == 0 {
        return None;
    }
    let base = (u64_(r, 0x20)? & 0xFFFF_FFFF_FFFF) as u32;
    let id = if base == 0 { rec } else { base };
    if base == 0 && flags & 2 != 0 {
        out.dirs.push(rec);
    }
    let mut size = 0;
    let mut o = u16_(r, 0x14)? as usize;
    loop {
        let kind = u32_(r, o)?;
        if kind == u32::MAX {
            break;
        }
        let len = u32_(r, o + 4)? as usize;
        if len < 16 {
            break;
        }
        let a = r.get(o..o + len)?;
        let resident = a[8] == 0;
        match kind {
            0x30 if resident => {
                let c = a.get(u16_(a, 0x14)? as usize..)?;
                // Namespace 2 is only the short DOS 8.3 alias for the same file.
                if *c.get(0x41)? != 2 {
                    let n = c[0x40] as usize;
                    let w: Vec<u16> = c.get(0x42..0x42 + n * 2)?.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
                    out.names.push(Entry { rec: id, parent: (u64_(c, 0)? & 0xFFFF_FFFF_FFFF) as u32, name: String::from_utf16_lossy(&w).into() });
                }
            }
            0x80 if !resident => {
                let first = u64_(a, 0x10)?;
                // For fragmented files, the total size is only stored in the first extent.
                if first == 0 {
                    let sparse = u16_(a, 0x0C)? & 0x80FF != 0;
                    size += u64_(a, if sparse { 0x40 } else { 0x28 })?;
                }
                if id == 0 && a[9] == 0 {
                    decode_runs(a, first, &mut out.runs)?;
                }
            }
            _ => {}
        }
        o += len;
    }
    // Record 8 is $BadClus: logically spans the whole disk but allocates no real space.
    if size > 0 && id != 8 {
        out.sizes.push((id, size));
    }
    Some(())
}

pub fn scan(root: &str, prog: &Progress) -> Option<Dir> {
    let vol = open(root)?;
    let mut v = NTFS_VOLUME_DATA_BUFFER::default();
    let mut n = 0;
    unsafe { DeviceIoControl(vol.0, FSCTL_GET_NTFS_VOLUME_DATA, None, 0, Some((&mut v as *mut NTFS_VOLUME_DATA_BUFFER).cast()), size_of_val(&v) as u32, Some(&mut n), None).ok()? };
    let (cluster, rs) = (v.BytesPerCluster as u64, v.BytesPerFileRecordSegment as u64);
    let total = v.MftValidDataLength as u64;
    if cluster == 0 || !(512..=65536).contains(&rs) || total / rs > u32::MAX as u64 || cluster > CHUNK {
        return None;
    }

    let mut first = vec![0u8; rs.max(cluster) as usize];
    read(&vol, v.MftStartLcn as u64 * cluster, &mut first)?;
    let mut head = Batch::default();
    parse(0, &mut first[..rs as usize], &mut head)?;
    let mut todo = head.runs;
    let mut seen: Vec<u64> = vec![];
    let mut batches: Vec<Batch> = vec![];
    // A heavily fragmented MFT describes its tail extents in records that only show up while reading.
    while !todo.is_empty() {
        let mut jobs = vec![];
        for (vcn, lcn, len) in todo.drain(..) {
            if seen.contains(&vcn) {
                continue;
            }
            seen.push(vcn);
            let (start, end) = (vcn * cluster, ((vcn + len) * cluster).min(total));
            let mut p = start;
            while p < end {
                let l = CHUNK.min(end - p);
                jobs.push((p, lcn * cluster + (p - start), l));
                p += l;
            }
        }
        let got: Vec<Batch> = jobs
            .into_par_iter()
            .map_init(Vec::new, |buf: &mut Vec<u8>, (pos, disk, len)| {
                let mut b = Batch::default();
                // Raw volume reads must be aligned to whole clusters.
                buf.resize(len.next_multiple_of(cluster) as usize, 0);
                read(&vol, disk, buf)?;
                for (i, r) in buf[..len as usize].chunks_exact_mut(rs as usize).enumerate() {
                    parse((pos / rs) as u32 + i as u32, r, &mut b);
                }
                prog.files.fetch_add(b.names.len() as u64, Relaxed);
                prog.bytes.fetch_add(b.sizes.iter().map(|s| s.1).sum(), Relaxed);
                Some(b)
            })
            .collect::<Option<_>>()?;
        for b in &got {
            todo.extend(&b.runs);
        }
        batches.extend(got);
    }
    build(root, (total / rs) as usize, batches)
}

struct Table {
    entries: Vec<Entry>,
    /// Child entries for directory `r` live in entries[start[r]..start[r + 1]].
    start: Vec<u32>,
    size: Vec<u64>,
    is_dir: Vec<bool>,
}

fn build(root: &str, n: usize, batches: Vec<Batch>) -> Option<Dir> {
    let mut size = vec![0u64; n];
    let mut is_dir = vec![false; n];
    let mut entries = Vec::with_capacity(batches.iter().map(|b| b.names.len()).sum());
    for b in batches {
        for (r, s) in b.sizes {
            if let Some(x) = size.get_mut(r as usize) {
                *x += s;
            }
        }
        for r in b.dirs {
            if let Some(x) = is_dir.get_mut(r as usize) {
                *x = true;
            }
        }
        entries.extend(b.names.into_iter().filter(|e| e.rec != e.parent && (e.rec as usize) < n && (e.parent as usize) < n));
    }
    if !*is_dir.get(ROOT as usize)? {
        return None;
    }
    entries.par_sort_unstable_by_key(|e| (e.parent, e.rec));
    let mut start = vec![0u32; n + 1];
    for e in &entries {
        start[e.parent as usize + 1] += 1;
    }
    for i in 0..n {
        start[i + 1] += start[i];
    }
    let mut t = Table { entries, start, size, is_dir };
    let d = t.dir(ROOT, root.into(), 0);
    (d.files > 0).then_some(d)
}

impl Table {
    fn dir(&mut self, rec: u32, name: Box<str>, depth: u32) -> Dir {
        let mut d = Dir { name, ..Default::default() };
        // Guard against corrupted tables containing directory cycles.
        if depth > 1000 {
            return d;
        }
        for i in self.start[rec as usize]..self.start[rec as usize + 1] {
            let e = &mut self.entries[i as usize];
            let (r, name) = (e.rec, std::mem::take(&mut e.name));
            // The first link gets the size; additional hardlinks count as 0.
            let size = std::mem::take(&mut self.size[r as usize]);
            if self.is_dir[r as usize] {
                let c = self.dir(r, name, depth + 1);
                d.size += c.size;
                d.files += c.files;
                for k in 0..8 {
                    d.cats[k] += c.cats[k];
                }
                d.dirs.push(c);
            } else {
                let cat = category(&name, size);
                d.size += size;
                d.cats[cat as usize] += size;
                d.files += 1;
                d.items.push(File { name, size, cat });
            }
        }
        d.dirs.sort_by(|a, b| b.size.cmp(&a.size));
        d.items.sort_by(|a, b| b.size.cmp(&a.size));
        d.dirs.shrink_to_fit();
        d.items.shrink_to_fit();
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_with_negative_step() {
        let mut a = vec![0u8; 0x20];
        a.extend(0x22u16.to_le_bytes());
        a.extend([0x21, 0x10, 0x00, 0x01, 0x11, 0x08, 0xF0, 0x00]);
        let mut out = vec![];
        decode_runs(&a, 0, &mut out).unwrap();
        assert_eq!(out, vec![(0, 256, 16), (16, 240, 8)]);
    }

    fn record(parent: u64, name: &str, flags: u16, alloc: u64) -> Vec<u8> {
        let mut r = vec![0u8; 1024];
        r[..4].copy_from_slice(b"FILE");
        r[4..6].copy_from_slice(&0x30u16.to_le_bytes());
        r[6..8].copy_from_slice(&3u16.to_le_bytes());
        r[0x14..0x16].copy_from_slice(&0x38u16.to_le_bytes());
        r[0x16..0x18].copy_from_slice(&flags.to_le_bytes());
        let mut a = vec![0u8; 0x18 + 0x42 + name.len() * 2];
        a[0] = 0x30;
        a[0x14] = 0x18;
        a[0x18..0x20].copy_from_slice(&parent.to_le_bytes());
        a[0x18 + 0x40] = name.len() as u8;
        a[0x18 + 0x41] = 1;
        for (i, c) in name.encode_utf16().enumerate() {
            a[0x18 + 0x42 + i * 2..][..2].copy_from_slice(&c.to_le_bytes());
        }
        a.resize(a.len().next_multiple_of(8), 0);
        let l = a.len() as u32;
        a[4..8].copy_from_slice(&l.to_le_bytes());
        if alloc > 0 {
            let mut d = vec![0u8; 0x48];
            d[0] = 0x80;
            d[4] = 0x48;
            d[8] = 1;
            d[0x20] = 0x40;
            d[0x28..0x30].copy_from_slice(&alloc.to_le_bytes());
            a.extend(d);
        }
        a.extend([0xFF; 4]);
        r[0x38..0x38 + a.len()].copy_from_slice(&a);
        // Fixup markers at sector ends (0 = 0) already match.
        r
    }

    #[test]
    fn builds_tree_from_records() {
        let mut b = Batch::default();
        parse(5, &mut record(5, ".", 3, 0), &mut b).unwrap();
        parse(20, &mut record(5, "Games", 3, 0), &mut b).unwrap();
        parse(21, &mut record(20, "movie.mp4", 1, 8192), &mut b).unwrap();
        assert!(parse(22, &mut record(20, "deleted", 0, 4096), &mut b).is_none());
        b.names.push(Entry { rec: 21, parent: 5, name: "link.mp4".into() });
        let d = build("C:\\", 30, vec![b]).unwrap();
        assert_eq!((d.size, d.files, d.cats[1]), (8192, 2, 8192));
        assert_eq!(&*d.dirs[0].name, "Games");
    }
}
