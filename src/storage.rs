//! Filesystem boundaries, Python-compatible folder lock and exact free bytes.
use crate::catalog::Table;
use fs2::FileExt;
use sha2::{Digest, Sha256};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

const HASH_BLOCK: usize = 256 * 1024;
const LOCK: &str = ".syzygy-manager.lock";

#[cfg(windows)]
fn reparse(m: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    m.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn reparse(m: &Metadata) -> bool {
    m.file_type().is_symlink()
}

#[cfg(unix)]
fn hardlinked(m: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    m.nlink() > 1
}

#[cfg(not(unix))]
fn hardlinked(_m: &Metadata) -> bool {
    false
}

fn invalid(path: &Path) -> io::Error {
    io::Error::other(format!(
        "Not a normal file or managed directory: {}",
        path.display()
    ))
}

pub fn regular(path: &Path, mutable: bool) -> io::Result<Option<u64>> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && !reparse(&m) && (!mutable || !hardlinked(&m)) => Ok(Some(m.len())),
        Ok(_) => Err(invalid(path)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub fn normal_directory(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() && !reparse(&m) => Ok(true),
        Ok(_) => Err(invalid(path)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

pub fn checked_file(
    path: &Path,
    t: &Table,
    mut progress: impl FnMut(u64) -> io::Result<()>,
) -> io::Result<bool> {
    if regular(path, false)? != Some(t.size) {
        return Ok(false);
    }
    let mut file = File::open(path)?;
    let mut first = [0; 4];
    file.read_exact(&mut first)?;
    if first != t.kind.magic() {
        return Ok(false);
    }
    progress(4)?;
    let mut hash = Sha256::new();
    hash.update(first);
    let mut n = 4;
    let mut buffer = vec![0; HASH_BLOCK];
    loop {
        let len = file.read(&mut buffer)?;
        if len == 0 {
            break;
        }
        n += len as u64;
        if n > t.size {
            return Ok(false);
        }
        hash.update(&buffer[..len]);
        progress(n)?;
    }
    Ok(n == t.size && hash.finalize()[..] == t.digest)
}

pub fn prefix_matches(path: &Path, t: &Table) -> io::Result<bool> {
    let mut first = Vec::new();
    File::open(path)?.take(4).read_to_end(&mut first)?;
    Ok(t.kind.magic().starts_with(&first))
}

pub struct Paths {
    pub directory: PathBuf,
    pub final_file: PathBuf,
    pub partial: PathBuf,
}

impl Paths {
    pub fn new(base: &Path, t: &Table) -> Self {
        let directory = base.join(t.folder());
        let final_file = directory.join(t.name);
        let partial = directory.join(format!("{}.part", t.name));
        Self {
            directory,
            final_file,
            partial,
        }
    }
}

/// The lock persists after release so the Python and Rust programs also coordinate.
#[derive(Debug)]
pub struct LibraryLock {
    _file: File,
}

impl LibraryLock {
    pub fn acquire(base: &Path) -> io::Result<Self> {
        fs::create_dir_all(base)?;
        let path = base.join(LOCK);
        regular(&path, true)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        FileExt::try_lock_exclusive(&file).map_err(|e| {
            if e.kind() == io::ErrorKind::WouldBlock || e.raw_os_error() == Some(33) {
                io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "Another Syzygy session is writing to this library.",
                )
            } else {
                e
            }
        })?;
        Ok(Self { _file: file })
    }
}

#[derive(Debug, Clone, Default)]
pub enum Presence {
    #[default]
    Missing,
    Partial(u64),
    SizeMatch,
    Invalid,
    Unreadable(String),
}

impl Presence {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Missing => "Not installed",
            Self::Partial(_) => "Partial",
            Self::SizeMatch => "Present · not yet verified",
            Self::Invalid => "Size mismatch",
            Self::Unreadable(_) => "Cannot read",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Inventory {
    pub presence: std::collections::HashMap<&'static str, Presence>,
    pub free: u64,
    pub needed: u64,
    /// Reusable bytes based on current file lengths. Equal-size copies are not yet hashed.
    pub remaining: std::collections::HashMap<&'static str, u64>,
}

pub fn free_space(base: &Path) -> io::Result<u64> {
    let absolute = std::path::absolute(base)?;
    for current in absolute.ancestors() {
        match fs::metadata(current) {
            Ok(m) if m.is_dir() => return fs2::available_space(current),
            Ok(_) => return Err(invalid(current)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other(
        "No accessible drive or parent directory for this path.",
    ))
}

pub fn inspect_one(base: &Path, t: &Table) -> io::Result<(Presence, u64)> {
    let p = Paths::new(base, t);
    if !normal_directory(&p.directory)? {
        return Ok((Presence::Missing, t.size));
    }
    let file = regular(&p.final_file, false)?;
    let part = regular(&p.partial, true)?;
    if file == Some(t.size) {
        return Ok((Presence::SizeMatch, 0));
    }
    if let Some(n) = part {
        return Ok((Presence::Partial(n), t.size.saturating_sub(n)));
    }
    if let Some(n) = file {
        if n > 0 && n < t.size && prefix_matches(&p.final_file, t)? {
            return Ok((Presence::Partial(n), t.size - n));
        }
        return Ok((Presence::Invalid, t.size));
    }
    Ok((Presence::Missing, t.size))
}

pub fn inspect(base: &Path, tables: &[Table]) -> io::Result<Inventory> {
    let mut summary = Inventory {
        free: free_space(base)?,
        ..Inventory::default()
    };
    for t in tables {
        let (presence, needed) =
            inspect_one(base, t).unwrap_or_else(|e| (Presence::Unreadable(e.to_string()), t.size));
        summary.needed += needed;
        summary.presence.insert(t.name, presence);
        summary.remaining.insert(t.name, needed);
    }
    Ok(summary)
}

pub fn read_tree(
    base: &Path,
    mut on_file: impl FnMut(&Path, bool),
    mut on_error: impl FnMut(String),
    stop: impl Fn() -> bool,
) {
    let mut dirs = vec![base.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        if stop() {
            return;
        }
        let entries = match fs::read_dir(&dir) {
            Ok(x) => x,
            Err(e) => {
                on_error(format!("{}: {e}", dir.display()));
                continue;
            }
        };
        for entry in entries {
            if stop() {
                return;
            }
            let entry = match entry {
                Ok(x) => x,
                Err(e) => {
                    on_error(format!("{}: {e}", dir.display()));
                    continue;
                }
            };
            let path = entry.path();
            match fs::symlink_metadata(&path) {
                Ok(m) if reparse(&m) => {
                    on_file(&path, false);
                }
                Ok(m) if m.is_dir() => dirs.push(path),
                Ok(m) if m.is_file() => on_file(&path, true),
                Ok(_) => on_file(&path, false),
                Err(e) => on_error(format!("{}: {e}", path.display())),
            }
        }
    }
}
