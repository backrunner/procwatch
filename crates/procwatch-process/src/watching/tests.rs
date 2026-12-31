use super::*;
use procwatch_core::{ExecMode, Instances, LogPolicy, RestartPolicy, WatchSpec};
use std::collections::BTreeMap;
#[test]
fn watch_snapshot_changes_for_tracked_files() {
    let dir = temp_dir("snapshot-change");
    std::fs::write(dir.join("server.js"), "console.log(1);\n").unwrap();
    let mut app = test_app(&dir);
    app.watch.paths = vec![PathBuf::from(".")];

    let first = snapshot_app(&app).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    std::fs::write(dir.join("server.js"), "console.log(2);\n").unwrap();
    let second = snapshot_app(&app).unwrap();

    std::fs::remove_dir_all(&dir).unwrap();
    assert_ne!(first, second);
}

#[test]
fn watch_snapshot_ignores_configured_paths() {
    let dir = temp_dir("snapshot-ignore");
    std::fs::create_dir_all(dir.join("tmp")).unwrap();
    std::fs::write(dir.join("tmp").join("ignored.js"), "console.log(1);\n").unwrap();
    let mut app = test_app(&dir);
    app.watch.ignore = vec!["tmp".to_string()];

    let first = snapshot_app(&app).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    std::fs::write(dir.join("tmp").join("ignored.js"), "console.log(2);\n").unwrap();
    let second = snapshot_app(&app).unwrap();

    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(first, second);
}

fn temp_dir(name: &str) -> PathBuf {
    let id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("procwatch-{name}-{}-{id}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn test_app(cwd: &std::path::Path) -> ResolvedAppSpec {
    ResolvedAppSpec {
        name: "watch-test".to_string(),
        script: Some(PathBuf::from("server.js")),
        command: None,
        cwd: cwd.to_path_buf(),
        args: Vec::new(),
        node_args: Vec::new(),
        interpreter: "node".to_string(),
        interpreter_args: Vec::new(),
        package_manager: None,
        package_script: None,
        env: BTreeMap::new(),
        exec_mode: ExecMode::Fork,
        instances: Instances::Count(1),
        watch: WatchSpec {
            enabled: true,
            ..WatchSpec::default()
        },
        restart: RestartPolicy::default(),
        max_memory_restart: None,
        cron_restart: None,
        log: LogPolicy::default(),
    }
}

#[test]
fn debounces_a_burst_and_retries_until_acknowledged() {
    let dir = temp_dir("debounce");
    std::fs::write(dir.join("server.js"), "initial").unwrap();
    let mut app = test_app(&dir);
    app.watch.debounce_ms = 200;
    let mut watch = WatchState::new(app).unwrap();
    let now = Instant::now();
    std::fs::write(dir.join("server.js"), "first edit").unwrap();
    assert!(!watch.changed(now).unwrap());
    std::fs::write(dir.join("server.js"), "second edit").unwrap();
    assert!(!watch.changed(now + Duration::from_millis(150)).unwrap());
    assert!(!watch.changed(now + Duration::from_millis(300)).unwrap());
    assert!(watch.changed(now + Duration::from_millis(350)).unwrap());
    assert!(watch.changed(now + Duration::from_millis(400)).unwrap());
    watch.acknowledge();
    assert!(!watch.changed(now + Duration::from_millis(450)).unwrap());
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn ignores_symlink_cycles_and_own_custom_logs() {
    let dir = temp_dir("symlink");
    std::fs::write(dir.join("server.js"), "initial").unwrap();
    std::os::unix::fs::symlink(&dir, dir.join("cycle")).unwrap();
    let mut app = test_app(&dir);
    app.log.out_file = Some(dir.join("custom.log"));
    let before = snapshot_app(&app).unwrap();
    std::fs::write(dir.join("custom.log"), "log output").unwrap();
    std::fs::write(dir.join("custom.log.1"), "rotated output").unwrap();
    assert_eq!(snapshot_app(&app).unwrap(), before);
    std::fs::remove_dir_all(dir).unwrap();
}
