use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const KEYS: &[&str] = &[
    "PATH",
    "PATHEXT",
    "HOME",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "PROCWATCH_HOME",
    "PROCWATCH_NODE_PATH",
    "PROCWATCH_NODE_SUPPORT_LOADER",
    "PROCWATCH_CLUSTER_SHIM",
    "PROCWATCH_ENV",
    "NODE_ENV",
];

pub fn path() -> Result<PathBuf> {
    Ok(std::path::absolute(procwatch_platform::procwatch_home())?.join("service/environment.json"))
}

/// Persist only runtime lookup/context variables. App secrets belong in app config.
pub fn save() -> Result<()> {
    let mut values = BTreeMap::new();
    for &key in KEYS {
        let value = std::env::var_os(key).or_else(|| {
            key.strip_prefix("PROCWATCH_")
                .and_then(|suffix| std::env::var_os(format!("PROMON_{suffix}")))
        });
        if let Some(value) = value {
            values.insert(
                key.to_owned(),
                value
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("{key} is not valid Unicode"))?,
            );
        }
    }
    values.insert(
        "PROCWATCH_HOME".into(),
        std::path::absolute(procwatch_platform::procwatch_home())?
            .to_string_lossy()
            .into_owned(),
    );
    if !values.contains_key("PROCWATCH_NODE_PATH") {
        if let Some(node) = procwatch_platform::find_program("node", None) {
            values.insert(
                "PROCWATCH_NODE_PATH".into(),
                node.to_string_lossy().into_owned(),
            );
        }
    }
    // Service working directories differ from the installing shell.
    if let Some(value) = values.get_mut("PATH") {
        let paths = std::env::split_paths(value)
            .map(|path| {
                std::path::absolute(if path.as_os_str().is_empty() {
                    PathBuf::from(".")
                } else {
                    path
                })
            })
            .collect::<std::io::Result<Vec<_>>>()?;
        *value = std::env::join_paths(paths)?
            .into_string()
            .map_err(|_| anyhow::anyhow!("PATH is not valid Unicode"))?;
    }
    for key in [
        "PROCWATCH_NODE_PATH",
        "PROCWATCH_NODE_SUPPORT_LOADER",
        "PROCWATCH_CLUSTER_SHIM",
    ] {
        if let Some(value) = values.get_mut(key) {
            *value = std::fs::canonicalize(&*value)
                .with_context(|| format!("invalid {key}"))?
                .to_string_lossy()
                .into_owned();
        }
    }
    write(&path()?, &values)
}

fn write(path: &Path, values: &BTreeMap<String, String>) -> Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(path.parent().context("missing environment directory")?)?;
    let staging = path.with_extension(format!("{}.tmp", std::process::id()));
    let result = (|| -> Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&staging)?;
        file.write_all(&serde_json::to_vec_pretty(values)?)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&staging, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&staging);
    }
    result?;
    Ok(())
}

pub fn read(path: &Path) -> Result<BTreeMap<String, String>> {
    let values: BTreeMap<String, String> = serde_json::from_slice(
        &std::fs::read(path)
            .with_context(|| format!("cannot read service environment {}", path.display()))?,
    )?;
    for (key, value) in &values {
        anyhow::ensure!(
            KEYS.contains(&key.as_str()) && !value.contains('\0'),
            "invalid service environment variable: {key}"
        );
    }
    anyhow::ensure!(
        values
            .get("PROCWATCH_HOME")
            .is_some_and(|home| Path::new(home).is_absolute()),
        "service environment requires an absolute PROCWATCH_HOME"
    );
    Ok(values)
}

/// Called before the Tokio runtime (and any worker threads) is created.
pub fn restore(path: &Path) -> Result<()> {
    for (key, value) in read(path)? {
        std::env::set_var(key, value);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_roundtrip_preserves_special_characters_and_is_restricted() {
        let path =
            std::env::temp_dir().join(format!("procwatch-service-env-{}.json", std::process::id()));
        let values = BTreeMap::from([
            (
                "PROCWATCH_HOME".into(),
                std::env::temp_dir().to_string_lossy().into_owned(),
            ),
            ("PATH".into(), "paths with spaces;quotes\" & $ %\n".into()),
            ("PROCWATCH_ENV".into(), "production".into()),
        ]);
        write(&path, &values).unwrap();
        assert_eq!(read(&path).unwrap(), values);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let mut invalid = values;
        invalid.insert("LD_PRELOAD".into(), "arbitrary.so".into());
        write(&path, &invalid).unwrap();
        assert!(read(&path).is_err());
        std::fs::remove_file(path).unwrap();
    }
}
