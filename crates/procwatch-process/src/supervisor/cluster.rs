use super::*;
use procwatch_core::Instances;
use procwatch_node_support::cluster_control_path;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::time::timeout;

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum ClusterControlRequest {
    Reload,
    Scale { instances: usize },
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ClusterControlWireRequest {
    Reload {
        token: Option<String>,
    },
    Scale {
        instances: usize,
        token: Option<String>,
    },
}

#[derive(Debug, Deserialize)]
struct ClusterControlAddress {
    host: String,
    port: u16,
    pid: Option<u32>,
    token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ClusterControlResponse {
    ok: bool,
    error: Option<String>,
    target: Option<u16>,
}

pub(super) async fn record_cluster_update(
    app: &ResolvedAppSpec,
    log_mode: LogCaptureMode,
) -> ProcwatchResult<ManagedProcess> {
    let mut process = process_by_name(&app.name).await?.ok_or_else(|| {
        ProcwatchError::Process(format!("managed process not found: {}", app.name))
    })?;
    let command = resolve_runtime_command(app)?;
    process.cwd = command.cwd.clone();
    process.command = command;
    process.exec_mode = Some(app.exec_mode);
    process.instances = Some(resolve_instances(&app.instances)?);
    upsert_process_with_spec(process.clone(), log_mode.standalone_spec(app)).await?;
    Ok(process)
}

pub(super) async fn cluster_control(
    app: &ResolvedAppSpec,
    request: ClusterControlRequest,
) -> ProcwatchResult<Option<ResolvedAppSpec>> {
    if app.exec_mode != ExecMode::Cluster {
        return Ok(None);
    }

    let path = cluster_control_path(&app.name);
    if !path.exists() {
        return Ok(None);
    }

    let raw = tokio::fs::read_to_string(&path)
        .await
        .map_err(ProcwatchError::Io)?;
    let address: ClusterControlAddress = match serde_json::from_str(&raw) {
        Ok(address) => address,
        Err(_) => {
            let _ = tokio::fs::remove_file(&path).await;
            return Ok(None);
        }
    };
    if !matches!(address.host.as_str(), "127.0.0.1" | "localhost" | "::1") {
        return Err(ProcwatchError::Process(format!(
            "cluster control address for {} is not loopback: {}",
            app.name, address.host
        )));
    }
    let Some(process) = process_by_name(&app.name)
        .await?
        .filter(|process| Some(process.pid) == address.pid && is_managed_process_alive(process))
    else {
        let _ = tokio::fs::remove_file(&path).await;
        return Ok(None);
    };
    validate_cluster_command(app, &process)?;

    let stream = match timeout(
        Duration::from_secs(3),
        TcpStream::connect((address.host.as_str(), address.port)),
    )
    .await
    {
        Ok(Ok(stream)) => stream,
        _ => {
            let _ = tokio::fs::remove_file(&path).await;
            return Ok(None);
        }
    };

    let mut reader = BufReader::new(stream);
    let wire_request = cluster_control_wire_request(request, address.token.clone());
    let request = format!(
        "{}\n",
        serde_json::to_string(&wire_request).map_err(ProcwatchError::Json)?
    );
    match timeout(
        Duration::from_secs(3),
        reader.get_mut().write_all(request.as_bytes()),
    )
    .await
    {
        Ok(Ok(())) => {}
        Ok(Err(error)) => return Err(ProcwatchError::Io(error)),
        Err(_) => {
            let _ = tokio::fs::remove_file(&path).await;
            return Ok(None);
        }
    }

    let mut line = String::new();
    let bytes_read = match timeout(Duration::from_secs(55), reader.read_line(&mut line)).await {
        Ok(Ok(bytes_read)) => bytes_read,
        Ok(Err(error)) => return Err(ProcwatchError::Io(error)),
        Err(_) => {
            return Err(ProcwatchError::Process(format!(
                "cluster control timed out for {}; the requested operation may still be running",
                app.name
            )));
        }
    };
    if bytes_read == 0 {
        return Err(ProcwatchError::Process(format!(
            "cluster control closed without response for {}",
            app.name
        )));
    }
    let response: ClusterControlResponse =
        serde_json::from_str(&line).map_err(ProcwatchError::Json)?;
    if response.ok {
        let mut applied = app.clone();
        if let Some(target) = response.target {
            if resolve_instances(&app.instances)? != usize::from(target) {
                // Reload keeps the current scale even when the config still
                // specifies the original worker count.
                applied.instances = Instances::Count(target);
            }
        }
        Ok(Some(applied))
    } else {
        Err(ProcwatchError::Process(response.error.unwrap_or_else(
            || format!("cluster control request failed for {}", app.name),
        )))
    }
}

fn cluster_control_wire_request(
    request: ClusterControlRequest,
    token: Option<String>,
) -> ClusterControlWireRequest {
    match request {
        ClusterControlRequest::Reload => ClusterControlWireRequest::Reload { token },
        ClusterControlRequest::Scale { instances } => {
            ClusterControlWireRequest::Scale { instances, token }
        }
    }
}

// The shim accepts only a worker reload or a new target count. A different
// entrypoint, environment, or interpreter requires restarting the master.
fn validate_cluster_command(
    app: &ResolvedAppSpec,
    process: &ManagedProcess,
) -> ProcwatchResult<()> {
    #[derive(Deserialize)]
    struct LaunchSpec {
        instances: u16,
    }
    let mut expected = app.clone();
    if let Some(launch) = process
        .command
        .args
        .get(1)
        .and_then(|raw| serde_json::from_str::<LaunchSpec>(raw).ok())
    {
        expected.instances = Instances::Count(launch.instances);
    }
    if resolve_runtime_command(&expected)? != process.command {
        return Err(ProcwatchError::Process(format!(
            "cluster runtime settings changed for {}. Use restart with the updated config",
            app.name
        )));
    }
    Ok(())
}
