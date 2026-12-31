use std::path::{Path, PathBuf};

use procwatch_core::{ProcwatchError, ProcwatchResult};
use tokio::process::Command;
use which::which;

use crate::assets;

pub async fn load_js_config(path: &Path) -> ProcwatchResult<serde_json::Value> {
    let loader = loader_path()?;
    let node = node_executable()?;
    let selected_env = std::env::var("PROCWATCH_ENV")
        .ok()
        .or_else(|| std::env::var("PROMON_ENV").ok())
        .or_else(|| std::env::var("NODE_ENV").ok())
        .filter(|value| !value.trim().is_empty());

    let candidates = config_loader_candidates(path);
    let mut first_error = None;
    for args in candidates {
        let mut command = Command::new(&node);
        command
            .args(args)
            .arg(&loader)
            .arg(path)
            .env("PROCWATCH_CONFIG_JSON_SEQ", "1");
        if let Some(cwd) = path.parent() {
            command.current_dir(cwd);
        }
        if let Some(value) = &selected_env {
            command.env("NODE_ENV", value);
        }

        let output = command.output().await.map_err(ProcwatchError::Io)?;
        if output.status.success() {
            return parse_config_output(&output.stdout);
        }

        // A missing optional TS fallback must not mask the config's own error.
        if first_error.is_none() && !output.stderr.is_empty() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let message = stderr.lines().rev().find_map(|line| {
                let value = serde_json::from_str::<serde_json::Value>(line).ok()?;
                Some(value.get("error")?.as_str()?.to_string())
            });
            first_error = Some(message.unwrap_or_else(|| stderr.trim().to_string()));
        }
    }

    Err(ProcwatchError::Config(format!(
        "failed to load {}: {}",
        path.display(),
        first_error
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "node config loader exited unsuccessfully".to_string())
    )))
}

fn parse_config_output(stdout: &[u8]) -> ProcwatchResult<serde_json::Value> {
    // Older and custom loaders may still emit just the JSON document.
    let payload = if let Some(start) = stdout.iter().rposition(|byte| *byte == 0x1e) {
        stdout[start + 1..]
            .split(|byte| *byte == b'\n')
            .next()
            .unwrap_or_default()
    } else {
        stdout
    };
    serde_json::from_slice(payload).map_err(ProcwatchError::Json)
}

fn node_executable() -> ProcwatchResult<PathBuf> {
    if let Some(path) = std::env::var_os("PROCWATCH_NODE_PATH")
        .or_else(|| std::env::var_os("PROMON_NODE_PATH"))
        .map(PathBuf::from)
    {
        if path.is_file() {
            return std::path::absolute(path).map_err(ProcwatchError::Io);
        }
        return Err(ProcwatchError::Config(format!(
            "configured node path points to missing file: {}",
            path.display()
        )));
    }

    which("node").map_err(|_| ProcwatchError::Config("node executable not found".to_string()))
}

fn is_typescript_config(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|value| value.to_str()),
        Some("ts" | "mts" | "cts")
    )
}

fn config_loader_candidates(path: &Path) -> Vec<Vec<&'static str>> {
    if !is_typescript_config(path) {
        return vec![Vec::new()];
    }

    let ext = path.extension().and_then(|value| value.to_str());
    let mut candidates = vec![vec!["--experimental-strip-types"], vec!["--import", "tsx"]];

    if matches!(ext, Some("cts")) {
        candidates.push(vec!["--require", "ts-node/register"]);
    } else {
        candidates.push(vec!["--loader", "ts-node/esm"]);
    }

    candidates
}

fn loader_path() -> ProcwatchResult<PathBuf> {
    assets::node_support_loader_path().map_err(|error| ProcwatchError::Config(error.message()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn still_reads_custom_loaders_that_write_plain_json() {
        let value = parse_config_output(b"{\n  \"apps\": []\n}\n").unwrap();
        assert_eq!(value, serde_json::json!({"apps":[]}));
    }

    #[tokio::test]
    async fn ignores_logging_around_config_and_preserves_typescript_errors() {
        let dir = std::env::temp_dir().join(format!(
            "procwatch-config-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("ecosystem.config.ts");
        std::fs::write(
            &path,
            r#"
            process.stdout.write("loading");
            process.on("exit", () => console.log("complete"));
            const name: string = "api";
            export default { apps: [{ name, script: "api.js" }] };
        "#,
        )
        .unwrap();
        let config = load_js_config(&path).await.unwrap();
        assert_eq!(config["apps"][0]["name"], "api");
        std::fs::write(&path, "throw new Error('set BASE_URL before startup');").unwrap();
        let error = load_js_config(&path).await.unwrap_err();
        assert!(
            error.to_string().contains("set BASE_URL before startup"),
            "{error}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
