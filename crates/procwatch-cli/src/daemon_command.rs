use super::*;
use std::time::Duration;

pub(super) async fn daemon(command: DaemonCommand, json: bool) -> Result<()> {
    match command {
        DaemonCommand::Start { config } => daemon_start(config, json).await,
        DaemonCommand::Stop => daemon_stop(json).await,
        DaemonCommand::Status => daemon_status(json).await,
        DaemonCommand::Ping => daemon_ipc(IpcRequest::Ping, json).await,
        DaemonCommand::List => daemon_ipc(IpcRequest::List, json).await,
        DaemonCommand::Run { config } => daemon_run(config).await,
        DaemonCommand::ServiceRun { config } => daemon_service_run(config).await,
    }
}

async fn daemon_start(config: Option<PathBuf>, json: bool) -> Result<()> {
    let config = resolve_config(config)?;
    let apps = load_and_validate_config(&config).await?;
    if let Ok(response) = send_ipc(IpcRequest::Ping).await {
        if response.ok {
            let pid = response_pid(&response.payload).or(daemon_pid().await);
            if json {
                print_json(serde_json::json!({ "already_running": true, "pid": pid }))?;
            } else {
                println!(
                    "procwatch daemon already running{}",
                    pid.map(|pid| format!(" pid={pid}")).unwrap_or_default()
                );
            }
            return Ok(());
        }
    }

    let exe = std::env::current_exe()?;
    let dir = procwatch_home().join("daemon");
    tokio::fs::create_dir_all(&dir).await?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("daemon.log"))?;
    let err = log.try_clone()?;
    let mut child = std::process::Command::new(exe)
        .arg("daemon")
        .arg("run")
        .arg(&config)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(log))
        .stderr(std::process::Stdio::from(err))
        .spawn()?;
    let pid = wait_for_daemon_ready(&mut child).await.with_context(|| {
        format!(
            "could not start daemon. Check {}",
            dir.join("daemon.log").display()
        )
    })?;
    if json {
        print_json(serde_json::json!({ "pid": pid, "config": config, "apps": apps }))?;
    } else {
        println!("Started procwatch daemon pid={pid}");
    }
    Ok(())
}

async fn daemon_stop(json: bool) -> Result<()> {
    let hint = daemon_pid().await;
    let response = match send_ipc(IpcRequest::Shutdown).await {
        Ok(response) => ensure_ipc_ok(response)?,
        Err(error) => {
            // Only remove stale files while holding the daemon lock. Never kill a
            // process on the basis of a reusable PID or a partial command match.
            let Ok(_lock) = procwatch_platform::lock_daemon() else {
                return Err(error)
                    .context("daemon shutdown failed. Check `procwatch daemon status`");
            };
            cleanup_daemon_files().await;
            if json {
                print_json(serde_json::json!({ "already_stopped": true }))?;
            } else {
                println!("procwatch daemon not started");
            }
            return Ok(());
        }
    };
    let pid = response_pid(&response).or(hint);
    if let Some(pid) = pid {
        for _ in 0..50 {
            if !procwatch_platform::is_process_alive(pid) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if procwatch_platform::is_process_alive(pid) {
            anyhow::bail!("daemon pid={pid} acknowledged shutdown but has not exited");
        }
    }
    if json {
        print_json(serde_json::json!({ "stopped": pid }))?;
    } else {
        println!(
            "Stopped procwatch daemon{}",
            pid.map(|pid| format!(" pid={pid}")).unwrap_or_default()
        );
    }
    Ok(())
}

fn response_pid(payload: &serde_json::Value) -> Option<u32> {
    u32::try_from(payload["pid"].as_u64()?)
        .ok()
        .filter(|pid| *pid > 1)
}

async fn daemon_status(json: bool) -> Result<()> {
    let reply = send_ipc(IpcRequest::Ping)
        .await
        .ok()
        .filter(|response| response.ok);
    let ipc = reply.is_some();
    let pid = reply
        .and_then(|response| response_pid(&response.payload))
        .or(daemon_pid().await);
    let running = ipc || pid.is_some();
    if json {
        print_json(serde_json::json!({ "pid": pid, "running": running, "ipc": ipc }))?;
    } else if let Some(pid) = pid {
        println!(
            "procwatch daemon pid={pid} {} ipc={}",
            if running { "running" } else { "stale" },
            if ipc { "ready" } else { "unavailable" }
        );
    } else {
        println!("procwatch daemon not started");
    }
    Ok(())
}

pub(super) async fn daemon_pid() -> Option<u32> {
    let pid_path = procwatch_home().join("daemon").join("daemon.pid");
    let pid = tokio::fs::read_to_string(&pid_path)
        .await
        .ok()
        .and_then(|raw| raw.trim().parse::<u32>().ok())?;
    if pid <= 1 || !procwatch_platform::is_process_alive(pid) {
        return None;
    }
    let command = procwatch_platform::process_command(pid)?;
    (command.contains("procwatch") && command.contains("daemon") && command.contains("run"))
        .then_some(pid)
}

async fn wait_for_daemon_ready(child: &mut std::process::Child) -> Result<u32> {
    let ready = async {
        loop {
            if let Ok(reply) = send_ipc(IpcRequest::Ping).await {
                if reply.ok {
                    return Ok(response_pid(&reply.payload).unwrap_or_else(|| child.id()));
                }
            }
            if let Some(status) = child.try_wait()? {
                anyhow::bail!("daemon exited during startup ({status})");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::time::timeout(COMMAND_TIMEOUT, ready)
        .await
        .context("daemon did not become ready within 5 seconds")?
}

async fn cleanup_daemon_files() {
    let _ = tokio::fs::remove_file(procwatch_home().join("daemon/daemon.pid")).await;
    #[cfg(unix)]
    let _ = tokio::fs::remove_file(ipc_path()).await;
}

async fn daemon_ipc(request: IpcRequest, json: bool) -> Result<()> {
    let response = send_ipc(request)
        .await
        .context("cannot reach daemon. Run `procwatch daemon status` to check readiness")?;
    print_ipc_response(response, json)
}

async fn daemon_run(config: PathBuf) -> Result<()> {
    let config = std::fs::canonicalize(config)?;
    let config_apps = load_config_apps(&config).await?;
    let _daemon_lock = procwatch_platform::lock_daemon()
        .context("another daemon is already running for this PROCWATCH_HOME")?;
    let result = run_locked(config_apps).await;
    cleanup_daemon_files().await;
    result
}

async fn run_locked(config_apps: Vec<ResolvedAppSpec>) -> Result<()> {
    let listener = bind_ipc().await?;
    tokio::fs::write(
        procwatch_home().join("daemon/daemon.pid"),
        std::process::id().to_string(),
    )
    .await?;
    let mut apps = load_desired_apps().await?;
    merge_app_specs(&mut apps, config_apps);
    let watchers = watch_command::watchers(&apps)?;
    for app in &apps {
        validate_app(app)?;
    }
    let started = watch_command::start_batch(&apps).await?;
    if let Err(error) = save_desired_apps(&apps).await {
        let _ = watch_command::stop_apps(&started).await;
        return Err(error.into());
    }
    let desired = Arc::new(Mutex::new(apps));

    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let control = Arc::new(DaemonControl {
        operation: Mutex::new(()),
        shutdown: shutdown_tx,
        watchers: Mutex::new(watchers),
    });
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(1));
    let shutdown = shutdown_signal();
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            _ = tick.tick() => {
                let _operation = control.operation.lock().await;
                if *shutdown_rx.borrow() { break; }
                let apps = desired.lock().await.clone();
                if let Err(error) = watch_command::reconcile_watches(&apps, &mut *control.watchers.lock().await).await {
                    eprintln!("failed to reconcile file watchers: {error}");
                }
                let processes = match list_apps().await {
                    Ok(processes) => processes,
                    Err(error) => {
                        eprintln!("failed to list managed apps during daemon reconciliation: {error}");
                        continue;
                    }
                };
                for app in &apps {
                    let process = processes.iter().find(|process| process.name == app.name);
                    match process {
                        Some(process) if matches!(process.status, procwatch_core::ProcessStatus::Running) => {
                            match policy_restart_reason(app, process) {
                                Ok(Some(reason)) => {
                                    eprintln!("restarting {}: {reason}", app.name);
                                    if let Err(error) = restart_app_supervised(app).await {
                                        eprintln!("failed to restart {}: {error}", app.name);
                                    }
                                }
                                Ok(None) => {}
                                Err(error) => {
                                    eprintln!("failed to evaluate restart policy for {}: {error}", app.name);
                                }
                            }
                        }
                        Some(process) if app.restart.autorestart => {
                            match restart_backoff_remaining_now(app, process) {
                                Ok(Some(_remaining)) => {}
                                Ok(None) => {
                                    if let Err(error) = start_app_supervised(app).await {
                                        eprintln!("failed to start {} during daemon reconciliation: {error}", app.name);
                                    }
                                }
                                Err(error) => {
                                    eprintln!("restart limit reached for {}: {error}", app.name);
                                }
                            }
                        }
                        None if app.restart.autorestart => {
                            if let Err(error) = start_app_supervised(app).await {
                                eprintln!("failed to start {} during daemon reconciliation: {error}", app.name);
                            }
                        }
                        _ => {}
                    }
                }
            }
            result = accept_ipc(&listener) => {
                if let Ok(stream) = result {
                    let desired = desired.clone();
                    let control = control.clone();
                    tokio::spawn(async move {
                        let _ = handle_ipc(stream, desired, control).await;
                    });
                }
            }
            _ = &mut shutdown => break,
            _ = shutdown_rx.changed() => break,
        }
    }
    let _operation = control.operation.lock().await;
    // IPC shutdown already stopped the apps. A signal needs the same cleanup.
    if !control.shutdown.send_replace(true) {
        watch_command::stop_apps(&desired.lock().await).await?;
    }
    Ok(())
}
