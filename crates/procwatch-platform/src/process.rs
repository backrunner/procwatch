use std::path::{Path, PathBuf};
use std::process::Stdio;

pub fn find_program(program: &str, cwd: Option<&Path>) -> Option<PathBuf> {
    let program_path = Path::new(program);
    if program_path.is_absolute() {
        return existing_program_candidate(program_path);
    }

    if program_path.components().count() > 1 {
        if let Some(cwd) = cwd {
            if let Some(path) = existing_program_candidate(&cwd.join(program_path)) {
                return Some(path);
            }
        }
        if let Some(path) = existing_program_candidate(program_path) {
            return Some(path);
        }
    }

    if let Some(cwd) = cwd {
        for dir in cwd.ancestors() {
            let local = dir.join("node_modules").join(".bin").join(program);
            if let Some(path) = existing_program_candidate(&local) {
                return Some(path);
            }
        }
    }

    which::which(program).ok()
}

fn existing_program_candidate(path: &Path) -> Option<PathBuf> {
    if path.exists() {
        return Some(path.to_path_buf());
    }

    #[cfg(windows)]
    {
        if path.extension().is_none() {
            for extension in ["cmd", "exe", "bat", "ps1"] {
                let candidate = path.with_extension(extension);
                if candidate.exists() {
                    return Some(candidate);
                }
            }
        }
    }

    None
}

pub fn is_process_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        std::process::Command::new("kill")
            .arg("-0")
            .arg(pid.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }

    #[cfg(windows)]
    {
        std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}")])
            .output()
            .map(|output| String::from_utf8_lossy(&output.stdout).contains(&pid.to_string()))
            .unwrap_or(false)
    }
}

pub fn process_command(pid: u32) -> Option<String> {
    #[cfg(unix)]
    {
        std::process::Command::new("ps")
            .args(["-p", &pid.to_string(), "-o", "command="])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
            .filter(|value| !value.is_empty())
    }

    #[cfg(windows)]
    {
        std::process::Command::new("wmic")
            .args([
                "process",
                "where",
                &format!("ProcessId={pid}"),
                "get",
                "CommandLine",
                "/value",
            ])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
            .filter(|value| !value.is_empty())
    }
}

pub async fn terminate_process(pid: u32) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        tokio::process::Command::new("kill")
            .arg(pid.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await?;
    }

    #[cfg(windows)]
    {
        tokio::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await?;
    }

    Ok(())
}

pub async fn force_kill_process(pid: u32) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        tokio::process::Command::new("kill")
            .args(["-9", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await?;
    }

    #[cfg(windows)]
    {
        tokio::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await?;
    }

    Ok(())
}

pub async fn terminate_process_tree(pid: u32) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let group = format!("-{pid}");
        let status = tokio::process::Command::new("kill")
            .args(["-TERM", &group])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await?;
        if !status.success() {
            terminate_process(pid).await?;
        }
    }

    #[cfg(windows)]
    {
        terminate_process(pid).await?;
    }

    Ok(())
}

pub async fn force_kill_process_tree(pid: u32) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let group = format!("-{pid}");
        let status = tokio::process::Command::new("kill")
            .args(["-9", &group])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await?;
        if !status.success() {
            force_kill_process(pid).await?;
        }
    }

    #[cfg(windows)]
    {
        force_kill_process(pid).await?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_program_in_ancestor_node_modules_bin() {
        let root = temp_dir("ancestor-bin");
        let cwd = root.join("packages").join("api");
        std::fs::create_dir_all(&cwd).unwrap();
        let bin = root.join("node_modules").join(".bin");
        std::fs::create_dir_all(&bin).unwrap();
        let program = bin.join("tsx");
        std::fs::write(&program, "").unwrap();

        let resolved = find_program("tsx", Some(&cwd));

        assert_eq!(resolved, Some(program));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn resolves_relative_program_against_cwd() {
        let cwd = temp_dir("relative-program");
        let program = cwd.join("scripts").join("runner");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(&program, "").unwrap();

        let resolved = find_program("./scripts/runner", Some(&cwd));

        assert_eq!(resolved, Some(program));
        let _ = std::fs::remove_dir_all(cwd);
    }

    fn temp_dir(name: &str) -> PathBuf {
        let id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "procwatch-platform-{name}-{}-{id}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
