use std::path::Path;

use procwatch_core::{ProcwatchError, ProcwatchResult};
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct PackageJson {
    #[serde(rename = "packageManager")]
    pub package_manager: Option<String>,
    pub scripts: Option<std::collections::BTreeMap<String, String>>,
}

pub fn read_package_json(cwd: &Path) -> ProcwatchResult<Option<PackageJson>> {
    read_package_json_at(cwd)
}

pub fn package_manager_from_workspace(
    cwd: &Path,
    package: Option<&PackageJson>,
) -> ProcwatchResult<Option<String>> {
    if let Some(manager) = package_manager_from_package_json(package) {
        return Ok(Some(manager));
    }

    for dir in cwd.ancestors().skip(1) {
        let Some(package) = read_package_json_at(dir)? else {
            continue;
        };
        if let Some(manager) = package_manager_from_package_json(Some(&package)) {
            return Ok(Some(manager));
        }
    }

    Ok(None)
}

fn read_package_json_at(dir: &Path) -> ProcwatchResult<Option<PackageJson>> {
    let path = dir.join("package.json");
    if !path.exists() {
        return Ok(None);
    }

    let raw = std::fs::read_to_string(&path).map_err(ProcwatchError::Io)?;
    let package = serde_json::from_str(&raw).map_err(ProcwatchError::Json)?;
    Ok(Some(package))
}

pub fn package_manager_from_package_json(package: Option<&PackageJson>) -> Option<String> {
    package
        .and_then(|package| package.package_manager.as_deref())
        .and_then(|value| value.split('@').next())
        .map(ToOwned::to_owned)
}
