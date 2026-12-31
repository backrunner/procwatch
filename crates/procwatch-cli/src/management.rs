use super::*;

#[derive(Clone, Copy)]
pub(super) enum Action {
    Start,
    Restart,
    Reload,
    Scale,
}

impl Action {
    fn key(self) -> &'static str {
        match self {
            Self::Start => "started",
            Self::Restart => "restarted",
            Self::Reload => "reloaded",
            Self::Scale => "scaled",
        }
    }

    fn request(self, apps: Vec<ResolvedAppSpec>) -> IpcRequest {
        match self {
            Self::Start => IpcRequest::StartApps { apps },
            Self::Restart => IpcRequest::RestartApps { apps },
            Self::Reload => IpcRequest::ReloadApps { apps },
            Self::Scale => IpcRequest::ScaleApps { apps },
        }
    }

    async fn apply(self, app: &ResolvedAppSpec, supervised: bool) -> Result<ManagedProcess> {
        let result = match (self, supervised) {
            (Self::Start, false) => start_app(app).await,
            (Self::Start, true) => start_app_supervised(app).await,
            (Self::Restart, false) => restart_app(app).await,
            (Self::Restart, true) => restart_app_supervised(app).await,
            (Self::Reload, false) => reload_app(app).await,
            (Self::Reload, true) => reload_app_supervised(app).await,
            (Self::Scale, false) => scale_app(app).await,
            (Self::Scale, true) => scale_app_supervised(app).await,
        };
        Ok(result?)
    }

    async fn execute(
        self,
        mut apps: Vec<ResolvedAppSpec>,
        desired: Option<DesiredApps>,
    ) -> Result<serde_json::Value> {
        if let (Self::Reload, Some(desired)) = (self, &desired) {
            // Reload replaces workers at the current scale. An older config can
            // still contain the original count from before a scale command.
            let saved = desired.lock().await;
            for app in apps
                .iter_mut()
                .filter(|app| app.exec_mode == ExecMode::Cluster)
            {
                if let Some(previous) = saved
                    .iter()
                    .find(|p| p.name == app.name && p.exec_mode == ExecMode::Cluster)
                {
                    app.instances = previous.instances.clone();
                }
            }
        }
        // Do not stop or start the first app if a later entry is invalid.
        for app in &apps {
            if matches!(self, Self::Scale) && app.exec_mode != ExecMode::Cluster {
                anyhow::bail!(
                    "cannot scale {} in fork mode. Select a cluster app",
                    app.name
                );
            }
            validate_app(app)?;
        }
        let mut processes = Vec::with_capacity(apps.len());
        for app in &apps {
            match self.apply(app, desired.is_some()).await {
                Ok(process) => processes.push(process),
                Err(error) => {
                    // Runtime failures (e.g. a busy ownership lock) can still occur.
                    // Keep successful apps supervised and reachable by daemon stop.
                    let completed = processes.len();
                    if let Some(desired) = desired.filter(|_| completed > 0) {
                        merge_desired_apps(desired, apps[..completed].to_vec()).await?;
                    }
                    anyhow::bail!(
                        "{}: {error} ({completed} of {} completed)",
                        app.name,
                        apps.len()
                    );
                }
            }
        }
        let mut payload = serde_json::json!({ (self.key()): processes });
        if matches!(self, Self::Scale) {
            payload["instances"] = serde_json::json!(apps.first().map(|app| &app.instances));
        }
        if let Some(desired) = desired {
            merge_desired_apps(desired, apps).await?;
        }
        Ok(payload)
    }

    pub(super) async fn daemon(
        self,
        request_id: String,
        apps: Vec<ResolvedAppSpec>,
        desired: DesiredApps,
    ) -> IpcResponse {
        match self.execute(apps, Some(desired)).await {
            Ok(payload) => ok_response(request_id, payload),
            Err(error) => error_response(request_id, error.to_string()),
        }
    }

    pub(super) async fn cli(self, apps: Vec<ResolvedAppSpec>, json: bool) -> Result<()> {
        if let Some(response) = try_daemon_request(self.request(apps.clone())).await? {
            return print_ipc_response(response, json);
        }
        output::print_payload(self.execute(apps, None).await?, json)
    }

    pub(super) async fn interactive(self, apps: Vec<ResolvedAppSpec>) -> Result<usize> {
        let payload = if let Some(response) = try_daemon_request(self.request(apps.clone())).await?
        {
            ensure_ipc_ok(response)?
        } else {
            self.execute(apps, None).await?
        };
        Ok(payload[self.key()]
            .as_array()
            .context("invalid process response")?
            .len())
    }
}

pub(super) async fn scale(target: PathBuf, instances: u16, json: bool) -> Result<()> {
    let mut apps = resolve_apps_or_desired(Some(target)).await?;
    for app in &mut apps {
        app.instances = Instances::Count(instances);
    }
    Action::Scale.cli(apps, json).await
}

pub(super) async fn stop(name: String, json: bool) -> Result<()> {
    let name = resolve_process_selector_name(&name).await?;
    if let Some(response) = try_daemon_request(IpcRequest::Stop { name: name.clone() }).await? {
        return print_ipc_response(response, json);
    }
    let payload = if name == "all" {
        serde_json::json!({ "stopped": stop_all().await? })
    } else {
        serde_json::json!({ "stopped": stop_app(&name).await? })
    };
    output::print_payload(payload, json)
}

pub(super) async fn prune(json: bool) -> Result<()> {
    if let Some(response) = try_daemon_request(IpcRequest::Prune).await? {
        return print_ipc_response(response, json);
    }
    let removed = prune_stale_processes().await?;
    output::print_payload(
        serde_json::json!({ "removed": removed, "count": removed.len() }),
        json,
    )
}

pub(super) async fn list(json: bool) -> Result<()> {
    if let Some(response) = try_daemon_request(IpcRequest::List).await? {
        return print_ipc_response(response, json);
    }
    let processes = list_apps().await?;
    if json {
        print_json(serde_json::json!({ "processes": processes }))
    } else {
        output::print_list(&processes);
        Ok(())
    }
}

// "stop all" covers detached apps visible in the same list. "daemon stop"
// remains limited to the apps owned by the daemon.
pub(super) async fn stop_all_managed(desired: &DesiredApps) -> Result<Vec<ManagedProcess>> {
    let mut apps = desired.lock().await.clone();
    merge_app_specs(&mut apps, procwatch_process::load_standalone_apps().await?);
    watch_command::stop_apps(&apps).await
}
