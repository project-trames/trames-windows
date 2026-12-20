// SPDX-License-Identifier: GPL-3.0-or-later
//! Handle-relative Windows directory shares. The FUSE ABI stays in process:
//! no guest helper, socket, polling, or copy of the directory.
use super::product;
use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    io,
    os::windows::{
        fs::{FileExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle},
    },
    path::Path,
    ptr,
    sync::{Arc, Mutex},
};
use trames_distro::{
    environment::{self as model, Grant, Manifest},
    registry::{self, Registry},
};
use trames_vfs::{fuse::NativeFilesystem, Errno, Vfs};
use windows_sys::{
    Wdk::{Foundation::OBJECT_ATTRIBUTES, Storage::FileSystem as nt},
    Win32::{
        Foundation::{RtlNtStatusToDosError, UNICODE_STRING},
        Storage::FileSystem::*,
        System::IO::IO_STATUS_BLOCK,
    },
};

type Result<T> = std::result::Result<T, Errno>;
const SHARING: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

pub(super) fn grant(
    r: &Registry,
    name: &str,
    alias: &str,
    source: Option<(&str, &str)>,
) -> product::Result<()> {
    if alias.is_empty()
        || !alias
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err("share alias must contain only letters, digits, - or _".into());
    }
    let directory = product::selected(r, name)?;
    let _lock = r.metadata_lock()?;
    let config = registry::load(&directory)?;
    let mut grant = super::networks::grants(&directory, &config)?;
    if let Some((path, mode)) = source {
        let readonly = match mode {
            "ro" => true,
            "rw" => false,
            _ => return Err("expected ro or rw".into()),
        };
        let host = Path::new(path).canonicalize()?;
        root(&host)?;
        grant.shares.insert(
            alias.into(),
            model::Share {
                host: host.to_str().ok_or("invalid share path")?.into(),
                readonly,
            },
        );
    } else {
        grant.shares.remove(alias).ok_or("unknown share")?;
    }
    registry::atomic_write(
        &directory.join("grants.toml"),
        model::encode(&model::Authorization {
            environment_uuid: config.environment.uuid,
            grant,
        })?
        .as_bytes(),
    )?;
    println!("Host grants updated. Changes apply on next start.");
    Ok(())
}

pub(super) fn attach(v: &mut Vfs, m: &Manifest, g: &Grant) -> product::Result<()> {
    if m.mounts
        .iter()
        .any(|item| item.share.is_none() || item.target == "/")
    {
        return Err("Windows mounts need a granted alias and a non-root target".into());
    }
    for item in g.mounts(m)? {
        let path = Path::new(item.host.as_deref().ok_or("missing resolved source")?);
        let backend = Share::new(root(path)?, item.readonly);
        trames_vfs::rootfs::mkdirs(v, item.target.as_bytes())?;
        v.mount_native(item.target.as_bytes(), item.readonly, Arc::new(backend))
            .map_err(|err| format!("mount {}: {err}", item.target))?;
    }
    Ok(())
}

fn root(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    use std::os::windows::fs::MetadataExt;
    let m = file.metadata()?;
    if !m.is_dir() || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other("expected an ordinary directory"));
    }
    Ok(file)
}
fn errno(error: io::Error) -> Errno {
    Errno(match error.raw_os_error() {
        Some(2 | 3 | 303) => 2,
        Some(5 | 1314) => 13,
        Some(32 | 33) => 16,
        Some(80 | 183) => 17,
        Some(87 | 123) => 22,
        Some(112) => 28,
        Some(145) => 39,
        Some(267) => 20,
        Some(206) => 36,
        _ => 5,
    })
}
fn last() -> Errno {
    errno(io::Error::last_os_error())
}
fn component(name: &[u8]) -> Result<Vec<u16>> {
    let s = std::str::from_utf8(name).map_err(|_| Errno(84))?;
    if s.is_empty()
        || s.ends_with(['.', ' '])
        || s.contains(['/', '\\', ':', '\0', '*', '?', '"', '<', '>', '|'])
    {
        return Err(Errno(22));
    }
    let wide: Vec<_> = s.encode_utf16().collect();
    if wide.len() > 255 {
        return Err(Errno(36));
    }
    Ok(wide)
}
fn info(file: &File) -> Result<BY_HANDLE_FILE_INFORMATION> {
    let mut i = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: valid handle and initialized output of the expected size.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut i) } == 0 {
        return Err(last());
    }
    if i.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (i.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 && i.nNumberOfLinks > 1)
    {
        return Err(Errno(13));
    }
    Ok(i)
}
fn child(parent: &File, name: &[u8], access: u32, create: Option<bool>) -> Result<File> {
    relative(parent, component(name)?, access, create)
}
fn relative(parent: &File, mut wide: Vec<u16>, access: u32, create: Option<bool>) -> Result<File> {
    let len = (wide.len() * 2) as u16;
    let text = UNICODE_STRING {
        Length: len,
        MaximumLength: len,
        Buffer: wide.as_mut_ptr(),
    };
    let attrs = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &text,
        Attributes: 0x40,
        ..Default::default()
    };
    let mut handle = ptr::null_mut();
    let kind = match create {
        Some(true) => nt::FILE_DIRECTORY_FILE,
        Some(false) => nt::FILE_NON_DIRECTORY_FILE,
        None => 0,
    };
    // SAFETY: one counted component relative to a retained parent. Never
    // follow a junction/symlink, even if replaced during the operation.
    let status = unsafe {
        nt::NtCreateFile(
            &mut handle,
            access | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            &attrs,
            &mut IO_STATUS_BLOCK::default(),
            ptr::null(),
            FILE_ATTRIBUTE_NORMAL,
            SHARING,
            if create.is_some() {
                nt::FILE_CREATE
            } else {
                nt::FILE_OPEN
            },
            kind | nt::FILE_OPEN_REPARSE_POINT | nt::FILE_SYNCHRONOUS_IO_NONALERT,
            ptr::null(),
            0,
        )
    };
    if status < 0 {
        // SAFETY: pure conversion of a returned NTSTATUS.
        return Err(errno(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(status) } as i32,
        )));
    }
    // SAFETY: successful NtCreateFile transfers a new handle.
    let file = unsafe { File::from_raw_handle(handle) };
    info(&file)?;
    Ok(file)
}
fn reopen(file: &File, access: u32) -> Result<File> {
    // A zero-length NT name reopens a pinned object with a fresh cursor.
    relative(file, Vec::new(), access, None)
}

fn remove(parent: &File, name: &[u8], dir: bool) -> Result<()> {
    let f = child(parent, name, DELETE, None)?;
    if (info(&f)?.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != dir {
        return Err(Errno(if dir { 20 } else { 21 }));
    }
    let flags = FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS;
    // SAFETY: FileDispositionInfoEx consumes a single DWORD.
    if unsafe {
        SetFileInformationByHandle(
            f.as_raw_handle(),
            FileDispositionInfoEx,
            ptr::from_ref(&flags).cast(),
            4,
        )
    } == 0
    {
        return Err(last());
    }
    Ok(())
}
fn rename(parent: &File, old: &[u8], target: &File, new: &[u8], replace: bool) -> Result<()> {
    let file = child(parent, old, DELETE, None)?;
    let wide = component(new)?;
    let mut buf = [0u64; 68];
    // SAFETY: aligned storage fits FILE_RENAME_INFO and 255 UTF-16 code units.
    unsafe {
        let p = buf.as_mut_ptr().cast::<FILE_RENAME_INFO>();
        (*p).Anonymous.Flags = 2 | u32::from(replace); // POSIX semantics, optional replace
        (*p).RootDirectory = target.as_raw_handle();
        (*p).FileNameLength = (wide.len() * 2) as u32;
        ptr::copy_nonoverlapping(
            wide.as_ptr(),
            ptr::addr_of_mut!((*p).FileName).cast(),
            wide.len(),
        );
        // The Win32 wrapper expects an absolute destination. NT accepts
        // a single name relative to the already-authorized target directory.
        let status = nt::NtSetInformationFile(
            file.as_raw_handle(),
            &mut IO_STATUS_BLOCK::default(),
            p.cast(),
            size_of_val(&buf) as u32,
            nt::FileRenameInformationEx,
        );
        if status < 0 {
            return Err(errno(io::Error::from_raw_os_error(
                RtlNtStatusToDosError(status) as i32,
            )));
        }
    }
    Ok(())
}
fn directory(file: &File) -> Result<Vec<Vec<u8>>> {
    let f = reopen(file, FILE_GENERIC_READ)?;
    let mut entries = vec![dirent(1, 1, 4, b"."), dirent(1, 2, 4, b"..")];
    let mut buf = vec![0u64; 8192];
    loop {
        // SAFETY: fresh directory cursor, aligned 64 KiB output buffer.
        if unsafe {
            GetFileInformationByHandleEx(
                f.as_raw_handle(),
                FileIdBothDirectoryInfo,
                buf.as_mut_ptr().cast(),
                65536,
            )
        } == 0
        {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(18) {
                break;
            }
            return Err(errno(err));
        }
        let mut at = 0usize;
        loop {
            if at + size_of::<FILE_ID_BOTH_DIR_INFO>() > 65536 || at % 8 != 0 {
                return Err(Errno(5));
            }
            // SAFETY: checked header size/alignment, then name bounds.
            let row = unsafe {
                &*buf
                    .as_ptr()
                    .cast::<u8>()
                    .add(at)
                    .cast::<FILE_ID_BOTH_DIR_INFO>()
            };
            let start = at + std::mem::offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
            let bytes = row.FileNameLength as usize;
            if start + bytes > 65536 || bytes % 2 != 0 {
                return Err(Errno(5));
            }
            let raw = unsafe {
                std::slice::from_raw_parts(
                    buf.as_ptr().cast::<u8>().add(start).cast::<u16>(),
                    bytes / 2,
                )
            };
            if row.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
                if let Ok(name) = String::from_utf16(raw) {
                    if component(name.as_bytes()).is_ok() {
                        let kind = if row.FileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
                            4
                        } else {
                            8
                        };
                        entries.push(dirent(
                            row.FileId as u64,
                            entries.len() as u64 + 1,
                            kind,
                            name.as_bytes(),
                        ));
                    }
                }
            }
            if row.NextEntryOffset == 0 {
                break;
            }
            at += row.NextEntryOffset as usize;
        }
    }
    Ok(entries)
}
fn dirent(ino: u64, off: u64, kind: u32, name: &[u8]) -> Vec<u8> {
    let mut out = vec![0; (24 + name.len()).next_multiple_of(8)];
    put(&mut out, 0, ino);
    put(&mut out, 8, off);
    put32(&mut out, 16, name.len() as u32);
    put32(&mut out, 20, kind);
    out[24..24 + name.len()].copy_from_slice(name);
    out
}

fn put(b: &mut [u8], i: usize, n: u64) {
    b[i..i + 8].copy_from_slice(&n.to_le_bytes())
}
fn put32(b: &mut [u8], i: usize, n: u32) {
    b[i..i + 4].copy_from_slice(&n.to_le_bytes())
}
fn word(b: &[u8], i: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        b.get(i..i + 4).ok_or(Errno(22))?.try_into().unwrap(),
    ))
}
fn long(b: &[u8], i: usize) -> Result<u64> {
    Ok(u64::from_le_bytes(
        b.get(i..i + 8).ok_or(Errno(22))?.try_into().unwrap(),
    ))
}
fn name(b: &[u8], offset: usize) -> Result<&[u8]> {
    b.get(offset..)
        .and_then(|v| v.strip_suffix(&[0]))
        .ok_or(Errno(22))
}
fn pair(hi: u32, lo: u32) -> u64 {
    (hi as u64) << 32 | lo as u64
}
fn attrs(i: &BY_HANDLE_FILE_INFORMATION, readonly: bool) -> [u8; 88] {
    let mut a = [0; 88];
    put(&mut a, 0, pair(i.nFileIndexHigh, i.nFileIndexLow));
    let len = pair(i.nFileSizeHigh, i.nFileSizeLow);
    put(&mut a, 8, len);
    put(&mut a, 16, len.div_ceil(512));
    for (n, t) in [i.ftLastAccessTime, i.ftLastWriteTime, i.ftLastWriteTime]
        .iter()
        .enumerate()
    {
        let ticks = pair(t.dwHighDateTime, t.dwLowDateTime).saturating_sub(116444736000000000);
        put(&mut a, 24 + n * 8, ticks / 10000000);
        put32(&mut a, 48 + n * 4, (ticks % 10000000) as u32 * 100);
    }
    let mode = if i.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        0o40777
    } else {
        0o100666
    };
    put32(
        &mut a,
        60,
        if readonly || i.dwFileAttributes & FILE_ATTRIBUTE_READONLY != 0 {
            mode & !0o222
        } else {
            mode
        },
    );
    put32(&mut a, 64, i.nNumberOfLinks);
    put32(&mut a, 80, 4096);
    a
}
struct Open {
    file: File,
    entries: Option<Vec<Vec<u8>>>,
}
struct Node {
    file: Arc<File>,
    lookups: u64,
}
#[derive(Default)]
struct Table {
    nodes: HashMap<u64, Node>,
    opens: HashMap<u64, Arc<Open>>,
    next: u64,
}
struct Share {
    table: Mutex<Table>,
    readonly: bool,
}
impl Share {
    fn new(root: File, readonly: bool) -> Self {
        let mut table = Table::default();
        table.nodes.insert(
            1,
            Node {
                file: Arc::new(root),
                lookups: 1,
            },
        );
        Self {
            readonly,
            table: Mutex::new(table),
        }
    }
    fn file(&self, id: u64) -> Result<Arc<File>> {
        self.table
            .lock()
            .unwrap()
            .nodes
            .get(&id)
            .map(|n| n.file.clone())
            .ok_or(Errno(116))
    }
    fn opened(&self, b: &[u8]) -> Result<Arc<Open>> {
        self.table
            .lock()
            .unwrap()
            .opens
            .get(&long(b, 0)?)
            .cloned()
            .ok_or(Errno(9))
    }
    fn entry(&self, file: File) -> Result<Vec<u8>> {
        let i = info(&file)?;
        let id = pair(i.nFileIndexHigh, i.nFileIndexLow);
        if id <= 1 {
            return Err(Errno(75));
        }
        let mut out = vec![0; 128];
        put(&mut out, 0, id);
        out[40..].copy_from_slice(&attrs(&i, self.readonly));
        let mut t = self.table.lock().unwrap();
        let node = t.nodes.entry(id).or_insert_with(|| Node {
            file: Arc::new(file),
            lookups: 0,
        });
        node.lookups += 1;
        Ok(out)
    }
    fn open(&self, file: File, dir: bool) -> Result<Vec<u8>> {
        let entries = if dir { Some(directory(&file)?) } else { None };
        let mut t = self.table.lock().unwrap();
        t.next += 1;
        let fh = t.next;
        t.opens.insert(fh, Arc::new(Open { file, entries }));
        let mut out = vec![0; 16];
        put(&mut out, 0, fh);
        if !dir {
            put32(&mut out, 8, 1)
        } // FOPEN_DIRECT_IO: host writes visible without a cache timeout
        Ok(out)
    }
    fn access(&self, flags: u32) -> Result<u32> {
        if self.readonly && flags & (3 | 0x200) != 0 {
            return Err(Errno(30));
        }
        Ok(match flags & 3 {
            0 => FILE_GENERIC_READ,
            1 => FILE_GENERIC_WRITE,
            2 => FILE_GENERIC_READ | FILE_GENERIC_WRITE,
            _ => return Err(Errno(22)),
        })
    }
}
impl NativeFilesystem for Share {
    fn request(&self, op: u32, id: u64, b: &[u8]) -> Result<Vec<u8>> {
        if self.readonly && matches!(op, 4 | 6 | 8..=13 | 16 | 21 | 24 | 35 | 43 | 45 | 47) {
            return Err(Errno(30));
        }
        match op {
            2 => {
                let mut t = self.table.lock().unwrap();
                if let Some(node) = t.nodes.get_mut(&id) {
                    node.lookups = node.lookups.saturating_sub(long(b, 0)?);
                    if id != 1 && node.lookups == 0 {
                        t.nodes.remove(&id);
                    }
                }
                return Ok(vec![]);
            }
            18 | 29 => {
                self.table.lock().unwrap().opens.remove(&long(b, 0)?);
                return Ok(vec![]);
            }
            25 | 30 => return Ok(vec![]),
            20 => {
                let opened = self.opened(b)?;
                if !self.readonly {
                    match opened.file.sync_all() {
                        Err(e) if e.raw_os_error() != Some(5) => return Err(errno(e)),
                        _ => (),
                    }
                }
                return Ok(vec![]);
            }
            15 | 16 | 28 => {
                let opened = self.opened(b)?;
                let offset = long(b, 8)?;
                let size = word(b, 16)? as usize;
                if op == 28 {
                    let mut out = Vec::new();
                    for item in opened
                        .entries
                        .as_ref()
                        .ok_or(Errno(20))?
                        .iter()
                        .skip(offset as usize)
                    {
                        if out.len() + item.len() > size {
                            break;
                        }
                        out.extend_from_slice(item)
                    }
                    return Ok(out);
                }
                if op == 15 {
                    let mut out = vec![0; size];
                    let n = opened.file.seek_read(&mut out, offset).map_err(errno)?;
                    out.truncate(n);
                    return Ok(out);
                }
                let data = b.get(40..40 + size).ok_or(Errno(22))?;
                let n = opened.file.seek_write(data, offset).map_err(errno)?;
                return Ok((n as u64).to_le_bytes().to_vec());
            }
            _ => (),
        }
        let file = self.file(id)?;
        match op {
            1 => self.entry(child(&file, name(b, 0)?, 0, None)?),
            3 | 4 => {
                if op == 4 {
                    let valid = word(b, 0)?;
                    if valid & 7 != 0 {
                        return Err(Errno(95));
                    }
                    if valid & 8 != 0 {
                        reopen(&file, FILE_GENERIC_WRITE)?
                            .set_len(long(b, 16)?)
                            .map_err(errno)?;
                    }
                    if valid & 0x1b0 != 0 {
                        let mut times = std::fs::FileTimes::new();
                        for (bit, at, ns) in [(16, 32, 56), (32, 40, 60)] {
                            if valid & bit == 0 {
                                continue;
                            }
                            let t = if valid & (bit << 3) != 0 {
                                std::time::SystemTime::now()
                            } else {
                                let nanos = word(b, ns)?;
                                if nanos >= 1_000_000_000 {
                                    return Err(Errno(22));
                                }
                                std::time::UNIX_EPOCH
                                    .checked_add(std::time::Duration::new(long(b, at)?, nanos))
                                    .ok_or(Errno(75))?
                            };
                            times = if bit == 16 {
                                times.set_accessed(t)
                            } else {
                                times.set_modified(t)
                            };
                        }
                        reopen(&file, FILE_WRITE_ATTRIBUTES | FILE_READ_ATTRIBUTES)?
                            .set_times(times)
                            .map_err(errno)?;
                    }
                }
                let mut out = vec![0; 104];
                out[16..].copy_from_slice(&attrs(&info(&file)?, self.readonly));
                Ok(out)
            }
            8 | 9 => {
                if op == 8 && word(b, 0)? & 0o170000 != 0o100000 {
                    return Err(Errno(95));
                }
                self.entry(child(
                    &file,
                    name(b, if op == 8 { 16 } else { 8 })?,
                    0,
                    Some(op == 9),
                )?)
            }
            10 | 11 => {
                remove(&file, name(b, 0)?, op == 11)?;
                Ok(vec![])
            }
            12 | 45 => {
                let dest = self.file(long(b, 0)?)?;
                let flags = if op == 45 { word(b, 8)? } else { 0 };
                if flags > 1 {
                    return Err(Errno(95));
                }
                let names = name(b, if op == 45 { 16 } else { 8 })?;
                let split = names.iter().position(|&x| x == 0).ok_or(Errno(22))?;
                rename(
                    &file,
                    &names[..split],
                    &dest,
                    &names[split + 1..],
                    flags == 0,
                )?;
                Ok(vec![])
            }
            14 => {
                let flags = word(b, 0)?;
                let handle = reopen(&file, self.access(flags)?)?;
                if flags & 0x200 != 0 {
                    handle.set_len(0).map_err(errno)?
                }
                self.open(handle, false)
            }
            17 => {
                // FILE_FS_FULL_SIZE_INFORMATION: three allocation counts
                // followed by sectors per unit and bytes per sector.
                let mut volume = [0u64; 4];
                // SAFETY: synchronous handle, aligned output of the ABI size.
                let status = unsafe {
                    nt::NtQueryVolumeInformationFile(
                        file.as_raw_handle(),
                        &mut IO_STATUS_BLOCK::default(),
                        volume.as_mut_ptr().cast(),
                        32,
                        nt::FileFsFullSizeInformation,
                    )
                };
                if status != 0 {
                    return Err(Errno(5));
                }
                let block = (volume[3] as u32)
                    .checked_mul((volume[3] >> 32) as u32)
                    .ok_or(Errno(75))?;
                let mut out = vec![0; 80];
                put(&mut out, 0, volume[0]);
                put(&mut out, 8, volume[2]);
                put(&mut out, 16, volume[1]);
                put32(&mut out, 40, block);
                put32(&mut out, 44, 255);
                put32(&mut out, 48, block);
                Ok(out)
            }
            27 => self.open(file.try_clone().map_err(errno)?, true),
            34 => {
                if self.readonly && word(b, 0)? & 2 != 0 {
                    Err(Errno(30))
                } else {
                    Ok(vec![])
                }
            }
            35 => {
                let f = child(&file, name(b, 16)?, self.access(word(b, 0)?)?, Some(false))?;
                let mut out = self.entry(f.try_clone().map_err(errno)?)?;
                out.extend(self.open(f, false)?);
                Ok(out)
            }
            _ => Err(Errno(38)),
        }
    }
}
