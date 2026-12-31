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

/// A portable directory/file stem for per-app logs and cluster control sockets.
/// Keep common names readable. Escape other bytes (including uppercase letters)
/// so names stay distinct on case-insensitive filesystems as well.
pub fn app_path_component(name: &str) -> String {
    use std::fmt::Write;
    let mut result = String::new();
    for byte in name.bytes() {
        match byte {
            b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' => result.push(char::from(byte)),
            _ => write!(result, "~{byte:02x}").unwrap(),
        }
    }
    if matches!(result.as_str(), "" | "con" | "prn" | "aux" | "nul")
        || matches!(
            result
                .strip_prefix("com")
                .or_else(|| result.strip_prefix("lpt")),
            Some("0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
        )
    {
        result.insert(0, '~');
    }
    if result.len() > 200 {
        result.truncate(180);
        write!(result, "~~{:016x}", crate::locks::app_name_hash(name)).unwrap();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_names_remain_distinct() {
        assert_eq!(app_path_component("api-v2_1"), "api-v2_1");
        let names = ["a.b", "a_b", "A_B", "a~2eb", "测试", "调度", "con", "com1"];
        let paths: std::collections::HashSet<_> = names
            .map(|name| app_path_component(name).to_lowercase())
            .into();
        assert_eq!(paths.len(), names.len());
        assert!(!paths.contains("con"));
        assert!(!paths.contains("com1"));
        let long = "应用".repeat(100);
        assert!(app_path_component(&long).len() <= 200);
        assert_ne!(app_path_component(&long), app_path_component(&(long + "1")));
    }
}
