use std::fs::{File, OpenOptions};
use std::io;
use std::path::PathBuf;

pub(crate) fn app_name_hash(name: &str) -> u64 {
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in name.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
    }
    hash
}

/// Stable, bounded filenames; distinct unsafe path characters cannot alias by sanitizing.
pub fn app_lock_path(name: &str, kind: &str) -> io::Result<PathBuf> {
    let hash = app_name_hash(name);
    let dir = crate::state_dir().join("locks");
    std::fs::create_dir_all(&dir)?;
    Ok(std::fs::canonicalize(dir)?.join(format!("{hash:016x}.{kind}.lock")))
}

pub fn open_lock(path: &std::path::Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
}

pub fn try_lock(file: &File) -> io::Result<()> {
    fs2::FileExt::try_lock_exclusive(file)
}

pub fn lock_contended(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::WouldBlock
        || error.raw_os_error() == fs2::lock_contended_error().raw_os_error()
}
