mod daemon_command;
use daemon_command::{daemon, daemon_pid};
mod management;
mod output;
mod tui;
use management::{list, prune, scale, stop, Action};
mod args;
use args::{Cli, Commands, DaemonCommand, ServiceCommand};
mod service_definition;
mod service_environment;
mod watch_command;
use service_definition::service_file_content;
use std::{io, path::PathBuf, sync::Arc};

use anyhow::{Context, Result};
use clap::Parser;
use procwatch_config::{find_config, load_config};
use procwatch_core::{
    AppSpec, ExecMode, Instances, ManagedProcess, ProcessStatus, ProcwatchConfig, ResolvedAppSpec,
};
use procwatch_logging::{tail_file, LogFollower};
use procwatch_node_support::{resolve_instances, resolve_runtime_command, validate_runtime};
use procwatch_platform::{find_program, logs_dir, procwatch_home, state_dir};
use procwatch_process::WatchState;
use procwatch_process::{
    list_apps, load_desired_apps, policy_restart_reason, prune_stale_processes, reload_app,
    reload_app_supervised, restart_app, restart_app_supervised, restart_backoff_remaining_now,
    run_app_foreground_until_shutdown, save_desired_apps, scale_app, scale_app_supervised,
    start_app, start_app_supervised, stop_all, stop_app, validate_restart_policy,
};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{watch, Mutex};
use tokio::task::JoinSet;

type DesiredApps = Arc<Mutex<Vec<ResolvedAppSpec>>>;

struct DaemonControl {
    operation: Mutex<()>,
    shutdown: watch::Sender<bool>,
    watchers: Mutex<std::collections::BTreeMap<String, WatchState>>,
}
const IPC_VERSION: u16 = 1;
const COMMAND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

fn main() -> Result<()> {
    let cli = Cli::parse();
    let json = cli.json;
    let result = run(cli);
    if let Err(error) = &result {
        if json {
            if let Some(failure) = error.downcast_ref::<DaemonFailure>() {
                print_json(serde_json::to_value(&failure.0)?)?;
            } else {
                print_json(serde_json::json!({ "ok": false, "error": format!("{error:#}") }))?;
            }
        }
    }
    result
}

fn run(cli: Cli) -> Result<()> {
    #[cfg(windows)]
    procwatch_platform::isolate_stdio_pipes().context("isolate CLI pipes from child processes")?;
    cli.check_output_mode()?;
    if let Some(path) = &cli.service_env {
        service_environment::restore(path)?;
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(run_cli(cli))
}

async fn run_cli(cli: Cli) -> Result<()> {
    if let Some(env) = cli.env.as_ref().filter(|value| !value.trim().is_empty()) {
        std::env::set_var("PROCWATCH_ENV", env);
        std::env::set_var("PROMON_ENV", env);
    }
    match cli.command {
        Commands::Init { output } => init(output, cli.json).await,
        Commands::Validate { config } => validate(config, cli.json).await,
        Commands::Doctor { config } => doctor(config, cli.json).await,
        Commands::Start { target, wait } => start(target, wait, cli.json).await,
        Commands::Stop { name } => stop(name, cli.json).await,
        Commands::Restart { target } => {
            Action::Restart
                .cli(resolve_apps_or_desired(target).await?, cli.json)
                .await
        }
        Commands::Reload { target } => {
            Action::Reload
                .cli(resolve_apps_or_desired(target).await?, cli.json)
                .await
        }
        Commands::Scale { target, instances } => scale(target, instances, cli.json).await,
        Commands::Status { name } => status(name, cli.json).await,
        Commands::Prune => prune(cli.json).await,
        Commands::Service { command } => service(command, cli.json).await,
        Commands::Daemon { command } => daemon(command, cli.json).await,
        Commands::Logs {
            name,
            lines,
            follow,
        } => logs(name, lines, follow, cli.json).await,
        Commands::Watch {
            target,
            interval_ms,
        } => watch(target, interval_ms, cli.json).await,
        Commands::Tui { config } => tui::run(config).await,
        Commands::List => list(cli.json).await,
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct IpcEnvelope {
    version: u16,
    request_id: String,
    request: IpcRequest,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum IpcRequest {
    Ping,
    List,
    Shutdown,
    Stop { name: String },
    Start { config: PathBuf },
    StartApps { apps: Vec<ResolvedAppSpec> },
    Restart { config: PathBuf },
    RestartApps { apps: Vec<ResolvedAppSpec> },
    Reload { config: PathBuf },
    ReloadApps { apps: Vec<ResolvedAppSpec> },
    ScaleApps { apps: Vec<ResolvedAppSpec> },
    Prune,
}

#[derive(Debug, Serialize, Deserialize)]
struct IpcResponse {
    version: u16,
    request_id: String,
    ok: bool,
    payload: serde_json::Value,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct DoctorReport {
    procwatch_home: PathBuf,
    platform: DoctorPlatformReport,
    programs: Vec<DoctorProgramReport>,
    directories: Vec<DoctorDirectoryReport>,
    service: DoctorServiceReport,
    config: DoctorConfigReport,
    issues: Vec<String>,
}

#[derive(Debug, Serialize)]
struct DoctorPlatformReport {
    os: &'static str,
    arch: &'static str,
}

#[derive(Debug, Serialize)]
struct DoctorProgramReport {
    name: &'static str,
    path: Option<PathBuf>,
    found: bool,
}

#[derive(Debug, Serialize)]
struct DoctorDirectoryReport {
    name: &'static str,
    path: PathBuf,
    writable: bool,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct DoctorServiceReport {
    backend: &'static str,
    path: Option<PathBuf>,
    installed: bool,
    loaded: Option<bool>,
    active: Option<bool>,
    enabled: Option<bool>,
    detail: Option<String>,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct DoctorConfigReport {
    path: Option<PathBuf>,
    loaded: bool,
    apps: Vec<DoctorAppReport>,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct DoctorAppReport {
    name: String,
    ok: bool,
    command: Option<String>,
    issues: Vec<String>,
}

async fn init(output: PathBuf, json: bool) -> Result<()> {
    let sample = r#"{
  "apps": [
    {
      "name": "procwatch-example",
      "script": "server.js",
      "cwd": ".",
      "env": {
        "NODE_ENV": "development"
      }
    }
  ]
}
"#;
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&output)
        .await
        .with_context(|| {
            format!(
                "cannot create {} (init never overwrites an existing file)",
                output.display()
            )
        })?;
    file.write_all(sample.as_bytes()).await?;
    file.flush().await?;
    if json {
        print_json(serde_json::json!({ "created": output }))?;
    } else {
        println!("Created {}", output.display());
    }
    Ok(())
}

fn validate_app(app: &ResolvedAppSpec) -> Result<()> {
    validate_runtime(app)?;
    validate_restart_policy(app)?;
    if app.watch.enabled {
        WatchState::new(app.clone())?;
    }
    Ok(())
}

async fn validate(config: Option<PathBuf>, json: bool) -> Result<()> {
    let config = resolve_config(config)?;
    let apps = load_and_validate_config(&config).await?;

    if json {
        print_json(serde_json::json!({ "config": config, "apps": apps }))?;
    } else {
        println!("Valid config: {}", config.display());
        for app in apps {
            println!("- {}", app.name);
        }
    }
    Ok(())
}

async fn load_and_validate_config(config: &std::path::Path) -> Result<Vec<ResolvedAppSpec>> {
    let apps = load_config_apps(config).await?;
    for app in &apps {
        validate_app(app)?;
    }
    Ok(apps)
}

async fn load_config_apps(path: &std::path::Path) -> Result<Vec<ResolvedAppSpec>> {
    Ok(load_config(path).await?.apps)
}

async fn doctor(config: Option<PathBuf>, json: bool) -> Result<()> {
    let report = doctor_report(config).await;
    if json {
        print_json(serde_json::to_value(&report)?)?;
    } else {
        print_doctor_report(&report);
    }
    Ok(())
}

async fn doctor_report(config: Option<PathBuf>) -> DoctorReport {
    let config = doctor_config_report(config).await;
    let home = procwatch_home();
    let programs = doctor_programs();
    let directories = vec![
        doctor_directory_report("procwatch_home", home.clone()).await,
        doctor_directory_report("state_dir", state_dir()).await,
        doctor_directory_report("logs_dir", logs_dir()).await,
    ];
    let service = doctor_service_report().await;

    let mut issues = Vec::new();
    issues.extend(
        programs
            .iter()
            .filter(|program| program.name == "node" && !program.found)
            .map(|program| format!("missing program: {}", program.name)),
    );
    issues.extend(
        directories
            .iter()
            .filter(|directory| !directory.writable)
            .map(|directory| {
                format!(
                    "{} is not writable: {}",
                    directory.name,
                    directory
                        .error
                        .clone()
                        .unwrap_or_else(|| directory.path.display().to_string())
                )
            }),
    );
    if let Some(error) = &config.error {
        issues.push(error.clone());
    }
    for app in &config.apps {
        for issue in &app.issues {
            issues.push(format!("{}: {issue}", app.name));
        }
    }

    DoctorReport {
        procwatch_home: home,
        platform: DoctorPlatformReport {
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
        },
        programs,
        directories,
        service,
        config,
        issues,
    }
}

fn doctor_programs() -> Vec<DoctorProgramReport> {
    ["node", "npm", "pnpm", "yarn", "bun"]
        .into_iter()
        .map(|name| {
            let path = if name == "node" {
                std::env::var_os("PROCWATCH_NODE_PATH")
                    .or_else(|| std::env::var_os("PROMON_NODE_PATH"))
                    .map(PathBuf::from)
                    .or_else(|| find_program(name, None))
            } else {
                find_program(name, None)
            };
            DoctorProgramReport {
                name,
                found: path.as_ref().is_some_and(|path| path.is_file()),
                path,
            }
        })
        .collect()
}

async fn doctor_directory_report(name: &'static str, path: PathBuf) -> DoctorDirectoryReport {
    let writable = match ensure_directory_writable(&path).await {
        Ok(()) => true,
        Err(error) => {
            return DoctorDirectoryReport {
                name,
                path,
                writable: false,
                error: Some(error.to_string()),
            };
        }
    };
    DoctorDirectoryReport {
        name,
        path,
        writable,
        error: None,
    }
}

async fn ensure_directory_writable(path: &std::path::Path) -> Result<()> {
    tokio::fs::create_dir_all(path).await?;
    let probe = path.join(format!(
        ".procwatch-doctor-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    tokio::fs::write(&probe, b"ok").await?;
    tokio::fs::remove_file(&probe).await?;
    Ok(())
}

async fn doctor_service_report() -> DoctorServiceReport {
    match service_status_snapshot().await {
        Ok(snapshot) => DoctorServiceReport {
            backend: snapshot.backend,
            path: snapshot.path,
            installed: snapshot.installed,
            loaded: snapshot.loaded,
            active: snapshot.active,
            enabled: snapshot.enabled,
            detail: snapshot.detail,
            error: None,
        },
        Err(error) => DoctorServiceReport {
            backend: service_backend_name(),
            installed: false,
            path: None,
            loaded: None,
            active: None,
            enabled: None,
            detail: None,
            error: Some(error.to_string()),
        },
    }
}

async fn doctor_config_report(config: Option<PathBuf>) -> DoctorConfigReport {
    let explicit_config = config.is_some();
    let resolved = match resolve_config(config) {
        Ok(path) => path,
        Err(error) => {
            return DoctorConfigReport {
                path: None,
                loaded: false,
                apps: Vec::new(),
                error: explicit_config.then(|| format!("config not loaded: {error}")),
            };
        }
    };

    match load_config_apps(&resolved).await {
        Ok(apps) => {
            let app_reports = apps.iter().map(doctor_app_report).collect();
            DoctorConfigReport {
                path: Some(resolved),
                loaded: true,
                apps: app_reports,
                error: None,
            }
        }
        Err(error) => DoctorConfigReport {
            path: Some(resolved),
            loaded: false,
            apps: Vec::new(),
            error: Some(format!("config load failed: {error}")),
        },
    }
}

fn doctor_app_report(app: &ResolvedAppSpec) -> DoctorAppReport {
    let mut issues = Vec::new();
    let command = match resolve_runtime_command(app) {
        Ok(command) => Some(command.display_command()),
        Err(error) => {
            issues.push(error.to_string());
            None
        }
    };
    if let Err(error) = validate_app(app) {
        if !issues.iter().any(|issue| issue == &error.to_string()) {
            issues.push(error.to_string());
        }
    }
    DoctorAppReport {
        name: app.name.clone(),
        ok: issues.is_empty(),
        command,
        issues,
    }
}

fn print_doctor_report(report: &DoctorReport) {
    println!("Procwatch home: {}", report.procwatch_home.display());
    println!("Platform: {}/{}", report.platform.os, report.platform.arch);
    println!();

    println!("Programs:");
    for program in &report.programs {
        println!(
            "- {}: {}",
            program.name,
            program
                .path
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| "missing".to_string())
        );
    }
    println!();

    println!("Directories:");
    for directory in &report.directories {
        println!(
            "- {}: {} ({})",
            directory.name,
            directory.path.display(),
            if directory.writable {
                "writable"
            } else {
                "not writable"
            }
        );
        if let Some(error) = &directory.error {
            println!("  {error}");
        }
    }
    println!();

    println!(
        "Service backend: {}{}",
        report.service.backend,
        report
            .service
            .path
            .as_ref()
            .map(|path| format!(" ({})", path.display()))
            .unwrap_or_default()
    );
    println!(
        "Service installed: {}",
        if report.service.installed {
            "yes"
        } else {
            "no"
        }
    );
    if let Some(loaded) = report.service.loaded {
        println!("Service loaded: {}", if loaded { "yes" } else { "no" });
    }
    if let Some(active) = report.service.active {
        println!("Service active: {}", if active { "yes" } else { "no" });
    }
    if let Some(enabled) = report.service.enabled {
        println!("Service enabled: {}", if enabled { "yes" } else { "no" });
    }
    if let Some(detail) = &report.service.detail {
        println!("Service detail: {detail}");
    }
    if let Some(error) = &report.service.error {
        println!("Service error: {error}");
    }
    println!();

    match (&report.config.path, report.config.loaded) {
        (Some(path), true) => println!("Config: loaded {}", path.display()),
        (Some(path), false) => println!("Config: failed {}", path.display()),
        (None, _) => println!("Config: not loaded"),
    }
    if let Some(error) = &report.config.error {
        println!("Config error: {error}");
    }
    for app in &report.config.apps {
        println!("- {}: {}", app.name, if app.ok { "ok" } else { "issue" });
        if let Some(command) = &app.command {
            println!("  command: {command}");
        }
        for issue in &app.issues {
            println!("  issue: {issue}");
        }
    }
    println!();

    if report.issues.is_empty() {
        println!("Doctor result: ok");
    } else {
        println!("Doctor result: {} issue(s)", report.issues.len());
        for issue in &report.issues {
            println!("- {issue}");
        }
    }
}

fn service_backend_name() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "launchd"
    }
    #[cfg(target_os = "linux")]
    {
        "systemd-user"
    }
    #[cfg(windows)]
    {
        "windows-service"
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        "unsupported"
    }
}

async fn start(target: Option<PathBuf>, wait: bool, json: bool) -> Result<()> {
    let apps = resolve_apps(target).await?;
    if wait {
        for app in &apps {
            validate_app(app)?;
        }
        if json {
            print_json(serde_json::json!({ "supervising": apps }))?;
        } else {
            for app in &apps {
                println!("Supervising {}", app.name);
            }
        }
        return supervise_foreground_apps(apps).await;
    }

    Action::Start.cli(apps, json).await
}

async fn supervise_foreground_apps(apps: Vec<ResolvedAppSpec>) -> Result<()> {
    let (shutdown_tx, _) = watch::channel(false);
    let mut tasks = JoinSet::new();
    for app in apps {
        let shutdown = shutdown_tx.subscribe();
        tasks.spawn(async move { run_app_foreground_until_shutdown(&app, shutdown).await });
    }

    let mut first_error: Option<anyhow::Error> = None;
    let shutdown_signal = shutdown_signal();
    tokio::pin!(shutdown_signal);
    loop {
        tokio::select! {
            _ = &mut shutdown_signal, if !tasks.is_empty() => {
                let _ = shutdown_tx.send(true);
                break;
            }
            result = tasks.join_next(), if !tasks.is_empty() => {
                let Some(result) = result else {
                    break;
                };
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        first_error = Some(error.into());
                        let _ = shutdown_tx.send(true);
                        break;
                    }
                    Err(error) => {
                        first_error = Some(anyhow::anyhow!("foreground supervisor task failed: {error}"));
                        let _ = shutdown_tx.send(true);
                        break;
                    }
                }
            }
        }

        if tasks.is_empty() {
            break;
        }
    }

    while let Some(result) = tasks.join_next().await {
        match result {
            Ok(Ok(())) => {}
            Ok(Err(error)) if first_error.is_none() => first_error = Some(error.into()),
            Err(error) if first_error.is_none() => {
                first_error = Some(anyhow::anyhow!(
                    "foreground supervisor task failed: {error}"
                ));
            }
            _ => {}
        }
    }

    if let Some(error) = first_error {
        return Err(error);
    }
    Ok(())
}

async fn status(name: Option<String>, json: bool) -> Result<()> {
    let processes = current_processes().await?;
    let selected = select_processes(processes, name.as_deref());

    if json {
        print_json(serde_json::json!({ "processes": selected, "count": selected.len() }))?;
    } else if selected.is_empty() {
        if let Some(name) = name {
            println!("No managed process named {name}");
        } else {
            println!("No managed processes");
        }
    } else {
        for (index, process) in selected.iter().enumerate() {
            if index > 0 {
                println!();
            }
            output::print_process_status(process);
        }
    }
    Ok(())
}

async fn logs(name: Option<String>, lines: usize, follow: bool, json: bool) -> Result<()> {
    let processes = current_processes().await?;
    let selected = select_processes(processes, name.as_deref());

    if json {
        let mut entries = Vec::new();
        for process in selected {
            entries.push(serde_json::json!({
                "name": process.name,
                "out": tail_file(&process.out_log, lines).await?,
                "err": if process.err_log == process.out_log {Vec::new()} else {tail_file(&process.err_log, lines).await?}
            }));
        }
        print_json(serde_json::json!({ "logs": entries }))?;
        return Ok(());
    }

    if selected.is_empty() {
        println!("No matching managed processes");
        return Ok(());
    }

    let mut offsets = std::collections::BTreeMap::new();
    for process in selected {
        let output = if process.err_log == process.out_log {
            "merged"
        } else {
            "stdout"
        };
        for (stream, path) in [(output, &process.out_log), ("stderr", &process.err_log)] {
            if offsets.contains_key(path) {
                continue;
            }
            let (follower, initial) = LogFollower::with_tail(path, lines).await?;
            println!("==> {} {} ({})", process.name, stream, path.display());
            for line in initial {
                println!("{}", decorate_log_line(&process, stream, &line));
            }
            offsets.insert(path.clone(), follower);
        }
    }
    if follow {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            let processes = list_apps().await?;
            for process in select_processes(processes, name.as_deref()) {
                let output = if process.err_log == process.out_log {
                    "merged"
                } else {
                    "stdout"
                };
                print_new_log_bytes(&process, output, &process.out_log, &mut offsets).await?;
                if process.err_log != process.out_log {
                    print_new_log_bytes(&process, "stderr", &process.err_log, &mut offsets).await?;
                }
            }
        }
    }
    Ok(())
}

async fn current_processes() -> Result<Vec<ManagedProcess>> {
    if let Some(response) = try_daemon_request(IpcRequest::List).await? {
        if !response.ok {
            anyhow::bail!(response
                .error
                .unwrap_or_else(|| "daemon list request failed".to_string()));
        }
        return processes_from_payload(response.payload);
    }
    list_apps().await.map_err(Into::into)
}

async fn resolve_process_selector_name(selector: &str) -> Result<String> {
    if selector.parse::<u32>().is_err() {
        return Ok(selector.to_string());
    }
    let processes = current_processes().await?;
    let name = selector_name(&processes, selector);
    if name == "all" {
        anyhow::bail!("cannot select an app named 'all' by PID");
    }
    Ok(name.to_string())
}

fn selector_name<'a>(processes: &'a [ManagedProcess], selector: &'a str) -> &'a str {
    let Ok(pid) = selector.parse::<u32>() else {
        return selector;
    };
    if processes.iter().any(|p| p.name == selector) {
        return selector;
    }
    processes
        .iter()
        .find(|p| p.pid == pid)
        .map(|p| p.name.as_str())
        .unwrap_or(selector)
}

fn select_processes(mut processes: Vec<ManagedProcess>, name: Option<&str>) -> Vec<ManagedProcess> {
    if let Some(selector) = name {
        let name = selector_name(&processes, selector).to_owned();
        processes.retain(|process| process.name == name);
    }
    processes
}

fn processes_from_payload(payload: serde_json::Value) -> Result<Vec<ManagedProcess>> {
    let processes = payload
        .get("processes")
        .cloned()
        .unwrap_or_else(|| serde_json::json!([]));
    serde_json::from_value(processes).map_err(Into::into)
}

async fn service(command: ServiceCommand, json: bool) -> Result<()> {
    match command {
        ServiceCommand::Install { config } => service_install(config, json).await,
        ServiceCommand::Start => service_start(json).await,
        ServiceCommand::Stop => service_stop(json).await,
        ServiceCommand::Uninstall => service_uninstall(json).await,
        ServiceCommand::Status => service_status(json).await,
    }
}

async fn daemon_service_run(config: PathBuf) -> Result<()> {
    #[cfg(windows)]
    {
        WINDOWS_SERVICE_CONFIG
            .set(config)
            .map_err(|_| anyhow::anyhow!("Windows service config was already initialized"))?;
        windows_service::service_dispatcher::start(
            WINDOWS_SERVICE_NAME,
            ffi_procwatch_service_main,
        )
        .map_err(|error| anyhow::anyhow!("Windows service dispatcher failed: {error}"))?;
        Ok(())
    }

    #[cfg(not(windows))]
    {
        let _ = config;
        anyhow::bail!("daemon service-run is only supported on Windows")
    }
}

#[cfg(windows)]
const WINDOWS_SERVICE_NAME: &str = "Procwatch";

#[cfg(windows)]
static WINDOWS_SERVICE_CONFIG: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

#[cfg(windows)]
windows_service::define_windows_service!(ffi_procwatch_service_main, procwatch_service_main);

#[cfg(windows)]
fn procwatch_service_main(_arguments: Vec<std::ffi::OsString>) {
    if let Err(error) = procwatch_service_main_inner() {
        eprintln!("procwatch Windows service failed: {error}");
    }
}

#[cfg(windows)]
fn procwatch_service_main_inner() -> Result<()> {
    use std::process::Stdio;
    use std::sync::mpsc;
    use windows_service::service::{ServiceControl, ServiceControlAccept, ServiceState};
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};

    let config = WINDOWS_SERVICE_CONFIG
        .get()
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("Windows service config is missing"))?;
    let (stop_tx, stop_rx) = mpsc::channel();
    let status_handle =
        service_control_handler::register(WINDOWS_SERVICE_NAME, move |event| match event {
            ServiceControl::Stop | ServiceControl::Shutdown => {
                let _ = stop_tx.send(());
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        })
        .map_err(|error| anyhow::anyhow!("failed to register service control handler: {error}"))?;

    status_handle
        .set_service_status(windows_service_status(
            ServiceState::StartPending,
            ServiceControlAccept::empty(),
        ))
        .map_err(|error| anyhow::anyhow!("failed to set service start status: {error}"))?;

    std::fs::create_dir_all(service_runtime_dir())?;
    let log_path = service_runtime_dir().join("windows-service.log");
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)?;
    let err = log.try_clone()?;
    let mut child = std::process::Command::new(std::env::current_exe()?)
        .arg("daemon")
        .arg("run")
        .arg(&config)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(err))
        .spawn()?;

    status_handle
        .set_service_status(windows_service_status(
            ServiceState::Running,
            ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
        ))
        .map_err(|error| anyhow::anyhow!("failed to set service running status: {error}"))?;

    loop {
        if stop_rx
            .recv_timeout(std::time::Duration::from_millis(500))
            .is_ok()
        {
            status_handle
                .set_service_status(windows_service_status(
                    ServiceState::StopPending,
                    ServiceControlAccept::empty(),
                ))
                .map_err(|error| anyhow::anyhow!("failed to set stop status: {error}"))?;
            // Ask the daemon to drain apps and preserve desired state first.
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let _ = runtime.block_on(send_ipc(IpcRequest::Shutdown));
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while child.try_wait()?.is_none() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            if child.try_wait()?.is_none() {
                terminate_windows_child(&mut child)?;
            }
            let _ = child.wait();
            break;
        }

        if child.try_wait()?.is_some() {
            break;
        }
    }

    status_handle
        .set_service_status(windows_service_status(
            ServiceState::Stopped,
            ServiceControlAccept::empty(),
        ))
        .map_err(|error| anyhow::anyhow!("failed to set service stopped status: {error}"))?;
    Ok(())
}

#[cfg(windows)]
fn windows_service_status(
    current_state: windows_service::service::ServiceState,
    controls_accepted: windows_service::service::ServiceControlAccept,
) -> windows_service::service::ServiceStatus {
    windows_service::service::ServiceStatus {
        service_type: windows_service::service::ServiceType::OWN_PROCESS,
        current_state,
        controls_accepted,
        exit_code: windows_service::service::ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: std::time::Duration::from_secs(75),
        process_id: None,
    }
}

#[cfg(windows)]
fn terminate_windows_child(child: &mut std::process::Child) -> Result<()> {
    let _ = std::process::Command::new("taskkill")
        .args(["/PID", &child.id().to_string(), "/T", "/F"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    if child.try_wait()?.is_none() {
        child.kill()?;
    }
    Ok(())
}

fn process_status_label(status: &ProcessStatus) -> String {
    format!("{status:?}").to_lowercase()
}

fn ensure_ipc_ok(response: IpcResponse) -> Result<serde_json::Value> {
    if response.ok {
        Ok(response.payload)
    } else {
        anyhow::bail!(response
            .error
            .unwrap_or_else(|| "daemon request failed".to_string()));
    }
}

#[cfg(unix)]
type IpcListener = tokio::net::UnixListener;
#[cfg(unix)]
type IpcStream = tokio::net::UnixStream;

#[cfg(windows)]
struct IpcListener {
    pipe_name: String,
    server: Mutex<tokio::net::windows::named_pipe::NamedPipeServer>,
}

#[cfg(windows)]
enum IpcStream {
    Server(tokio::net::windows::named_pipe::NamedPipeServer),
    Client(tokio::net::windows::named_pipe::NamedPipeClient),
}

#[cfg(windows)]
impl tokio::io::AsyncRead for IpcStream {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Server(stream) => {
                tokio::io::AsyncRead::poll_read(std::pin::Pin::new(stream), cx, buf)
            }
            Self::Client(stream) => {
                tokio::io::AsyncRead::poll_read(std::pin::Pin::new(stream), cx, buf)
            }
        }
    }
}

#[cfg(windows)]
impl tokio::io::AsyncWrite for IpcStream {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        data: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match self.get_mut() {
            Self::Server(stream) => {
                tokio::io::AsyncWrite::poll_write(std::pin::Pin::new(stream), cx, data)
            }
            Self::Client(stream) => {
                tokio::io::AsyncWrite::poll_write(std::pin::Pin::new(stream), cx, data)
            }
        }
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Server(stream) => {
                tokio::io::AsyncWrite::poll_flush(std::pin::Pin::new(stream), cx)
            }
            Self::Client(stream) => {
                tokio::io::AsyncWrite::poll_flush(std::pin::Pin::new(stream), cx)
            }
        }
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Server(stream) => {
                tokio::io::AsyncWrite::poll_shutdown(std::pin::Pin::new(stream), cx)
            }
            Self::Client(stream) => {
                tokio::io::AsyncWrite::poll_shutdown(std::pin::Pin::new(stream), cx)
            }
        }
    }
}

#[cfg(unix)]
async fn bind_ipc() -> Result<IpcListener> {
    let path = ipc_path();
    if path.exists() {
        let _ = tokio::fs::remove_file(&path).await;
    }
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    Ok(tokio::net::UnixListener::bind(path)?)
}

#[cfg(windows)]
async fn bind_ipc() -> Result<IpcListener> {
    let pipe_name = ipc_pipe_name();
    let server = tokio::net::windows::named_pipe::ServerOptions::new()
        .first_pipe_instance(true)
        .create(&pipe_name)?;
    Ok(IpcListener {
        pipe_name,
        server: Mutex::new(server),
    })
}

async fn accept_ipc(listener: &IpcListener) -> Result<IpcStream> {
    #[cfg(unix)]
    {
        let (stream, _) = listener.accept().await?;
        Ok(stream)
    }
    #[cfg(windows)]
    {
        let mut server = listener.server.lock().await;
        server.connect().await?;
        let next =
            tokio::net::windows::named_pipe::ServerOptions::new().create(&listener.pipe_name)?;
        Ok(IpcStream::Server(std::mem::replace(&mut *server, next)))
    }
}

async fn connect_ipc() -> Result<IpcStream> {
    #[cfg(unix)]
    {
        Ok(tokio::net::UnixStream::connect(ipc_path()).await?)
    }
    #[cfg(windows)]
    {
        for attempt in 0..300 {
            match tokio::net::windows::named_pipe::ClientOptions::new().open(ipc_pipe_name()) {
                Ok(client) => return Ok(IpcStream::Client(client)),
                Err(error) if error.raw_os_error() == Some(231) && attempt < 299 => {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                Err(error) => return Err(error.into()),
            }
        }
        unreachable!("named pipe attempts always return a client or error")
    }
}

async fn send_ipc(request: IpcRequest) -> Result<IpcResponse> {
    tokio::time::timeout(std::time::Duration::from_secs(60), send_ipc_inner(request))
        .await
        .context("daemon IPC request timed out")?
}

async fn send_ipc_inner(request: IpcRequest) -> Result<IpcResponse> {
    let mut stream = connect_ipc().await?;
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let request_id = format!("{}-{}", std::process::id(), timestamp);
    let envelope = IpcEnvelope {
        version: IPC_VERSION,
        request_id,
        request,
    };
    stream
        .write_all(format!("{}\n", serde_json::to_string(&envelope)?).as_bytes())
        .await?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).await? == 0 {
        anyhow::bail!("daemon closed IPC connection without a response");
    }
    let response: IpcResponse = serde_json::from_str(&line)?;
    if response.request_id != envelope.request_id {
        anyhow::bail!("daemon response did not match this request");
    }
    if response.version != IPC_VERSION {
        anyhow::bail!(
            "daemon IPC version mismatch: client={} daemon={}",
            IPC_VERSION,
            response.version
        );
    }
    Ok(response)
}

async fn stop_daemon_apps(desired: &DesiredApps) -> Result<Vec<ManagedProcess>> {
    let apps = desired.lock().await.clone();
    watch_command::stop_apps(&apps).await
}

async fn handle_ipc(
    stream: IpcStream,
    desired: DesiredApps,
    control: Arc<DaemonControl>,
) -> Result<()> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    let fallback_request_id = serde_json::from_str::<serde_json::Value>(&line)
        .ok()
        .and_then(|value| {
            value
                .get("request_id")
                .and_then(|request_id| request_id.as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "unknown".to_string());
    let envelope: IpcEnvelope = match serde_json::from_str(&line) {
        Ok(envelope) => envelope,
        Err(error) => {
            let response =
                error_response(fallback_request_id, format!("invalid IPC request: {error}"));
            let mut stream = reader.into_inner();
            stream
                .write_all(format!("{}\n", serde_json::to_string(&response)?).as_bytes())
                .await?;
            return Ok(());
        }
    };
    let _operation = control.operation.lock().await;
    let shutting_down =
        matches!(&envelope.request, IpcRequest::Shutdown) && envelope.version == IPC_VERSION;
    let request_id = envelope.request_id;
    let mut response = if *control.shutdown.borrow() {
        error_response(request_id, "daemon is shutting down".into())
    } else if envelope.version != IPC_VERSION {
        error_response(
            request_id,
            format!(
                "unsupported IPC version {}; expected {}",
                envelope.version, IPC_VERSION
            ),
        )
    } else {
        match envelope.request {
            IpcRequest::Ping => ok_response(
                request_id,
                serde_json::json!({ "pong": true, "pid": std::process::id() }),
            ),
            IpcRequest::List => match list_apps().await {
                Ok(processes) => {
                    ok_response(request_id, serde_json::json!({ "processes": processes }))
                }
                Err(error) => error_response(request_id, error.to_string()),
            },
            IpcRequest::Prune => match prune_stale_processes().await {
                Ok(processes) => ok_response(
                    request_id,
                    serde_json::json!({ "removed": processes, "count": processes.len() }),
                ),
                Err(error) => error_response(request_id, error.to_string()),
            },
            IpcRequest::Shutdown => match stop_daemon_apps(&desired).await {
                Ok(processes) => ok_response(
                    request_id,
                    serde_json::json!({ "stopped": processes, "pid": std::process::id() }),
                ),
                Err(error) => error_response(request_id, error.to_string()),
            },
            IpcRequest::Stop { name } => {
                if name == "all" {
                    match management::stop_all_managed(&desired).await {
                        Ok(processes) => {
                            {
                                desired.lock().await.clear();
                            }
                            match save_desired_apps(&Vec::<ResolvedAppSpec>::new()).await {
                                Ok(()) => ok_response(
                                    request_id,
                                    serde_json::json!({ "stopped": processes }),
                                ),
                                Err(error) => error_response(request_id, error.to_string()),
                            }
                        }
                        Err(error) => error_response(request_id, error.to_string()),
                    }
                } else {
                    match stop_app(&name).await {
                        Ok(process) => {
                            let next = {
                                let mut locked = desired.lock().await;
                                locked.retain(|app| app.name != name);
                                locked.clone()
                            };
                            match save_desired_apps(&next).await {
                                Ok(()) => ok_response(
                                    request_id,
                                    serde_json::json!({ "stopped": process }),
                                ),
                                Err(error) => error_response(request_id, error.to_string()),
                            }
                        }
                        Err(error) => error_response(request_id, error.to_string()),
                    }
                }
            }
            IpcRequest::Start { config } => match load_config_apps(&config).await {
                Ok(loaded) => {
                    Action::Start
                        .daemon(request_id, loaded, desired.clone())
                        .await
                }
                Err(error) => error_response(request_id, error.to_string()),
            },
            IpcRequest::StartApps { apps } => {
                Action::Start
                    .daemon(request_id, apps, desired.clone())
                    .await
            }
            IpcRequest::Restart { config } => match load_config_apps(&config).await {
                Ok(loaded) => {
                    Action::Restart
                        .daemon(request_id, loaded, desired.clone())
                        .await
                }
                Err(error) => error_response(request_id, error.to_string()),
            },
            IpcRequest::RestartApps { apps } => {
                Action::Restart
                    .daemon(request_id, apps, desired.clone())
                    .await
            }
            IpcRequest::Reload { config } => match load_config_apps(&config).await {
                Ok(loaded) => {
                    Action::Reload
                        .daemon(request_id, loaded, desired.clone())
                        .await
                }
                Err(error) => error_response(request_id, error.to_string()),
            },
            IpcRequest::ReloadApps { apps } => {
                Action::Reload
                    .daemon(request_id, apps, desired.clone())
                    .await
            }
            IpcRequest::ScaleApps { apps } => {
                Action::Scale
                    .daemon(request_id, apps, desired.clone())
                    .await
            }
        }
    };

    // Establish watcher baselines before acknowledging a mutation, so edits
    // made immediately after the CLI returns cannot be missed on the next tick.
    if response.ok && !shutting_down {
        let apps = desired.lock().await.clone();
        if let Err(error) = watch_command::sync_watches(&apps, &mut *control.watchers.lock().await)
        {
            response = error_response(response.request_id, error.to_string());
        }
    }
    let mut stream = reader.into_inner();
    // A stalled reader must not hold the daemon operation lock indefinitely.
    let reply = format!("{}\n", serde_json::to_string(&response)?);
    let result = tokio::time::timeout(COMMAND_TIMEOUT, stream.write_all(reply.as_bytes())).await;
    if shutting_down && response.ok {
        let _ = control.shutdown.send(true);
    }
    result.context("timed out sending daemon response")??;
    Ok(())
}

fn ok_response(request_id: String, payload: serde_json::Value) -> IpcResponse {
    IpcResponse {
        version: IPC_VERSION,
        request_id,
        ok: true,
        payload,
        error: None,
    }
}

async fn merge_desired_apps(desired: DesiredApps, apps: Vec<ResolvedAppSpec>) -> Result<()> {
    let next = {
        let mut locked = desired.lock().await;
        merge_app_specs(&mut locked, apps);
        locked.clone()
    };
    save_desired_apps(&next).await?;
    Ok(())
}

fn merge_app_specs(existing: &mut Vec<ResolvedAppSpec>, apps: Vec<ResolvedAppSpec>) {
    for app in apps {
        existing.retain(|item| item.name != app.name);
        existing.push(app);
    }
}

fn error_response(request_id: String, error: String) -> IpcResponse {
    IpcResponse {
        version: IPC_VERSION,
        request_id,
        ok: false,
        payload: serde_json::Value::Null,
        error: Some(error),
    }
}

#[cfg(unix)]
fn ipc_path() -> PathBuf {
    procwatch_home().join("daemon").join("procwatch.sock")
}

#[cfg(windows)]
fn ipc_pipe_name() -> String {
    let raw = procwatch_home().display().to_string();
    let suffix: String = raw
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    format!(r"\\.\pipe\procwatch-{suffix}")
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("failed to install SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = terminate.recv() => {},
        }
    }

    #[cfg(windows)]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

async fn service_install(config: Option<PathBuf>, json: bool) -> Result<()> {
    let config = std::fs::canonicalize(resolve_config(config)?)?;
    let apps = load_and_validate_config(&config).await?;
    let exe = std::env::current_exe()?;
    let path = service_file_path()?;
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::create_dir_all(service_runtime_dir()).await?;
    service_environment::save()?;
    let content = service_file_content(&exe, &config)?;
    tokio::fs::write(&path, content).await?;
    if let Err(error) = service_post_install(&exe, &config).await {
        let _ = tokio::fs::remove_file(&path).await;
        anyhow::bail!("service install failed and was rolled back: {error}");
    }
    if let Err(error) = write_service_metadata(&path, &exe, &config).await {
        let _ = service_stop_command(&path).await;
        let _ = tokio::fs::remove_file(&path).await;
        let _ = service_post_uninstall().await;
        anyhow::bail!("service metadata write failed and install was rolled back: {error}");
    }
    if json {
        print_json(serde_json::json!({ "installed": path, "config": config, "apps": apps }))?;
    } else {
        println!("Installed service definition at {}", path.display());
        println!("It runs: {} daemon run {}", exe.display(), config.display());
    }
    Ok(())
}

async fn service_post_install(exe: &std::path::Path, config: &std::path::Path) -> Result<()> {
    #[cfg(windows)]
    {
        windows_create_or_update_service(exe, config).await?;
    }

    #[cfg(not(windows))]
    {
        let _ = (exe, config);
    }

    Ok(())
}

async fn service_start(json: bool) -> Result<()> {
    let path = service_file_path()?;
    if !path.exists() {
        anyhow::bail!("service is not installed at {}", path.display());
    }
    let result = service_start_command(&path).await?;
    if json {
        print_json(serde_json::json!({ "started": result }))?;
    } else {
        println!("{result}");
    }
    Ok(())
}

async fn service_stop(json: bool) -> Result<()> {
    let path = service_file_path()?;
    let result = service_stop_command(&path).await?;
    if json {
        print_json(serde_json::json!({ "stopped": result }))?;
    } else {
        println!("{result}");
    }
    Ok(())
}

async fn service_uninstall(json: bool) -> Result<()> {
    let path = service_file_path()?;
    if path.exists() {
        let _ = service_stop_command(&path).await;
        tokio::fs::remove_file(&path).await?;
        service_post_uninstall().await?;
    }
    let _ = tokio::fs::remove_file(service_metadata_path()).await;
    let _ = tokio::fs::remove_file(service_environment::path()?).await;
    if json {
        print_json(serde_json::json!({ "removed": path }))?;
    } else {
        println!("Removed service definition at {}", path.display());
    }
    Ok(())
}

async fn service_status(json: bool) -> Result<()> {
    let snapshot = service_status_snapshot().await?;
    if json {
        print_json(serde_json::json!({
            "backend": snapshot.backend,
            "path": snapshot.path,
            "installed": snapshot.installed,
            "loaded": snapshot.loaded,
            "active": snapshot.active,
            "enabled": snapshot.enabled,
            "detail": snapshot.detail,
        }))?;
    } else {
        println!("backend: {}", snapshot.backend);
        if let Some(path) = &snapshot.path {
            println!("path: {}", path.display());
        }
        println!(
            "installed: {}",
            if snapshot.installed { "yes" } else { "no" }
        );
        if let Some(loaded) = snapshot.loaded {
            println!("loaded: {}", if loaded { "yes" } else { "no" });
        }
        if let Some(active) = snapshot.active {
            println!("active: {}", if active { "yes" } else { "no" });
        }
        if let Some(enabled) = snapshot.enabled {
            println!("enabled: {}", if enabled { "yes" } else { "no" });
        }
        if let Some(detail) = &snapshot.detail {
            println!("detail: {detail}");
        }
    }
    Ok(())
}

fn service_runtime_dir() -> PathBuf {
    procwatch_home().join("daemon")
}

fn service_metadata_path() -> PathBuf {
    procwatch_home().join("service").join("metadata.json")
}

async fn write_service_metadata(
    path: &std::path::Path,
    exe: &std::path::Path,
    config: &std::path::Path,
) -> Result<()> {
    let metadata_path = service_metadata_path();
    if let Some(parent) = metadata_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let content = serde_json::to_string_pretty(&serde_json::json!({
        "backend": service_backend_name(),
        "service_file": path,
        "exe": exe,
        "config": config,
        "installed_at_unix_ms": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
    }))?;
    tokio::fs::write(metadata_path, content).await?;
    Ok(())
}

fn service_file_path() -> Result<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME")?;
        Ok(PathBuf::from(home)
            .join("Library")
            .join("LaunchAgents")
            .join("top.backrunner.procwatch.plist"))
    }

    #[cfg(target_os = "linux")]
    {
        let home = std::env::var("HOME")?;
        Ok(PathBuf::from(home)
            .join(".config")
            .join("systemd")
            .join("user")
            .join("procwatch.service"))
    }

    #[cfg(windows)]
    {
        Ok(procwatch_home()
            .join("service")
            .join("procwatch-service.json"))
    }
}

struct ServiceStatusSnapshot {
    backend: &'static str,
    path: Option<PathBuf>,
    installed: bool,
    loaded: Option<bool>,
    active: Option<bool>,
    enabled: Option<bool>,
    detail: Option<String>,
}

async fn service_status_snapshot() -> Result<ServiceStatusSnapshot> {
    let path = service_file_path()?;
    let installed = path.exists();

    #[cfg(target_os = "macos")]
    {
        if !installed {
            return Ok(ServiceStatusSnapshot {
                backend: service_backend_name(),
                path: Some(path),
                installed: false,
                loaded: Some(false),
                active: Some(false),
                enabled: None,
                detail: None,
            });
        }

        let uid = command_output("id", &["-u"]).await?;
        let label = "top.backrunner.procwatch";
        let target = format!("gui/{}/{}", uid.trim(), label);
        let output = command_capture("launchctl", &["print", &target]).await?;
        let loaded = output.success;
        let active = output.success && output.stdout.contains("state = running");
        let detail = if output.success {
            if active {
                Some("launchd job is running".to_string())
            } else {
                Some("launchd job is loaded".to_string())
            }
        } else {
            Some(output.stderr.trim().to_string())
        }
        .filter(|value| !value.is_empty());

        return Ok(ServiceStatusSnapshot {
            backend: service_backend_name(),
            path: Some(path),
            installed: true,
            loaded: Some(loaded),
            active: Some(active),
            enabled: None,
            detail,
        });
    }

    #[cfg(target_os = "linux")]
    {
        if !installed {
            return Ok(ServiceStatusSnapshot {
                backend: service_backend_name(),
                path: Some(path),
                installed: false,
                loaded: Some(false),
                active: Some(false),
                enabled: Some(false),
                detail: None,
            });
        }

        let active =
            command_capture("systemctl", &["--user", "is-active", "procwatch.service"]).await?;
        let enabled =
            command_capture("systemctl", &["--user", "is-enabled", "procwatch.service"]).await?;
        let daemon_reload = command_capture(
            "systemctl",
            &[
                "--user",
                "show",
                "procwatch.service",
                "--property=LoadState",
            ],
        )
        .await?;

        let loaded = daemon_reload.stdout.contains("LoadState=loaded");
        let active_state = active.stdout.trim() == "active";
        let enabled_state = matches!(enabled.stdout.trim(), "enabled" | "linked");
        let detail = [
            daemon_reload.stdout.trim(),
            active.stdout.trim(),
            enabled.stdout.trim(),
        ]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(", ");

        return Ok(ServiceStatusSnapshot {
            backend: service_backend_name(),
            path: Some(path),
            installed: true,
            loaded: Some(loaded),
            active: Some(active_state),
            enabled: Some(enabled_state),
            detail: (!detail.is_empty()).then_some(detail),
        });
    }

    #[cfg(windows)]
    {
        let query = command_capture("sc.exe", &["query", WINDOWS_SERVICE_NAME]).await?;
        let service_exists = query.success;
        let active = service_exists && query.stdout.contains("RUNNING");
        let qc = command_capture("sc.exe", &["qc", WINDOWS_SERVICE_NAME]).await?;
        let enabled = if qc.success {
            Some(!qc.stdout.contains("DISABLED"))
        } else {
            None
        };
        let detail = first_nonempty(query.stdout.trim(), query.stderr.trim())
            .map(ToString::to_string)
            .or_else(|| {
                first_nonempty(qc.stdout.trim(), qc.stderr.trim()).map(ToString::to_string)
            });
        return Ok(ServiceStatusSnapshot {
            backend: service_backend_name(),
            path: Some(path),
            installed: installed || service_exists,
            loaded: Some(service_exists),
            active: Some(active),
            enabled,
            detail,
        });
    }

    #[allow(unreachable_code)]
    Ok(ServiceStatusSnapshot {
        backend: service_backend_name(),
        path: Some(path),
        installed,
        loaded: None,
        active: None,
        enabled: None,
        detail: None,
    })
}

async fn service_start_command(path: &std::path::Path) -> Result<String> {
    #[cfg(target_os = "macos")]
    {
        let uid = command_output("id", &["-u"]).await?;
        let target = format!("gui/{}", uid.trim());
        let status = command_capture(
            "launchctl",
            &["bootstrap", &target, &path.display().to_string()],
        )
        .await?;
        if !status.success {
            let kickstart = command_capture(
                "launchctl",
                &[
                    "kickstart",
                    "-k",
                    &format!("{target}/top.backrunner.procwatch"),
                ],
            )
            .await?;
            if !kickstart.success {
                anyhow::bail!(
                    "launchctl bootstrap failed: {}",
                    first_nonempty(status.stderr.trim(), status.stdout.trim())
                        .unwrap_or("unknown launchctl error")
                );
            }
        }
        Ok(format!("launchd service started via {}", path.display()))
    }

    #[cfg(target_os = "linux")]
    {
        let _ = path;
        run_status("systemctl", &["--user", "daemon-reload"]).await?;
        run_status(
            "systemctl",
            &["--user", "enable", "--now", "procwatch.service"],
        )
        .await?;
        Ok("systemd user service enabled and started".to_string())
    }

    #[cfg(windows)]
    {
        let _ = path;
        let output = command_capture("sc.exe", &["start", WINDOWS_SERVICE_NAME]).await?;
        if !output.success && !windows_sc_already_running(&output) {
            anyhow::bail!(
                "sc.exe start failed: {}",
                first_nonempty(output.stderr.trim(), output.stdout.trim())
                    .unwrap_or("unknown sc.exe error")
            );
        }
        Ok("Windows service started".to_string())
    }
}

async fn service_post_uninstall() -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        let _ = command_capture("systemctl", &["--user", "daemon-reload"]).await?;
    }
    #[cfg(windows)]
    {
        let output = command_capture("sc.exe", &["delete", WINDOWS_SERVICE_NAME]).await?;
        if !output.success && !windows_sc_missing_service(&output) {
            anyhow::bail!(
                "sc.exe delete failed: {}",
                first_nonempty(output.stderr.trim(), output.stdout.trim())
                    .unwrap_or("unknown sc.exe error")
            );
        }
    }

    Ok(())
}

async fn service_stop_command(path: &std::path::Path) -> Result<String> {
    #[cfg(target_os = "macos")]
    {
        let uid = command_output("id", &["-u"]).await?;
        let target = format!("gui/{}", uid.trim());
        let status = command_capture(
            "launchctl",
            &["bootout", &target, &path.display().to_string()],
        )
        .await?;
        if !status.success {
            anyhow::bail!(
                "launchctl bootout failed for {}: {}",
                path.display(),
                first_nonempty(status.stderr.trim(), status.stdout.trim())
                    .unwrap_or("unknown launchctl error")
            );
        }
        Ok(format!("launchd service stopped via {}", path.display()))
    }

    #[cfg(target_os = "linux")]
    {
        let _ = path;
        run_status(
            "systemctl",
            &["--user", "disable", "--now", "procwatch.service"],
        )
        .await?;
        Ok("systemd user service stopped and disabled".to_string())
    }

    #[cfg(windows)]
    {
        let _ = path;
        let output = command_capture("sc.exe", &["stop", WINDOWS_SERVICE_NAME]).await?;
        if !output.success
            && !windows_sc_not_running(&output)
            && !windows_sc_missing_service(&output)
        {
            anyhow::bail!(
                "sc.exe stop failed: {}",
                first_nonempty(output.stderr.trim(), output.stdout.trim())
                    .unwrap_or("unknown sc.exe error")
            );
        }
        Ok("Windows service stopped".to_string())
    }
}

#[cfg(windows)]
async fn windows_create_or_update_service(
    exe: &std::path::Path,
    config: &std::path::Path,
) -> Result<()> {
    let bin_path = format!(
        "\"{}\" --service-env \"{}\" daemon service-run \"{}\"",
        exe.display(),
        service_environment::path()?.display(),
        config.display()
    );
    let create = command_capture(
        "sc.exe",
        &[
            "create",
            WINDOWS_SERVICE_NAME,
            "binPath=",
            &bin_path,
            "start=",
            "auto",
            "DisplayName=",
            "Procwatch",
        ],
    )
    .await?;
    if !create.success {
        let update = command_capture(
            "sc.exe",
            &[
                "config",
                WINDOWS_SERVICE_NAME,
                "binPath=",
                &bin_path,
                "start=",
                "auto",
                "DisplayName=",
                "Procwatch",
            ],
        )
        .await?;
        if !update.success {
            anyhow::bail!(
                "sc.exe create/config failed: {}",
                first_nonempty(update.stderr.trim(), update.stdout.trim())
                    .or_else(|| first_nonempty(create.stderr.trim(), create.stdout.trim()))
                    .unwrap_or("unknown sc.exe error")
            );
        }
    }

    let _ = command_capture(
        "sc.exe",
        &[
            "description",
            WINDOWS_SERVICE_NAME,
            "Rust-first Node.js process supervisor",
        ],
    )
    .await?;
    Ok(())
}

#[cfg(windows)]
fn windows_sc_missing_service(output: &CommandCapture) -> bool {
    output.stdout.contains("1060") || output.stderr.contains("1060")
}

#[cfg(windows)]
fn windows_sc_not_running(output: &CommandCapture) -> bool {
    output.stdout.contains("1062") || output.stderr.contains("1062")
}

#[cfg(windows)]
fn windows_sc_already_running(output: &CommandCapture) -> bool {
    output.stdout.contains("1056") || output.stderr.contains("1056")
}

#[cfg(target_os = "macos")]
async fn command_output(program: &str, args: &[&str]) -> Result<String> {
    let output = tokio::process::Command::new(program)
        .args(args)
        .output()
        .await?;
    if !output.status.success() {
        anyhow::bail!("{program} failed with status {}", output.status);
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

struct CommandCapture {
    #[allow(dead_code)]
    success: bool,
    stdout: String,
    #[allow(dead_code)]
    stderr: String,
}

#[cfg(any(target_os = "macos", windows))]
fn first_nonempty<'a>(primary: &'a str, fallback: &'a str) -> Option<&'a str> {
    if !primary.is_empty() {
        Some(primary)
    } else if !fallback.is_empty() {
        Some(fallback)
    } else {
        None
    }
}

async fn command_capture(program: &str, args: &[&str]) -> Result<CommandCapture> {
    let output = match tokio::time::timeout(
        COMMAND_TIMEOUT,
        tokio::process::Command::new(program).args(args).output(),
    )
    .await
    {
        Ok(output) => output?,
        Err(_) => {
            return Ok(CommandCapture {
                success: false,
                stdout: String::new(),
                stderr: format!(
                    "{program} timed out after {} seconds",
                    COMMAND_TIMEOUT.as_secs()
                ),
            });
        }
    };
    Ok(CommandCapture {
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).to_string(),
        stderr: String::from_utf8_lossy(&output.stderr).to_string(),
    })
}

#[cfg(target_os = "linux")]
async fn run_status(program: &str, args: &[&str]) -> Result<()> {
    let status = tokio::time::timeout(
        COMMAND_TIMEOUT,
        tokio::process::Command::new(program).args(args).status(),
    )
    .await
    .map_err(|_| {
        anyhow::anyhow!(
            "{program} timed out after {} seconds",
            COMMAND_TIMEOUT.as_secs()
        )
    })??;
    if !status.success() {
        anyhow::bail!("{program} failed with status {status}");
    }
    Ok(())
}

async fn watch(target: Option<PathBuf>, interval_ms: u64, json: bool) -> Result<()> {
    watch_command::run(resolve_apps(target).await?, interval_ms, json).await
}

fn resolve_config(path: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(path) = path {
        if path.is_file() {
            return Ok(path);
        }
        if path.is_dir() {
            return find_config(&path)
                .with_context(|| format!("no ecosystem config found in {}", path.display()));
        }
        anyhow::bail!("config not found: {}", path.display());
    }

    find_config(&std::env::current_dir()?).context("no ecosystem config found in the current directory. Run `procwatch init` or pass a config path")
}

async fn resolve_apps(target: Option<PathBuf>) -> Result<Vec<procwatch_core::ResolvedAppSpec>> {
    if let Some(target) = target {
        if target.is_file() && !looks_like_config(&target) {
            let cwd = target
                .parent()
                .map(PathBuf::from)
                .unwrap_or(std::env::current_dir()?);
            let name = target
                .file_stem()
                .and_then(|value| value.to_str())
                .unwrap_or("app")
                .to_string();
            let app = AppSpec {
                name,
                script: Some(
                    target
                        .file_name()
                        .map(PathBuf::from)
                        .unwrap_or_else(|| target.clone()),
                ),
                cwd: Some(cwd),
                ..AppSpec::default()
            };
            let temp_path = std::env::current_dir()?.join("inline-script.json");
            return Ok(procwatch_config::normalize_config(
                ProcwatchConfig {
                    apps: vec![app],
                    ..ProcwatchConfig::default()
                },
                &temp_path,
            )?
            .apps);
        }

        let config = resolve_config(Some(target))?;
        return load_config_apps(&config).await;
    }

    let config = resolve_config(None)?;
    load_config_apps(&config).await
}

async fn resolve_apps_or_desired(target: Option<PathBuf>) -> Result<Vec<ResolvedAppSpec>> {
    let Some(selector) = target.as_ref() else {
        return resolve_apps(None).await;
    };
    if selector.components().count() != 1 || (selector.exists() && selector.extension().is_some()) {
        return resolve_apps(target).await;
    }
    let name = selector.to_string_lossy();
    let mut apps = load_desired_apps().await?;
    let standalone = procwatch_process::load_standalone_apps().await?;
    merge_app_specs(&mut apps, standalone);
    if name != "all" {
        let resolved = resolve_process_selector_name(&name).await?;
        apps.retain(|app| app.name == resolved);
    }
    if !apps.is_empty() {
        return Ok(apps);
    }
    if selector.exists() && name != "all" {
        return resolve_apps(target).await;
    }
    anyhow::bail!(
        "no saved app matches '{name}'. Run `procwatch list` or pass a config or script path"
    )
}

fn looks_like_config(path: &std::path::Path) -> bool {
    if matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("json" | "yaml" | "yml" | "toml")
    ) {
        return true;
    }
    path.file_name()
        .and_then(|value| value.to_str())
        .map(|name| name.starts_with("ecosystem.config."))
        .unwrap_or(false)
}

fn print_json(value: serde_json::Value) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

async fn try_daemon_request(request: IpcRequest) -> Result<Option<IpcResponse>> {
    if !ipc_hint_exists().await {
        return Ok(None);
    }

    match send_ipc(request).await {
        Ok(response) => Ok(Some(response)),
        Err(error) => {
            let daemon_running = daemon_pid()
                .await
                .map(procwatch_platform::is_process_alive)
                .unwrap_or(false);
            if daemon_running {
                Err(error).context("daemon IPC request failed while daemon pid is still alive")
            } else {
                Ok(None)
            }
        }
    }
}

async fn ipc_hint_exists() -> bool {
    #[cfg(unix)]
    {
        ipc_path().exists()
    }
    #[cfg(windows)]
    {
        daemon_pid()
            .await
            .map(procwatch_platform::is_process_alive)
            .unwrap_or(false)
    }
}

#[derive(Debug)]
struct DaemonFailure(IpcResponse);

impl std::fmt::Display for DaemonFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0.error.as_deref().unwrap_or("daemon request failed"))
    }
}

impl std::error::Error for DaemonFailure {}

fn print_ipc_response(response: IpcResponse, json: bool) -> Result<()> {
    if !response.ok {
        return Err(DaemonFailure(response).into());
    }
    if json {
        print_json(serde_json::to_value(&response)?)
    } else {
        output::print_payload(response.payload, false)
    }
}

async fn print_new_log_bytes(
    process: &ManagedProcess,
    stream: &str,
    path: &std::path::Path,
    offsets: &mut std::collections::BTreeMap<PathBuf, LogFollower>,
) -> Result<()> {
    for line in offsets
        .entry(path.to_path_buf())
        .or_default()
        .read_lines(path)
        .await?
    {
        println!("{}", decorate_log_line(process, stream, &line));
    }
    Ok(())
}

fn decorate_log_line(process: &ManagedProcess, stream: &str, line: &str) -> String {
    let worker = process
        .worker_id
        .as_ref()
        .map(|id| format!("/{id}"))
        .unwrap_or_default();
    format!("[{}{worker}] {stream} | {line}", process.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_selector_matches_name_or_pid() {
        let process = ManagedProcess {
            name: "api".to_string(),
            pid: 4242,
            ..ManagedProcess::default()
        };

        let processes = [process];
        assert_eq!(selector_name(&processes, "api"), "api");
        assert_eq!(selector_name(&processes, "4242"), "api");
        assert_eq!(selector_name(&processes, "worker"), "worker");
        let numeric = ManagedProcess {
            name: "4242".into(),
            pid: 7,
            ..Default::default()
        };
        let selected = select_processes(vec![processes[0].clone(), numeric], Some("4242"));
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].pid, 7);
    }
}
