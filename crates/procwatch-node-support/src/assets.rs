use std::path::{Path, PathBuf};

#[derive(Debug)]
pub(crate) enum AssetLookupError {
    ConfiguredMissing {
        variable: &'static str,
        path: PathBuf,
    },
    Missing {
        name: &'static str,
        searched: Vec<PathBuf>,
    },
}

impl AssetLookupError {
    pub(crate) fn message(&self) -> String {
        match self {
            Self::ConfiguredMissing { variable, path } => {
                format!("{variable} points to missing file: {}", path.display())
            }
            Self::Missing { name, searched } => format!(
                "{name} not found; searched {}",
                searched
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }
}

pub(crate) fn node_support_loader_path() -> Result<PathBuf, AssetLookupError> {
    let workspace = workspace_root();
    let fallback = workspace.as_ref().map(|root| {
        root.join("packages")
            .join("node-support")
            .join("dist")
            .join("config-loader.js")
    });

    resolve_asset(
        "node support config loader",
        &[
            "PROCWATCH_NODE_SUPPORT_LOADER",
            "PROMON_NODE_SUPPORT_LOADER",
        ],
        &["node-support", "config-loader.js"],
        fallback,
    )
}

pub(crate) fn cluster_shim_path() -> Result<PathBuf, AssetLookupError> {
    let workspace = workspace_root();
    let fallback = workspace.as_ref().map(|root| {
        root.join("packages")
            .join("cluster-shim")
            .join("dist")
            .join("index.js")
    });

    resolve_asset(
        "cluster shim",
        &["PROCWATCH_CLUSTER_SHIM", "PROMON_CLUSTER_SHIM"],
        &["cluster-shim", "index.js"],
        fallback,
    )
}

fn resolve_asset<I>(
    name: &'static str,
    env_vars: &[&'static str],
    components: &[&str],
    fallback_candidates: I,
) -> Result<PathBuf, AssetLookupError>
where
    I: IntoIterator<Item = PathBuf>,
{
    for variable in env_vars {
        if let Some(path) = std::env::var_os(variable).map(PathBuf::from) {
            if path.is_file() {
                return Ok(std::path::absolute(&path).unwrap_or(path));
            }
            return Err(AssetLookupError::ConfiguredMissing { variable, path });
        }
    }

    let mut searched = installed_asset_candidates_from_current_exe(components);
    searched.extend(fallback_candidates);

    for path in &searched {
        if path.is_file() {
            return Ok(path.clone());
        }
    }

    Err(AssetLookupError::Missing { name, searched })
}

fn installed_asset_candidates_from_current_exe(components: &[&str]) -> Vec<PathBuf> {
    let Ok(exe) = std::env::current_exe() else {
        return Vec::new();
    };
    let Some(exe_dir) = exe.parent() else {
        return Vec::new();
    };

    installed_asset_candidates(exe_dir, components)
}

fn installed_asset_candidates(exe_dir: &Path, components: &[&str]) -> Vec<PathBuf> {
    let mut candidates = Vec::new();

    candidates.push(join_components(
        exe_dir.join("lib").join("procwatch"),
        components,
    ));

    if let Some(prefix) = exe_dir.parent() {
        candidates.push(join_components(
            prefix.join("lib").join("procwatch"),
            components,
        ));
        candidates.push(join_components(
            prefix.join("share").join("procwatch"),
            components,
        ));
    }

    candidates
}

fn join_components(mut path: PathBuf, components: &[&str]) -> PathBuf {
    for component in components {
        path.push(component);
    }
    path
}

fn workspace_root() -> Option<PathBuf> {
    if !cfg!(any(test, debug_assertions)) {
        return None;
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_asset_candidates_include_homebrew_prefix_layout() {
        let exe_dir = Path::new("/opt/homebrew/Cellar/procwatch/0.1.0/bin");
        let candidates = installed_asset_candidates(exe_dir, &["node-support", "config-loader.js"]);

        assert!(candidates.contains(&PathBuf::from(
            "/opt/homebrew/Cellar/procwatch/0.1.0/lib/procwatch/node-support/config-loader.js"
        )));
    }

    #[test]
    fn installed_asset_candidates_include_user_local_prefix_layout() {
        let exe_dir = Path::new("/Users/example/.local/bin");
        let candidates = installed_asset_candidates(exe_dir, &["cluster-shim", "index.js"]);

        assert!(candidates.contains(&PathBuf::from(
            "/Users/example/.local/lib/procwatch/cluster-shim/index.js"
        )));
    }

    #[test]
    fn installed_asset_candidates_include_windows_adjacent_layout() {
        let exe_dir = Path::new("C:/Users/example/AppData/Local/Programs/Procwatch");
        let candidates = installed_asset_candidates(exe_dir, &["cluster-shim", "index.js"]);

        assert!(candidates.contains(&PathBuf::from(
            "C:/Users/example/AppData/Local/Programs/Procwatch/lib/procwatch/cluster-shim/index.js"
        )));
    }
}
