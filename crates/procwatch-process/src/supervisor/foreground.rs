use super::*;

pub(super) async fn run_app_foreground_inner(
    app: &ResolvedAppSpec,
    mut shutdown: Option<watch::Receiver<bool>>,
) -> ProcwatchResult<()> {
    let _owner = lock_operation(&app.name).await?.into_foreground()?;
    if load_processes()
        .await?
        .iter()
        .any(|process| process.name == app.name && is_managed_process_alive(process))
    {
        return Err(ProcwatchError::Process(format!(
            "app {} is already running; stop it before starting a foreground supervisor",
            app.name
        )));
    }
    let mut watcher = app
        .watch
        .enabled
        .then(|| crate::WatchState::new(app.clone()))
        .transpose()?;
    let mut restarts = 0_u32;
    loop {
        if shutdown_requested(shutdown.as_ref()) {
            return Ok(());
        }

        let command = resolve_runtime_command(app)?;
        let log_paths = ensure_log_paths(app, logs_dir())
            .await
            .map_err(ProcwatchError::Io)?;

        let mut command_builder = Command::new(&command.program);
        command_builder.env_clear();
        command_builder
            .args(&command.args)
            .current_dir(&command.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command_builder.envs(std::env::vars_os());
        command_builder.envs(&command.env);
        configure_process_group(&mut command_builder);
        let mut child = command_builder.spawn().map_err(ProcwatchError::Io)?;
        let pid = child.id().ok_or_else(|| {
            ProcwatchError::Process(format!("failed to read pid for {}", app.name))
        })?;
        let log_writers = foreground_log_writers(app, &mut child, &log_paths)?;
        let process = ManagedProcess {
            name: app.name.clone(),
            pid,
            status: ProcessStatus::Running,
            cwd: command.cwd.clone(),
            command: command.clone(),
            started_at: Utc::now(),
            out_log: log_paths.out.clone(),
            err_log: log_paths.err.clone(),
            restart_count: restarts,
            ..ManagedProcess::default()
        };
        upsert_process(process.clone()).await?;
        let started = std::time::Instant::now();
        let memory_limit = app
            .max_memory_restart
            .as_deref()
            .map(parse_memory_limit)
            .transpose()?;
        let interval_restart = app
            .cron_restart
            .as_deref()
            .map(parse_restart_delay)
            .transpose()?;

        let mut policy_restart = false;
        let status = loop {
            if let Some(status) = child.try_wait().map_err(ProcwatchError::Io)? {
                break status;
            }

            if let Some(shutdown) = shutdown.as_mut() {
                tokio::select! {
                    changed = shutdown.changed() => {
                        if changed.is_ok() && *shutdown.borrow() {
                            terminate_process_tree(pid).await.map_err(ProcwatchError::Io)?;
                            sleep(Duration::from_millis(500)).await;
                            if is_process_alive(pid) {
                                force_kill_process_tree(pid)
                                    .await
                                    .map_err(ProcwatchError::Io)?;
                            }
                            break child.wait().await.map_err(ProcwatchError::Io)?;
                        }
                    }
                    _ = sleep(Duration::from_millis(500)) => {}
                }
            } else {
                sleep(Duration::from_millis(500)).await;
            }

            if let Some(watcher) = &mut watcher {
                match watcher.changed(std::time::Instant::now()) {
                    Ok(true) => {
                        if app.watch.reload && app.exec_mode == ExecMode::Cluster {
                            match cluster_control(app, ClusterControlRequest::Reload).await {
                                Ok(Some(_)) => {
                                    watcher.acknowledge();
                                    continue;
                                }
                                Err(error) => {
                                    eprintln!("failed to reload {}: {error}", app.name);
                                    continue;
                                }
                                Ok(None) => {}
                            }
                        }
                        policy_restart = true;
                        terminate_process_tree(pid).await?;
                        sleep(Duration::from_millis(500)).await;
                        if is_process_alive(pid) {
                            force_kill_process_tree(pid).await?;
                        }
                        watcher.acknowledge();
                        break child.wait().await?;
                    }
                    Ok(false) => {}
                    Err(error) => eprintln!("failed to watch {}: {error}", app.name),
                }
            }

            if let Some(limit) = memory_limit {
                if process_memory_bytes(pid) > limit {
                    policy_restart = true;
                    terminate_process_tree(pid)
                        .await
                        .map_err(ProcwatchError::Io)?;
                    sleep(Duration::from_millis(500)).await;
                    if is_process_alive(pid) {
                        force_kill_process_tree(pid)
                            .await
                            .map_err(ProcwatchError::Io)?;
                    }
                    break child.wait().await.map_err(ProcwatchError::Io)?;
                }
            }

            if let Some(interval) = interval_restart {
                if started.elapsed() >= interval {
                    policy_restart = true;
                    terminate_process_tree(pid)
                        .await
                        .map_err(ProcwatchError::Io)?;
                    sleep(Duration::from_millis(500)).await;
                    if is_process_alive(pid) {
                        force_kill_process_tree(pid)
                            .await
                            .map_err(ProcwatchError::Io)?;
                    }
                    break child.wait().await.map_err(ProcwatchError::Io)?;
                }
            }
        };
        for writer in log_writers {
            wait_log_writer(writer).await?;
        }
        remove_process_if_pid(app.name.clone(), pid).await?;

        if shutdown_requested(shutdown.as_ref()) {
            return Ok(());
        }

        if !policy_restart && (status.success() || !app.restart.autorestart) {
            return Ok(());
        }

        restarts += 1;
        if let Some(max) = app.restart.max_restarts {
            if restarts > max {
                return Err(ProcwatchError::Process(format!(
                    "app {} exceeded max_restarts={max}",
                    app.name
                )));
            }
        }

        let mut delay = app.restart.restart_delay_ms.unwrap_or(1000);
        let unstable_window = app.restart.unstable_startup_window_ms.unwrap_or(0);
        if unstable_window > 0
            && started.elapsed() <= Duration::from_millis(unstable_window)
            && restarts > 0
        {
            delay = delay.saturating_mul(2_u64.pow(restarts.min(6)));
        }
        if let Some(shutdown) = shutdown.as_mut() {
            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_ok() && *shutdown.borrow() {
                        return Ok(());
                    }
                }
                _ = sleep(Duration::from_millis(delay)) => {}
            }
        } else {
            sleep(Duration::from_millis(delay)).await;
        }
    }
}

fn shutdown_requested(shutdown: Option<&watch::Receiver<bool>>) -> bool {
    shutdown.map(|receiver| *receiver.borrow()).unwrap_or(false)
}
