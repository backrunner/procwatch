use std::path::{Path, PathBuf};

use procwatch_core::{
    ExecMode, Instances, ProcwatchError, ProcwatchResult, ResolvedAppSpec, RuntimeCommand,
};
use procwatch_platform::{app_path_component, find_program, procwatch_home};

use crate::assets;
use crate::{package_manager_from_workspace, read_package_json};

pub fn resolve_runtime_command(app: &ResolvedAppSpec) -> ProcwatchResult<RuntimeCommand> {
    if !app.cwd.is_dir() {
        return Err(ProcwatchError::Runtime(format!(
            "cwd for {} is not a directory: {}",
            app.name,
            app.cwd.display()
        )));
    }
    let instances = resolve_instances(&app.instances)?;
    if app.exec_mode == ExecMode::Cluster {
        return resolve_cluster(app, instances);
    }

    if app.package_script.is_some() {
        return resolve_package_script(app);
    }

    if let Some(command) = &app.command {
        return resolve_custom_command(app, command);
    }

    resolve_script(app)
}

fn resolve_cluster(app: &ResolvedAppSpec, instances: usize) -> ProcwatchResult<RuntimeCommand> {
    // Native cluster workers use the master's Node executable.
    let node = if is_node_program(&app.interpreter) {
        resolve_program(&app.interpreter, Some(&app.cwd))?
    } else {
        resolve_program("node", Some(&app.cwd))?
    };
    let shim = cluster_shim_path()?;
    let worker = resolve_worker_plan(app)?;
    let spec = serde_json::json!({
        "name": app.name,
        "instances": instances,
        "controlPath": cluster_control_path(&app.name),
        "worker": worker,
    });

    Ok(RuntimeCommand {
        program: node,
        args: vec![
            shim.to_string_lossy().to_string(),
            serde_json::to_string(&spec).map_err(ProcwatchError::Json)?,
        ],
        cwd: app.cwd.clone(),
        env: app.env.clone(),
    })
}

fn resolve_worker_plan(app: &ResolvedAppSpec) -> ProcwatchResult<serde_json::Value> {
    let script = app.script.as_ref().ok_or_else(|| {
        ProcwatchError::Runtime(format!("cluster app {} requires script", app.name))
    })?;
    let command = resolve_script(app)?;
    let script_path = absolutize(&app.cwd, script);
    let interpreter = if is_node_program(&app.interpreter) {
        "node".to_string()
    } else {
        command.program.to_string_lossy().to_string()
    };
    // The shim already inherits the app environment. Keep values out of argv
    // where they would also appear in process listings and doctor output.
    Ok(serde_json::json!({
        "script": script_path,
        "args": app.args,
        "nodeArgs": app.node_args,
        "interpreter": interpreter,
        "interpreterArgs": app.interpreter_args,
        "cwd": app.cwd,
    }))
}

fn cluster_shim_path() -> ProcwatchResult<PathBuf> {
    assets::cluster_shim_path().map_err(|error| ProcwatchError::Runtime(error.message()))
}

pub fn cluster_control_path(name: &str) -> PathBuf {
    procwatch_home()
        .join("cluster")
        .join(format!("{}.addr", app_path_component(name)))
}

pub fn resolve_instances(instances: &Instances) -> ProcwatchResult<usize> {
    match instances {
        Instances::Count(0) => Err(ProcwatchError::Runtime(
            "instances must be a positive integer or \"max\"".to_string(),
        )),
        Instances::Count(value) => Ok(usize::from(*value)),
        Instances::Max(value) if value.trim().eq_ignore_ascii_case("max") => {
            std::thread::available_parallelism()
                .map(usize::from)
                .map_err(ProcwatchError::Io)
        }
        Instances::Max(value) => Err(ProcwatchError::Runtime(format!(
            "unsupported instances value: {value}; use a positive integer or \"max\""
        ))),
    }
}

pub fn validate_runtime(app: &ResolvedAppSpec) -> ProcwatchResult<()> {
    resolve_runtime_command(app)?;
    validate_node_runtime_modules(app)
}

fn resolve_script(app: &ResolvedAppSpec) -> ProcwatchResult<RuntimeCommand> {
    let script = app
        .script
        .as_ref()
        .ok_or_else(|| ProcwatchError::Runtime(format!("app {} is missing script", app.name)))?;
    let script_path = absolutize(&app.cwd, script);
    if !script_path.is_file() {
        return Err(ProcwatchError::Runtime(format!(
            "script not found for {}: {}",
            app.name,
            script_path.display()
        )));
    }

    let ext = script_path.extension().and_then(|value| value.to_str());
    let is_ts = matches!(ext, Some("ts" | "mts" | "cts"));
    let has_loader = !app.node_args.is_empty() || !app.interpreter_args.is_empty();
    let interpreter = app.interpreter.as_str();

    if is_ts && is_node_program(interpreter) && !has_loader {
        return Err(ProcwatchError::Runtime(format!(
            "TypeScript app {} requires node_args, interpreter_args, or a TS runner such as tsx",
            app.name
        )));
    }

    let program = resolve_program(interpreter, Some(&app.cwd))?;

    let mut args = Vec::new();
    args.extend(app.node_args.clone());
    args.extend(app.interpreter_args.clone());
    args.push(script_path.to_string_lossy().to_string());
    args.extend(app.args.clone());

    Ok(RuntimeCommand {
        program,
        args,
        cwd: app.cwd.clone(),
        env: app.env.clone(),
    })
}

fn resolve_package_script(app: &ResolvedAppSpec) -> ProcwatchResult<RuntimeCommand> {
    let package = read_package_json(&app.cwd)?;
    let script_name = app.package_script.as_deref().unwrap_or("start");
    let has_script = package
        .as_ref()
        .and_then(|package| package.scripts.as_ref())
        .map(|scripts| scripts.contains_key(script_name))
        .unwrap_or(false);
    if !has_script {
        return Err(ProcwatchError::Runtime(format!(
            "package script not found for {}: {}",
            app.name, script_name
        )));
    }

    let manager = match &app.package_manager {
        Some(manager) => manager.clone(),
        None => package_manager_from_workspace(&app.cwd, package.as_ref())?
            .unwrap_or_else(|| "npm".to_string()),
    };
    let manager = normalize_package_manager(&manager)?;
    let program = resolve_program(&manager, Some(&app.cwd))?;

    let mut args = match manager.as_str() {
        "yarn" => vec![script_name.to_string()],
        _ => vec!["run".to_string(), script_name.to_string()],
    };
    if !app.args.is_empty() {
        if manager == "npm" {
            args.push("--".to_string());
        }
        args.extend(app.args.clone());
    }

    Ok(RuntimeCommand {
        program,
        args,
        cwd: app.cwd.clone(),
        env: app.env.clone(),
    })
}

fn resolve_custom_command(app: &ResolvedAppSpec, command: &str) -> ProcwatchResult<RuntimeCommand> {
    let program = resolve_program(command, Some(&app.cwd))?;

    Ok(RuntimeCommand {
        program,
        args: app.args.clone(),
        cwd: app.cwd.clone(),
        env: app.env.clone(),
    })
}

fn normalize_package_manager(value: &str) -> ProcwatchResult<String> {
    let name = value.split('@').next().unwrap_or(value);
    match name {
        "npm" | "pnpm" | "yarn" | "bun" => Ok(name.to_string()),
        _ => Err(ProcwatchError::Runtime(format!(
            "unsupported package manager: {value}"
        ))),
    }
}

fn absolutize(cwd: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

fn resolve_program(program: &str, cwd: Option<&Path>) -> ProcwatchResult<PathBuf> {
    if is_node_program(program) {
        if let Some(path) = node_path_override() {
            if path.is_file() {
                return std::path::absolute(path).map_err(ProcwatchError::Io);
            }
            return Err(ProcwatchError::Runtime(format!(
                "configured node executable not found: {}",
                path.display()
            )));
        }
    }

    find_program(program, cwd)
        .filter(|path| path.is_file())
        .ok_or_else(|| ProcwatchError::Runtime(format!("program not found: {}", program)))
}

fn is_node_program(program: &str) -> bool {
    let file_name = Path::new(program)
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or(program);
    matches!(file_name, "node" | "node.exe")
}

fn node_path_override() -> Option<PathBuf> {
    std::env::var_os("PROCWATCH_NODE_PATH")
        .or_else(|| std::env::var_os("PROMON_NODE_PATH"))
        .map(PathBuf::from)
}

fn validate_node_runtime_modules(app: &ResolvedAppSpec) -> ProcwatchResult<()> {
    if !is_node_program(&app.interpreter) {
        return Ok(());
    }

    let args = app
        .node_args
        .iter()
        .chain(&app.interpreter_args)
        .map(String::as_str)
        .collect::<Vec<_>>();

    for module in node_runtime_module_refs(&args)? {
        validate_node_runtime_module(&app.cwd, module)?;
    }
    Ok(())
}

fn node_runtime_module_refs<'a>(args: &[&'a str]) -> ProcwatchResult<Vec<&'a str>> {
    let mut refs = Vec::new();
    let mut args = args.iter().copied();
    while let Some(arg) = args.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) => (flag, Some(value)),
            None => (arg, None),
        };
        if matches!(
            flag,
            "--import" | "--require" | "-r" | "--loader" | "--experimental-loader"
        ) {
            let module = inline
                .or_else(|| args.next())
                .filter(|value| !value.trim().is_empty() && !value.starts_with('-'))
                .ok_or_else(|| ProcwatchError::Runtime(format!("{flag} requires a module")))?;
            refs.push(module);
        }
    }
    Ok(refs)
}

fn validate_node_runtime_module(cwd: &Path, module: &str) -> ProcwatchResult<()> {
    if module.starts_with("node:") || module.starts_with("data:") {
        return Ok(());
    }

    if module.starts_with("file:") {
        return Ok(());
    }

    let module_path = Path::new(module);
    if module_path.is_absolute() || module.starts_with("./") || module.starts_with("../") {
        let path = absolutize(cwd, module_path);
        if path.exists() {
            return Ok(());
        }
        return Err(ProcwatchError::Runtime(format!(
            "runtime loader not found: {}",
            path.display()
        )));
    }

    let Some(package_name) = package_name_from_module_ref(module) else {
        return Err(ProcwatchError::Runtime(format!(
            "invalid runtime module: {module}"
        )));
    };
    if node_package_exists(cwd, package_name) {
        return Ok(());
    }

    Err(ProcwatchError::Runtime(format!(
        "runtime module not found: {module}; install {package_name} in the app workspace or configure a different loader"
    )))
}

fn package_name_from_module_ref(value: &str) -> Option<&str> {
    let mut parts = value.split('/');
    let first = parts.next()?;
    if first.is_empty() {
        return None;
    }
    if first.starts_with('@') {
        let second = parts.next()?;
        if second.is_empty() {
            return None;
        }
        return Some(&value[..first.len() + 1 + second.len()]);
    }
    Some(first)
}

fn node_package_exists(cwd: &Path, package_name: &str) -> bool {
    cwd.ancestors()
        .map(|dir| dir.join("node_modules").join(package_name))
        .any(|path| path.exists())
}

#[cfg(test)]
mod tests;
