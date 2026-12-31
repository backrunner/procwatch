use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::Utc;
use procwatch_core::{ManagedProcess, ProcwatchError, ProcwatchResult, ResolvedAppSpec};
use procwatch_platform::state_dir;
use rusqlite::{params, Connection, OptionalExtension};
use serde::de::DeserializeOwned;

fn db_path() -> PathBuf {
    state_dir().join("state.sqlite3")
}

fn legacy_process_path() -> PathBuf {
    state_dir().join("processes.json")
}

fn legacy_desired_path() -> PathBuf {
    state_dir().join("desired-apps.json")
}

pub async fn load_processes() -> ProcwatchResult<Vec<ManagedProcess>> {
    tokio::task::spawn_blocking(load_processes_blocking)
        .await
        .map_err(|error| ProcwatchError::Process(format!("state store task failed: {error}")))?
}

pub async fn save_processes(processes: &[ManagedProcess]) -> ProcwatchResult<()> {
    let processes = processes.to_vec();
    tokio::task::spawn_blocking(move || save_processes_blocking(&processes))
        .await
        .map_err(|error| ProcwatchError::Process(format!("state store task failed: {error}")))?
}

pub async fn load_desired_apps() -> ProcwatchResult<Vec<ResolvedAppSpec>> {
    load_app_specs("SELECT json FROM desired_apps ORDER BY name ASC").await
}

/// Standalone specs live only as long as their process records. They are never
/// included in the daemon's restore set.
pub async fn load_standalone_apps() -> ProcwatchResult<Vec<ResolvedAppSpec>> {
    load_app_specs("SELECT json FROM standalone_apps ORDER BY name ASC").await
}

async fn load_app_specs(sql: &'static str) -> ProcwatchResult<Vec<ResolvedAppSpec>> {
    tokio::task::spawn_blocking(move || load_app_specs_blocking(sql))
        .await
        .map_err(|error| ProcwatchError::Process(format!("state store task failed: {error}")))?
}

pub async fn save_desired_apps(apps: &[ResolvedAppSpec]) -> ProcwatchResult<()> {
    let apps = apps.to_vec();
    tokio::task::spawn_blocking(move || save_desired_apps_blocking(&apps))
        .await
        .map_err(|error| ProcwatchError::Process(format!("state store task failed: {error}")))?
}

pub async fn upsert_process(process: ManagedProcess) -> ProcwatchResult<()> {
    upsert_process_with_spec(process, None).await
}

pub(crate) async fn upsert_process_with_spec(
    process: ManagedProcess,
    standalone: Option<ResolvedAppSpec>,
) -> ProcwatchResult<()> {
    tokio::task::spawn_blocking(move || upsert_process_blocking(process, standalone))
        .await
        .map_err(|error| ProcwatchError::Process(format!("state store task failed: {error}")))?
}

pub async fn remove_process(name: &str) -> ProcwatchResult<Option<ManagedProcess>> {
    let name = name.to_string();
    tokio::task::spawn_blocking(move || remove_process_blocking(&name))
        .await
        .map_err(|error| ProcwatchError::Process(format!("state store task failed: {error}")))?
}

fn load_processes_blocking() -> ProcwatchResult<Vec<ManagedProcess>> {
    let conn = open_connection()?;
    let mut stmt = conn
        .prepare("SELECT json FROM processes ORDER BY name ASC")
        .map_err(db_error)?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(db_error)?;
    let mut processes = Vec::new();
    for row in rows {
        let raw = row.map_err(db_error)?;
        processes.push(serde_json::from_str(&raw).map_err(ProcwatchError::Json)?);
    }
    Ok(processes)
}

fn save_processes_blocking(processes: &[ManagedProcess]) -> ProcwatchResult<()> {
    let mut conn = open_connection()?;
    let tx = conn.transaction().map_err(db_error)?;
    tx.execute("DELETE FROM processes", []).map_err(db_error)?;
    {
        let mut stmt = tx
            .prepare("INSERT OR REPLACE INTO processes(name, json) VALUES(?1, ?2)")
            .map_err(db_error)?;
        for process in processes {
            persist_process(&mut stmt, process)?;
        }
    }
    set_schema_version(&tx)?;
    tx.commit().map_err(db_error)?;
    Ok(())
}

fn load_app_specs_blocking(sql: &str) -> ProcwatchResult<Vec<ResolvedAppSpec>> {
    let conn = open_connection()?;
    let mut stmt = conn.prepare(sql).map_err(db_error)?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(db_error)?;
    let mut apps = Vec::new();
    for row in rows {
        let raw = row.map_err(db_error)?;
        apps.push(serde_json::from_str(&raw).map_err(ProcwatchError::Json)?);
    }
    Ok(apps)
}

fn save_desired_apps_blocking(apps: &[ResolvedAppSpec]) -> ProcwatchResult<()> {
    let mut conn = open_connection()?;
    let tx = conn.transaction().map_err(db_error)?;
    tx.execute("DELETE FROM desired_apps", [])
        .map_err(db_error)?;
    {
        let mut stmt = tx
            .prepare("INSERT OR REPLACE INTO desired_apps(name, json) VALUES(?1, ?2)")
            .map_err(db_error)?;
        for app in apps {
            persist_desired_app(&mut stmt, app)?;
        }
    }
    set_schema_version(&tx)?;
    tx.commit().map_err(db_error)?;
    Ok(())
}

fn upsert_process_blocking(
    process: ManagedProcess,
    standalone: Option<ResolvedAppSpec>,
) -> ProcwatchResult<()> {
    let mut conn = open_connection()?;
    let tx = conn.transaction().map_err(db_error)?;
    {
        let mut stmt = tx
            .prepare("INSERT OR REPLACE INTO processes(name, json) VALUES(?1, ?2)")
            .map_err(db_error)?;
        persist_process(&mut stmt, &process)?;
    }
    // REPLACE above deletes the previous row, cascading any old standalone spec.
    if let Some(app) = standalone {
        let mut stmt = tx
            .prepare("INSERT INTO standalone_apps(name, json) VALUES(?1, ?2)")
            .map_err(db_error)?;
        persist_desired_app(&mut stmt, &app)?;
    }
    set_schema_version(&tx)?;
    tx.commit().map_err(db_error)?;
    Ok(())
}

fn remove_process_blocking(name: &str) -> ProcwatchResult<Option<ManagedProcess>> {
    let mut conn = open_connection()?;
    let tx = conn.transaction().map_err(db_error)?;
    let removed = tx
        .query_row(
            "SELECT json FROM processes WHERE name = ?1",
            [name],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(db_error)?
        .map(|raw| serde_json::from_str(&raw).map_err(ProcwatchError::Json))
        .transpose()?;
    tx.execute("DELETE FROM processes WHERE name = ?1", [name])
        .map_err(db_error)?;
    set_schema_version(&tx)?;
    tx.commit().map_err(db_error)?;
    Ok(removed)
}

fn persist_process(
    stmt: &mut rusqlite::Statement<'_>,
    process: &ManagedProcess,
) -> ProcwatchResult<()> {
    let json = serde_json::to_string(process).map_err(ProcwatchError::Json)?;
    stmt.execute(params![process.name, json])
        .map_err(db_error)?;
    Ok(())
}

fn persist_desired_app(
    stmt: &mut rusqlite::Statement<'_>,
    app: &ResolvedAppSpec,
) -> ProcwatchResult<()> {
    let json = serde_json::to_string(app).map_err(ProcwatchError::Json)?;
    stmt.execute(params![app.name, json]).map_err(db_error)?;
    Ok(())
}

pub(crate) fn open_connection() -> ProcwatchResult<Connection> {
    let dir = state_dir();
    std::fs::create_dir_all(&dir).map_err(ProcwatchError::Io)?;
    let mut conn = Connection::open(db_path()).map_err(db_error)?;
    conn.busy_timeout(Duration::from_secs(5))
        .map_err(db_error)?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(db_error)?;
    conn.pragma_update(None, "journal_mode", "WAL")
        .map_err(db_error)?;
    ensure_schema(&conn)?;
    migrate_legacy_state(&mut conn)?;
    Ok(conn)
}

fn ensure_schema(conn: &Connection) -> ProcwatchResult<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS meta (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS processes (
            name TEXT PRIMARY KEY,
            json TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS desired_apps (
            name TEXT PRIMARY KEY,
            json TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS standalone_apps (
            name TEXT PRIMARY KEY REFERENCES processes(name) ON DELETE CASCADE,
            json TEXT NOT NULL
        );
        "#,
    )
    .map_err(db_error)?;
    Ok(())
}

fn migrate_legacy_state(conn: &mut Connection) -> ProcwatchResult<()> {
    let version = conn
        .query_row(
            "SELECT value FROM meta WHERE key = 'schema_version'",
            [],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(db_error)?;
    if version.as_deref() == Some("1") {
        return Ok(());
    }

    if legacy_process_path().exists() {
        let processes: Vec<ManagedProcess> =
            load_legacy_json_vec(&legacy_process_path(), "processes")?;
        if !processes.is_empty() {
            let tx = conn.transaction().map_err(db_error)?;
            tx.execute("DELETE FROM processes", []).map_err(db_error)?;
            {
                let mut stmt = tx
                    .prepare("INSERT OR REPLACE INTO processes(name, json) VALUES(?1, ?2)")
                    .map_err(db_error)?;
                for process in &processes {
                    persist_process(&mut stmt, process)?;
                }
            }
            tx.commit().map_err(db_error)?;
        }
        backup_legacy_file(&legacy_process_path());
    }

    if legacy_desired_path().exists() {
        let apps: Vec<ResolvedAppSpec> =
            load_legacy_json_vec(&legacy_desired_path(), "desired-apps")?;
        if !apps.is_empty() {
            let tx = conn.transaction().map_err(db_error)?;
            tx.execute("DELETE FROM desired_apps", [])
                .map_err(db_error)?;
            {
                let mut stmt = tx
                    .prepare("INSERT OR REPLACE INTO desired_apps(name, json) VALUES(?1, ?2)")
                    .map_err(db_error)?;
                for app in &apps {
                    persist_desired_app(&mut stmt, app)?;
                }
            }
            tx.commit().map_err(db_error)?;
        }
        backup_legacy_file(&legacy_desired_path());
    }

    set_schema_version(conn)?;
    Ok(())
}

fn set_schema_version(conn: &Connection) -> ProcwatchResult<()> {
    conn.execute(
        "INSERT OR REPLACE INTO meta(key, value) VALUES('schema_version', '1')",
        [],
    )
    .map_err(db_error)?;
    Ok(())
}

fn load_legacy_json_vec<T>(path: &Path, backup_prefix: &str) -> ProcwatchResult<Vec<T>>
where
    T: DeserializeOwned,
{
    let raw = std::fs::read_to_string(path).map_err(ProcwatchError::Io)?;
    match serde_json::from_str(&raw) {
        Ok(value) => Ok(value),
        Err(error) => {
            backup_corrupt_legacy_state(path, backup_prefix, &raw)?;
            let _ = error;
            Ok(Vec::new())
        }
    }
}

fn backup_corrupt_legacy_state(path: &Path, prefix: &str, raw: &str) -> ProcwatchResult<()> {
    let backup = state_dir().join(format!(
        "{prefix}.corrupt.{}.json",
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    match std::fs::rename(path, &backup) {
        Ok(()) => Ok(()),
        Err(_) => {
            std::fs::write(&backup, raw).map_err(ProcwatchError::Io)?;
            let _ = std::fs::remove_file(path);
            Ok(())
        }
    }
}

fn backup_legacy_file(path: &Path) {
    if !path.exists() {
        return;
    }
    let backup = path.with_extension("json.migrated");
    let _ = std::fs::rename(path, backup);
}

pub(crate) fn db_error(error: impl std::fmt::Display) -> ProcwatchError {
    ProcwatchError::Process(format!("state store error: {error}"))
}

#[cfg(test)]
mod tests;
