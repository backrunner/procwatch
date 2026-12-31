use std::collections::BTreeMap;
use std::ffi::OsString;
use std::sync::OnceLock;

use procwatch_core::{
    ExecMode, Instances, LogPolicy, ProcessStatus, RestartPolicy, RuntimeCommand, WatchSpec,
};

use super::*;
use crate::{remove_process_if_pid, update_process_if_pid};

#[tokio::test]
async fn delayed_exit_and_prune_do_not_overwrite_replacement_or_other_apps() {
    let _lock = env_lock().lock().await;
    let _guard = ProcwatchHomeGuard::install("concurrent-updates");
    let first = ManagedProcess {
        name: "api".into(),
        pid: 10,
        ..ManagedProcess::default()
    };
    let second = ManagedProcess {
        name: "worker".into(),
        pid: 20,
        ..ManagedProcess::default()
    };
    save_processes(&[first, second.clone()]).await.unwrap();
    let replacement = ManagedProcess {
        name: "api".into(),
        pid: 11,
        ..ManagedProcess::default()
    };
    upsert_process(replacement.clone()).await.unwrap();
    update_process_if_pid("api".into(), 10, |process| process.last_exit_code = Some(1))
        .await
        .unwrap();
    assert!(!remove_process_if_pid("api".into(), 10).await.unwrap());
    assert_eq!(load_processes().await.unwrap(), vec![replacement, second]);
    update_process_if_pid("api".into(), 11, |process| process.last_exit_code = Some(2))
        .await
        .unwrap();
    let processes = load_processes().await.unwrap();
    assert_eq!(processes[0].last_exit_code, Some(2));
    assert_eq!(processes[1].last_exit_code, None);
}

static ENV_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

fn env_lock() -> &'static tokio::sync::Mutex<()> {
    ENV_LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

struct ProcwatchHomeGuard {
    previous: Option<OsString>,
    home: PathBuf,
}

impl ProcwatchHomeGuard {
    fn install(name: &str) -> Self {
        let previous = std::env::var_os("PROCWATCH_HOME");
        let home = std::env::temp_dir().join(format!(
            "procwatch-state-store-{name}-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::env::set_var("PROCWATCH_HOME", &home);
        Self { previous, home }
    }
}

impl Drop for ProcwatchHomeGuard {
    fn drop(&mut self) {
        if let Some(previous) = &self.previous {
            std::env::set_var("PROCWATCH_HOME", previous);
        } else {
            std::env::remove_var("PROCWATCH_HOME");
        }
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

#[tokio::test]
async fn saves_and_loads_processes() {
    let _lock = env_lock().lock().await;
    let _guard = ProcwatchHomeGuard::install("roundtrip");
    let process = ManagedProcess {
        name: "app".to_string(),
        pid: 123,
        status: ProcessStatus::Running,
        cwd: PathBuf::from("/tmp/app"),
        command: RuntimeCommand {
            program: PathBuf::from("node"),
            args: vec!["server.js".to_string()],
            cwd: PathBuf::from("/tmp/app"),
            env: BTreeMap::new(),
        },
        started_at: Utc::now(),
        out_log: PathBuf::from("/tmp/app/out.log"),
        err_log: PathBuf::from("/tmp/app/err.log"),
        ..ManagedProcess::default()
    };

    save_processes(std::slice::from_ref(&process))
        .await
        .expect("state save should succeed");
    assert_eq!(
        load_processes().await.expect("state load should succeed"),
        vec![process]
    );
    assert!(db_path().exists(), "sqlite database should be created");
}

#[tokio::test]
async fn migrates_legacy_json_state() {
    let _lock = env_lock().lock().await;
    let _guard = ProcwatchHomeGuard::install("legacy-migration");
    std::fs::create_dir_all(state_dir()).unwrap();
    let process = ManagedProcess {
        name: "legacy".to_string(),
        pid: 321,
        status: ProcessStatus::Running,
        cwd: PathBuf::from("/tmp/legacy"),
        command: RuntimeCommand {
            program: PathBuf::from("node"),
            args: vec!["server.js".to_string()],
            cwd: PathBuf::from("/tmp/legacy"),
            env: BTreeMap::new(),
        },
        started_at: Utc::now(),
        out_log: PathBuf::from("/tmp/legacy/out.log"),
        err_log: PathBuf::from("/tmp/legacy/err.log"),
        ..ManagedProcess::default()
    };
    std::fs::write(
        legacy_process_path(),
        serde_json::to_string_pretty(&vec![process.clone()]).unwrap(),
    )
    .unwrap();

    assert_eq!(
        load_processes()
            .await
            .expect("legacy migration should work"),
        vec![process]
    );
    assert!(db_path().exists(), "sqlite database should be created");
}

#[tokio::test]
async fn saves_and_loads_desired_apps() {
    let _lock = env_lock().lock().await;
    let _guard = ProcwatchHomeGuard::install("desired-apps");
    let app = test_app();
    save_desired_apps(std::slice::from_ref(&app))
        .await
        .expect("desired app save should succeed");

    assert_eq!(
        load_desired_apps()
            .await
            .expect("desired app load should succeed"),
        vec![app]
    );
}

#[tokio::test]
async fn standalone_specs_follow_their_process_and_never_enter_daemon_restore() {
    let _lock = env_lock().lock().await;
    let _guard = ProcwatchHomeGuard::install("standalone-apps");
    let app = test_app();
    let process = ManagedProcess {
        name: app.name.clone(),
        pid: 10,
        ..Default::default()
    };
    upsert_process_with_spec(process.clone(), Some(app.clone()))
        .await
        .unwrap();
    assert!(load_desired_apps().await.unwrap().is_empty());
    assert!(!remove_process_if_pid(app.name.clone(), 9).await.unwrap());
    assert_eq!(load_standalone_apps().await.unwrap(), vec![app.clone()]);
    upsert_process(process.clone()).await.unwrap();
    assert!(load_standalone_apps().await.unwrap().is_empty());
    upsert_process_with_spec(process, Some(app.clone()))
        .await
        .unwrap();
    assert!(remove_process_if_pid(app.name, 10).await.unwrap());
    assert!(load_standalone_apps().await.unwrap().is_empty());
}

fn test_app() -> ResolvedAppSpec {
    ResolvedAppSpec {
        name: "api".to_string(),
        script: Some(PathBuf::from("server.js")),
        command: None,
        cwd: PathBuf::from("/tmp/api"),
        args: vec!["--port".to_string(), "3000".to_string()],
        node_args: vec![],
        interpreter: "node".to_string(),
        interpreter_args: vec![],
        package_manager: None,
        package_script: None,
        env: BTreeMap::from([("NODE_ENV".to_string(), "test".to_string())]),
        exec_mode: ExecMode::Fork,
        instances: Instances::Count(1),
        watch: WatchSpec::default(),
        restart: RestartPolicy::default(),
        max_memory_restart: None,
        cron_restart: None,
        log: LogPolicy::default(),
    }
}
