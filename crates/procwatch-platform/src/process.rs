use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::process::Stdio;

#[cfg(unix)]
use rustix::process::{self, Pid, Signal};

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
    // npm installs a Unix shell script alongside the Windows command shim.
    // Prefer a directly runnable Windows entry when both are present.
    #[cfg(windows)]
    if path.extension().is_none() {
        for extension in ["cmd", "exe", "bat"] {
            let candidate = path.with_extension(extension);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    path.is_file().then(|| path.to_path_buf())
}

pub fn is_process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        unix_pid(pid).is_some_and(|id| process::test_kill_process(id).is_ok())
    }

    #[cfg(windows)]
    {
        process_snapshot(pid).is_some()
    }
}

/// An application can change its command line after launch, but its OS
/// creation timestamp remains stable for the lifetime of the PID.
pub fn process_start_time(pid: u32) -> Option<u64> {
    if pid <= 1 {
        return None;
    }
    let id = sysinfo::Pid::from_u32(pid);
    let mut system = sysinfo::System::new();
    system.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(&[id]),
        true,
        sysinfo::ProcessRefreshKind::nothing(),
    );
    let process = system.process(id)?;
    if matches!(
        process.status(),
        sysinfo::ProcessStatus::Zombie | sysinfo::ProcessStatus::Dead
    ) {
        return None;
    }
    Some(process.start_time()).filter(|time| *time != 0)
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
        process_snapshot(pid).and_then(|system| {
            let args = system.process(sysinfo::Pid::from_u32(pid))?.cmd();
            (!args.is_empty()).then(|| {
                args.iter()
                    .map(|arg| arg.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
        })
    }
}

#[cfg(windows)]
fn process_snapshot(pid: u32) -> Option<sysinfo::System> {
    let mut system = sysinfo::System::new();
    system.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(&[sysinfo::Pid::from_u32(pid)]),
        true,
        sysinfo::ProcessRefreshKind::nothing().with_cmd(sysinfo::UpdateKind::Always),
    );
    system.process(sysinfo::Pid::from_u32(pid))?;
    Some(system)
}

#[cfg(unix)]
fn unix_pid(pid: u32) -> Option<Pid> {
    i32::try_from(pid).ok().and_then(Pid::from_raw)
}

#[cfg(unix)]
fn signal_target(pid: u32, group: bool) -> std::io::Result<Pid> {
    let invalid =
        || std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid process target");
    let id = unix_pid(pid).ok_or_else(invalid)?;
    // Pid 1 as a negative group identifier would select every signalable process.
    if id == Pid::INIT || id == process::getpid() || (group && id == process::getpgrp()) {
        return Err(invalid());
    }
    if group {
        match process::getpgid(Some(id)) {
            Ok(actual) if actual != id => return Err(invalid()),
            // A group can outlive its leader when a descendant ignores SIGTERM.
            Ok(_) | Err(rustix::io::Errno::SRCH) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(id)
}

#[cfg(unix)]
fn send_signal(pid: u32, group: bool, signal: Signal) -> std::io::Result<()> {
    let id = signal_target(pid, group)?;
    let result = if group {
        process::kill_process_group(id, signal)
    } else {
        process::kill_process(id, signal)
    };
    match result {
        Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

pub fn is_process_tree_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        signal_target(pid, true).is_ok_and(|id| process::test_kill_process_group(id).is_ok())
    }
    #[cfg(windows)]
    {
        is_process_alive(pid)
    }
}

pub async fn terminate_process(pid: u32) -> std::io::Result<()> {
    #[cfg(unix)]
    send_signal(pid, false, Signal::TERM)?;
    #[cfg(windows)]
    tokio::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await?;
    Ok(())
}

pub async fn force_kill_process(pid: u32) -> std::io::Result<()> {
    #[cfg(unix)]
    send_signal(pid, false, Signal::KILL)?;
    #[cfg(windows)]
    tokio::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await?;
    Ok(())
}

pub async fn terminate_process_tree(pid: u32) -> std::io::Result<()> {
    #[cfg(unix)]
    send_signal(pid, true, Signal::TERM)?;
    #[cfg(windows)]
    terminate_process(pid).await?;
    Ok(())
}

pub async fn force_kill_process_tree(pid: u32) -> std::io::Result<()> {
    #[cfg(unix)]
    send_signal(pid, true, Signal::KILL)?;
    #[cfg(windows)]
    force_kill_process(pid).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn rejects_unsafe_process_group_targets_before_signalling() {
        for pid in [
            0,
            1,
            u32::MAX,
            std::process::id(),
            process::getpgrp().as_raw_pid() as u32,
        ] {
            assert!(signal_target(pid, true).is_err());
        }
    }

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

    #[cfg(windows)]
    #[test]
    fn prefers_windows_command_shim_over_unix_script() {
        let root = temp_dir("windows-bin");
        let bin = root.join("node_modules").join(".bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("tsx"), "#!/bin/sh").unwrap();
        let shim = bin.join("tsx.cmd");
        std::fs::write(&shim, "@echo off").unwrap();
        assert_eq!(find_program("tsx", Some(&root)), Some(shim));
        std::fs::remove_dir_all(root).unwrap();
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
