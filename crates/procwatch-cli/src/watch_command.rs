use super::*;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

pub(super) fn watchers(apps: &[ResolvedAppSpec]) -> Result<BTreeMap<String, WatchState>> {
    apps.iter()
        .filter(|app| app.watch.enabled)
        .map(|app| Ok((app.name.clone(), WatchState::new(app.clone())?)))
        .collect()
}

pub(super) fn sync_watches(
    apps: &[ResolvedAppSpec],
    states: &mut BTreeMap<String, WatchState>,
) -> Result<()> {
    states.retain(|name, _| {
        apps.iter()
            .any(|app| &app.name == name && app.watch.enabled)
    });
    for app in apps.iter().filter(|app| app.watch.enabled) {
        if states.get(&app.name).is_none_or(|state| state.app != *app) {
            states.insert(app.name.clone(), WatchState::new(app.clone())?);
        }
    }
    Ok(())
}

pub(super) async fn reconcile_watches(
    apps: &[ResolvedAppSpec],
    states: &mut BTreeMap<String, WatchState>,
) -> Result<()> {
    sync_watches(apps, states)?;
    for app in apps.iter().filter(|app| app.watch.enabled) {
        let state = states.get_mut(&app.name).unwrap();
        if state.changed(Instant::now())? {
            if app.watch.reload {
                reload_app_supervised(app).await?;
            } else {
                restart_app_supervised(app).await?;
            }
            state.acknowledge();
            eprintln!(
                "{} {} after file change",
                if app.watch.reload {
                    "Reloaded"
                } else {
                    "Restarted"
                },
                app.name
            );
        }
    }
    Ok(())
}

pub(super) async fn stop_apps(apps: &[ResolvedAppSpec]) -> Result<Vec<ManagedProcess>> {
    let mut stopped = Vec::new();
    let mut first_error = None;
    for app in apps {
        match stop_app(&app.name).await {
            Ok(Some(process)) => stopped.push(process),
            Ok(None) => {}
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    if let Some(error) = first_error {
        return Err(error.into());
    }
    Ok(stopped)
}

pub(super) async fn run(
    mut apps: Vec<ResolvedAppSpec>,
    interval_ms: u64,
    json: bool,
) -> Result<()> {
    if apps.iter().any(|app| app.watch.enabled) {
        apps.retain(|app| app.watch.enabled);
    }
    for app in &mut apps {
        app.watch.enabled = true;
        validate_app(app)?;
    }
    // One owner: enable watch in the existing daemon instead of competing with it.
    if let Some(response) = try_daemon_request(IpcRequest::StartApps { apps: apps.clone() }).await?
    {
        return print_ipc_response(response, json);
    }
    let mut states = watchers(&apps)?;
    start_batch(&apps).await?;
    if json {
        print_json(serde_json::json!({"watching": apps}))?;
    } else {
        for app in &apps {
            println!("Watching {}", app.name);
        }
    }
    let result = async {
        let shutdown = shutdown_signal();
        tokio::pin!(shutdown);
        let mut tick = tokio::time::interval(Duration::from_millis(interval_ms.max(100)));
        loop {
            tokio::select! {
                _ = &mut shutdown => break,
                _ = tick.tick() => {
                    reconcile_watches(&apps, &mut states).await?;
                    let processes = list_apps().await?;
                    for app in &apps {
                        let process = processes.iter().find(|process| process.name == app.name);
                        if let Some(process) = process.filter(|p| p.status == ProcessStatus::Running) {
                            if policy_restart_reason(app, process)?.is_some() { restart_app_supervised(app).await?; }
                        } else if app.restart.autorestart && process.is_none_or(|p| restart_backoff_remaining_now(app, p).is_ok_and(|remaining| remaining.is_none())) {
                            start_app_supervised(app).await?;
                        }
                    }
                }
            }
        }
        Ok::<_, anyhow::Error>(())
    }.await;
    let cleanup = stop_apps(&apps).await;
    result?;
    cleanup?;
    Ok(())
}

// Return only the apps this batch launched, so a failed start can roll back
// without stopping pre-existing detached processes.
pub(super) async fn start_batch(apps: &[ResolvedAppSpec]) -> Result<Vec<ResolvedAppSpec>> {
    let existing = list_apps().await?;
    let mut started = Vec::new();
    for app in apps {
        match start_app_supervised(app).await {
            Ok(process) => {
                if !existing
                    .iter()
                    .any(|p| p.name == process.name && p.pid == process.pid)
                {
                    started.push(app.clone());
                }
            }
            Err(error) => {
                let _ = stop_apps(&started).await;
                return Err(error.into());
            }
        }
    }
    Ok(started)
}
