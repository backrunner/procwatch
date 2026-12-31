use std::path::{Path, PathBuf};

use procwatch_core::{
    ExecMode, Instances, ProcwatchError, ProcwatchResult, ResolvedAppSpec, RuntimeCommand,
};
use procwatch_platform::{find_program, procwatch_home};

use crate::assets;
use crate::{package_manager_from_workspace, read_package_json};

pub fn resolve_runtime_command(app: &ResolvedAppSpec) -> ProcwatchResult<RuntimeCommand> {
    if app.exec_mode == ExecMode::Cluster {
        return resolve_cluster(app);
    }

    if app.package_script.is_some() {
        return resolve_package_script(app);
    }

    if let Some(command) = &app.command {
        return resolve_custom_command(app, command);
    }

    resolve_script(app)
}

fn resolve_cluster(app: &ResolvedAppSpec) -> ProcwatchResult<RuntimeCommand> {
    let node = resolve_program("node", Some(&app.cwd))?;
    let shim = cluster_shim_path()?;
    let worker = resolve_worker_plan(app)?;
    let spec = serde_json::json!({
        "name": app.name,
        "instances": resolve_instances(&app.instances)?,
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
    Ok(serde_json::json!({
        "script": script_path,
        "args": app.args,
        "nodeArgs": app.node_args,
        "interpreter": interpreter,
        "interpreterArgs": app.interpreter_args,
        "cwd": app.cwd,
        "env": app.env,
    }))
}

fn cluster_shim_path() -> ProcwatchResult<PathBuf> {
    assets::cluster_shim_path().map_err(|error| ProcwatchError::Runtime(error.message()))
}

pub fn cluster_control_path(name: &str) -> PathBuf {
    procwatch_home()
        .join("cluster")
        .join(format!("{}.addr", sanitize_control_name(name)))
}

fn sanitize_control_name(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

pub fn resolve_instances(instances: &Instances) -> ProcwatchResult<usize> {
    match instances {
        Instances::Count(value) => Ok((*value).max(1) as usize),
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
    if !script_path.exists() {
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

    let manager = app
        .package_manager
        .clone()
        .or(package_manager_from_workspace(&app.cwd, package.as_ref())?)
        .unwrap_or_else(|| "npm".to_string());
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
            if path.exists() {
                return Ok(path);
            }
            return Err(ProcwatchError::Runtime(format!(
                "configured node executable not found: {}",
                path.display()
            )));
        }
    }

    find_program(program, cwd)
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

    let mut args = Vec::new();
    args.extend(app.node_args.iter().map(String::as_str));
    args.extend(app.interpreter_args.iter().map(String::as_str));

    for module in node_runtime_module_refs(&args) {
        validate_node_runtime_module(&app.cwd, module)?;
    }
    Ok(())
}

fn node_runtime_module_refs<'a>(args: &'a [&'a str]) -> Vec<&'a str> {
    let mut refs = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = args[index];
        if matches!(
            arg,
            "--import" | "--require" | "-r" | "--loader" | "--experimental-loader"
        ) {
            if let Some(value) = args.get(index + 1) {
                refs.push(*value);
                index += 2;
                continue;
            }
        }

        for prefix in [
            "--import=",
            "--require=",
            "-r=",
            "--loader=",
            "--experimental-loader=",
        ] {
            if let Some(value) = arg.strip_prefix(prefix) {
                if !value.is_empty() {
                    refs.push(value);
                }
            }
        }

        index += 1;
    }
    refs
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
        return Ok(());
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
    let first = parts.next()?.trim();
    if first.is_empty() {
        return None;
    }
    if first.starts_with('@') {
        let second = parts.next()?.trim();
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
mod tests {
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicU64, Ordering};

    use procwatch_core::{ExecMode, Instances, LogPolicy, RestartPolicy, WatchSpec};

    use super::*;

    static FIXTURE_COUNTER: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn rejects_ts_without_loader() {
        let app = ResolvedAppSpec {
            name: "ts-app".to_string(),
            script: Some(PathBuf::from("src/server.ts")),
            command: None,
            cwd: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            args: vec![],
            node_args: vec![],
            interpreter: "node".to_string(),
            interpreter_args: vec![],
            package_manager: None,
            package_script: None,
            env: BTreeMap::new(),
            exec_mode: ExecMode::Fork,
            instances: Instances::Count(1),
            watch: WatchSpec::default(),
            restart: RestartPolicy::default(),
            max_memory_restart: None,
            cron_restart: None,
            log: LogPolicy::default(),
        };

        let err = resolve_runtime_command(&app).unwrap_err();
        assert!(
            err.to_string().contains("script not found") || err.to_string().contains("TypeScript")
        );
    }

    #[test]
    fn resolves_package_manager_script_arguments() {
        for (manager, expected_args) in [
            ("npm", vec!["run", "start", "--", "--port", "3000"]),
            ("pnpm", vec!["run", "start", "--port", "3000"]),
            ("bun", vec!["run", "start", "--port", "3000"]),
            ("yarn", vec!["start", "--port", "3000"]),
        ] {
            let cwd = fixture_package(manager, None);
            let app = test_package_app(&cwd, Some(manager.to_string()));

            let command = resolve_runtime_command(&app)
                .unwrap_or_else(|error| panic!("{manager} should resolve: {error}"));

            assert_eq!(command.program, cwd.join("node_modules/.bin").join(manager));
            assert_eq!(
                command.args,
                expected_args
                    .into_iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
            );
            let _ = std::fs::remove_dir_all(cwd);
        }
    }

    #[test]
    fn detects_package_manager_from_package_json() {
        let cwd = fixture_package("pnpm", Some("pnpm@10.0.0"));
        let app = test_package_app(&cwd, None);

        let command = resolve_runtime_command(&app).expect("package manager should resolve");

        assert_eq!(command.program, cwd.join("node_modules/.bin").join("pnpm"));
        assert_eq!(command.args[0], "run");
        let _ = std::fs::remove_dir_all(cwd);
    }

    #[test]
    fn detects_package_manager_from_monorepo_root_package_json() {
        let root = fixture_dir("workspace-package-manager");
        let cwd = root.join("packages").join("api");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::write(
            root.join("package.json"),
            serde_json::json!({
                "packageManager": "pnpm@10.0.0"
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            cwd.join("package.json"),
            serde_json::json!({
                "scripts": {
                    "start": "node server.js"
                }
            })
            .to_string(),
        )
        .unwrap();
        let bin = root.join("node_modules").join(".bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("pnpm"), "").unwrap();
        let app = test_package_app(&cwd, None);

        let command = resolve_runtime_command(&app)
            .expect("root packageManager should select package manager");

        assert_eq!(command.program, bin.join("pnpm"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn normalizes_explicit_package_manager_versions() {
        let cwd = fixture_package("pnpm", None);
        let app = test_package_app(&cwd, Some("pnpm@10.0.0".to_string()));

        let command =
            resolve_runtime_command(&app).expect("versioned package manager should resolve");

        assert_eq!(command.program, cwd.join("node_modules/.bin").join("pnpm"));
        let _ = std::fs::remove_dir_all(cwd);
    }

    #[test]
    fn validates_missing_node_runtime_loader_modules() {
        let cwd = fixture_script("missing-loader");
        let app = test_script_app(&cwd, vec!["--import".to_string(), "tsx".to_string()]);

        let error = validate_runtime(&app).unwrap_err();

        assert!(error.to_string().contains("runtime module not found: tsx"));
        let _ = std::fs::remove_dir_all(cwd);
    }

    #[test]
    fn validates_hoisted_node_runtime_loader_modules() {
        let root = fixture_dir("hoisted-loader");
        let cwd = root.join("packages").join("api");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::write(cwd.join("server.ts"), "console.log('ok')").unwrap();
        std::fs::create_dir_all(root.join("node_modules").join("tsx")).unwrap();
        let app = test_script_app(&cwd, vec!["--import".to_string(), "tsx".to_string()]);

        validate_runtime(&app).expect("hoisted loader should resolve");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn cluster_validates_typescript_runner_before_spawning_workers() {
        let cwd = fixture_script("cluster-missing-loader");
        let mut app = test_script_app(&cwd, Vec::new());
        app.exec_mode = ExecMode::Cluster;
        assert!(resolve_runtime_command(&app)
            .unwrap_err()
            .to_string()
            .contains("TypeScript"));
        let _ = std::fs::remove_dir_all(cwd);
    }

    #[test]
    fn rejects_unknown_instances_string() {
        let error = resolve_instances(&Instances::Max("banana".to_string())).unwrap_err();

        assert!(error.to_string().contains("unsupported instances value"));
    }

    #[test]
    fn resolves_hoisted_local_bin_interpreters() {
        let root = fixture_dir("hoisted-bin");
        let cwd = root.join("packages").join("api");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::write(cwd.join("server.ts"), "console.log('ok')").unwrap();
        let bin = root.join("node_modules").join(".bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("tsx"), "").unwrap();
        let mut app = test_script_app(&cwd, Vec::new());
        app.interpreter = "tsx".to_string();

        let command = resolve_runtime_command(&app).expect("hoisted interpreter should resolve");

        assert_eq!(command.program, bin.join("tsx"));
        let _ = std::fs::remove_dir_all(root);
    }

    fn test_package_app(cwd: &Path, package_manager: Option<String>) -> ResolvedAppSpec {
        ResolvedAppSpec {
            name: "pkg".to_string(),
            script: None,
            command: None,
            cwd: cwd.to_path_buf(),
            args: vec!["--port".to_string(), "3000".to_string()],
            node_args: vec![],
            interpreter: "node".to_string(),
            interpreter_args: vec![],
            package_manager,
            package_script: Some("start".to_string()),
            env: BTreeMap::new(),
            exec_mode: ExecMode::Fork,
            instances: Instances::Count(1),
            watch: WatchSpec::default(),
            restart: RestartPolicy::default(),
            max_memory_restart: None,
            cron_restart: None,
            log: LogPolicy::default(),
        }
    }

    fn test_script_app(cwd: &Path, node_args: Vec<String>) -> ResolvedAppSpec {
        ResolvedAppSpec {
            name: "script".to_string(),
            script: Some(PathBuf::from("server.ts")),
            command: None,
            cwd: cwd.to_path_buf(),
            args: Vec::new(),
            node_args,
            interpreter: "node".to_string(),
            interpreter_args: Vec::new(),
            package_manager: None,
            package_script: None,
            env: BTreeMap::new(),
            exec_mode: ExecMode::Fork,
            instances: Instances::Count(1),
            watch: WatchSpec::default(),
            restart: RestartPolicy::default(),
            max_memory_restart: None,
            cron_restart: None,
            log: LogPolicy::default(),
        }
    }

    fn fixture_package(manager: &str, package_manager: Option<&str>) -> PathBuf {
        let cwd = fixture_dir(&format!("pm-{manager}"));
        let bin = cwd.join("node_modules/.bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join(manager), "").unwrap();
        let mut package = serde_json::json!({
            "scripts": {
                "start": "node server.js"
            }
        });
        if let Some(package_manager) = package_manager {
            package["packageManager"] = serde_json::json!(package_manager);
        }
        std::fs::write(
            cwd.join("package.json"),
            serde_json::to_string(&package).unwrap(),
        )
        .unwrap();
        cwd
    }

    fn fixture_script(name: &str) -> PathBuf {
        let cwd = fixture_dir(name);
        std::fs::write(cwd.join("server.ts"), "console.log('ok')").unwrap();
        cwd
    }

    fn fixture_dir(name: &str) -> PathBuf {
        let sequence = FIXTURE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let cwd = std::env::temp_dir().join(format!(
            "procwatch-{name}-{}-{sequence}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&cwd).unwrap();
        cwd
    }
}
