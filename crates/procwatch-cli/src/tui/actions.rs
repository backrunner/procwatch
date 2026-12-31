use super::*;

pub(super) async fn tui_start_all(apps: &[ResolvedAppSpec]) -> String {
    if apps.is_empty() {
        return "no config apps loaded".to_string();
    }
    match Action::Start.interactive(apps.to_vec()).await {
        Ok(count) => format!("started {count} app(s)"),
        Err(error) => format!("start failed: {error}"),
    }
}

pub(super) async fn tui_start_selected(model: &TuiModel) -> String {
    let Some(app) = selected_tui_app(model) else {
        return "no config app selected".to_string();
    };
    match Action::Start.interactive(vec![app.clone()]).await {
        Ok(_) => format!("started {}", app.name),
        Err(error) => format!("start failed: {error}"),
    }
}

pub(super) async fn tui_stop_selected(model: &TuiModel) -> String {
    let Some(process) = selected_tui_process(model) else {
        return "no process selected".to_string();
    };
    match manage_stop_process(&process.name).await {
        Ok(true) => format!("stopped {}", process.name),
        Ok(false) => format!("no managed process named {}", process.name),
        Err(error) => format!("stop failed: {error}"),
    }
}

pub(super) async fn tui_restart_selected(model: &TuiModel) -> String {
    let Some(app) = selected_tui_app(model) else {
        return "restart requires a loaded config app".to_string();
    };
    match Action::Restart.interactive(vec![app.clone()]).await {
        Ok(_) => format!("restarted {}", app.name),
        Err(error) => format!("restart failed: {error}"),
    }
}

pub(super) async fn tui_reload_selected(model: &TuiModel) -> String {
    let Some(app) = selected_tui_app(model) else {
        return "reload requires a loaded config app".to_string();
    };
    match Action::Reload.interactive(vec![app.clone()]).await {
        Ok(_) => format!("reloaded {}", app.name),
        Err(error) => format!("reload failed: {error}"),
    }
}

pub(super) async fn tui_scale_selected(model: &mut TuiModel, delta: i32) -> String {
    let Some(index) = selected_tui_app_index(model) else {
        return "scale requires a loaded config app".to_string();
    };
    let mut app = model.config_apps[index].clone();
    if app.exec_mode != ExecMode::Cluster {
        return format!("{} is not a cluster app", app.name);
    }

    let target = selected_tui_process(model)
        .filter(|p| p.exec_mode == Some(ExecMode::Cluster))
        .and_then(|p| p.instances);
    let current = match target
        .map(Ok)
        .unwrap_or_else(|| resolve_instances(&app.instances))
    {
        Ok(current) => current as i32,
        Err(error) => return format!("scale failed: {error}"),
    };
    let next = (current + delta).clamp(1, u16::MAX as i32) as u16;
    if next as i32 == current {
        return format!("{} already has {current} worker(s)", app.name);
    }
    app.instances = Instances::Count(next);

    match Action::Scale.interactive(vec![app.clone()]).await {
        Ok(_) => {
            model.config_apps[index] = app.clone();
            format!("scaled {} to {next} worker(s)", app.name)
        }
        Err(error) => format!("scale failed: {error}"),
    }
}

async fn manage_stop_process(name: &str) -> Result<bool> {
    if name == "all" {
        anyhow::bail!("cannot stop a single app named 'all'");
    }
    if let Some(response) = try_daemon_request(IpcRequest::Stop {
        name: name.to_string(),
    })
    .await?
    {
        let payload = ensure_ipc_ok(response)?;
        return Ok(!payload
            .get("stopped")
            .map(serde_json::Value::is_null)
            .unwrap_or(false));
    }
    Ok(stop_app(name).await?.is_some())
}
