use std::path::PathBuf;

use directories::BaseDirs;

pub fn procwatch_home() -> PathBuf {
    let home = std::env::var_os("PROCWATCH_HOME")
        .or_else(|| std::env::var_os("PROMON_HOME"))
        .map(PathBuf::from)
        .or_else(|| BaseDirs::new().map(|dirs| dirs.home_dir().join(".procwatch")))
        .unwrap_or_else(|| PathBuf::from(".procwatch"));
    std::path::absolute(&home).unwrap_or(home)
}

pub fn state_dir() -> PathBuf {
    procwatch_home().join("state")
}

pub fn logs_dir() -> PathBuf {
    procwatch_home().join("logs")
}
/// Hold this file for the lifetime of the daemon to prevent competing supervisors.
pub fn lock_daemon() -> std::io::Result<std::fs::File> {
    let dir = procwatch_home().join("daemon");
    std::fs::create_dir_all(&dir)?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("daemon.lock"))?;
    fs2::FileExt::try_lock_exclusive(&file)?;
    Ok(file)
}
