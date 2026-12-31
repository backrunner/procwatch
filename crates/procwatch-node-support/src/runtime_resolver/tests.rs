use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use procwatch_core::{ExecMode, Instances, LogPolicy, RestartPolicy, WatchSpec};

use super::*;

static FIXTURE_COUNTER: AtomicU64 = AtomicU64::new(0);

#[test]
fn rejects_ts_without_loader() {
    let cwd = fixture_script("ts-without-loader");
    let app = test_script_app(&cwd, Vec::new());
    let err = resolve_runtime_command(&app).unwrap_err();
    assert!(err.to_string().contains("TypeScript"), "{err}");
    let _ = std::fs::remove_dir_all(cwd);
}

#[test]
fn rejects_invalid_instance_values_in_both_modes() {
    let cwd = fixture_script("invalid-instances");
    let mut app = test_script_app(&cwd, vec!["--experimental-strip-types".into()]);
    for mode in [ExecMode::Cluster, ExecMode::Fork] {
        app.exec_mode = mode;
        for value in [Instances::Count(0), Instances::Max("bogus".into())] {
            app.instances = value;
            let error = validate_runtime(&app).unwrap_err();
            assert!(error.to_string().contains("instances"), "{error}");
        }
    }
    let _ = std::fs::remove_dir_all(cwd);
}

#[test]
fn validates_working_directory_and_script_type() {
    let cwd = fixture_script("invalid-cwd");
    let mut app = test_script_app(&cwd, Vec::new());
    app.script = Some(".".into());
    assert!(validate_runtime(&app)
        .unwrap_err()
        .to_string()
        .contains("script"));
    app.command = Some("node".into());
    app.script = None;
    app.cwd = cwd.join("missing");
    assert!(validate_runtime(&app)
        .unwrap_err()
        .to_string()
        .contains("cwd"));
    let _ = std::fs::remove_dir_all(cwd);
}

#[test]
fn cluster_passes_environment_without_writing_values_to_argv() {
    let cwd = fixture_script("cluster-environment");
    let mut app = test_script_app(&cwd, vec!["--experimental-strip-types".into()]);
    app.exec_mode = ExecMode::Cluster;
    app.env.insert("APP_VALUE".into(), "only-in-env".into());
    let command = resolve_runtime_command(&app).unwrap();
    assert_eq!(command.env, app.env);
    assert!(!command.display_command().contains("only-in-env"));
    let _ = std::fs::remove_dir_all(cwd);
}

#[test]
fn scoped_module_parsing_keeps_utf8_boundaries() {
    assert_eq!(
        package_name_from_module_ref("@scope/ 名/sub"),
        Some("@scope/ 名")
    );
    assert_eq!(
        package_name_from_module_ref("@scope/包/esm"),
        Some("@scope/包")
    );
}

#[test]
fn validates_loader_arguments_before_using_the_script_as_a_value() {
    let cwd = fixture_script("invalid-loader-args");
    for args in [
        vec!["--require"],
        vec!["-r", ""],
        vec!["--import="],
        vec!["--loader", "--inspect"],
        vec!["--experimental-loader="],
    ] {
        let app = test_script_app(&cwd, args.iter().map(|arg| arg.to_string()).collect());
        let err = validate_runtime(&app).unwrap_err();
        assert!(
            err.to_string().contains("requires a module"),
            "{args:?}: {err}"
        );
    }
    let _ = std::fs::remove_dir_all(cwd);
}

#[test]
fn explicit_manager_does_not_read_unrelated_ancestor_manifests() {
    let root = fixture_dir("explicit-manager");
    std::fs::write(root.join("package.json"), "{ broken").unwrap();
    let cwd = root.join("api");
    let bin = cwd.join("node_modules").join(".bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("npm"), "").unwrap();
    std::fs::write(
        cwd.join("package.json"),
        r#"{"scripts":{"start":"node server.js"}}"#,
    )
    .unwrap();
    let app = test_package_app(&cwd, Some("npm".into()));
    let command = resolve_runtime_command(&app).unwrap();
    assert_eq!(command.program, bin.join("npm"));
    let _ = std::fs::remove_dir_all(root);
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

    let command =
        resolve_runtime_command(&app).expect("root packageManager should select package manager");

    assert_eq!(command.program, bin.join("pnpm"));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn normalizes_explicit_package_manager_versions() {
    let cwd = fixture_package("pnpm", None);
    let app = test_package_app(&cwd, Some("pnpm@10.0.0".to_string()));

    let command = resolve_runtime_command(&app).expect("versioned package manager should resolve");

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
