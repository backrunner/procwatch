use procwatch_core::{ManagedProcess, ProcwatchError, ProcwatchResult};
use rusqlite::{params, OptionalExtension, TransactionBehavior};

use crate::state_store::{db_error, open_connection};

/// Apply an exit/metadata update only to the process incarnation that produced it.
pub async fn update_process_if_pid(
    name: String,
    pid: u32,
    update: impl FnOnce(&mut ManagedProcess) + Send + 'static,
) -> ProcwatchResult<()> {
    tokio::task::spawn_blocking(move || {
        let mut conn = open_connection()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let raw: Option<String> = tx
            .query_row(
                "SELECT json FROM processes WHERE name = ?1 AND json_extract(json, '$.pid') = ?2",
                params![name, pid],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_error)?;
        if let Some(raw) = raw {
            let mut process: ManagedProcess =
                serde_json::from_str(&raw).map_err(ProcwatchError::Json)?;
            update(&mut process);
            tx.execute(
                "UPDATE processes SET json = ?1 WHERE name = ?2",
                params![
                    serde_json::to_string(&process).map_err(ProcwatchError::Json)?,
                    name
                ],
            )
            .map_err(db_error)?;
        }
        tx.commit().map_err(db_error)
    })
    .await
    .map_err(|error| ProcwatchError::Process(format!("state store task failed: {error}")))?
}

pub async fn remove_process_if_pid(name: String, pid: u32) -> ProcwatchResult<bool> {
    tokio::task::spawn_blocking(move || {
        let conn = open_connection()?;
        conn.execute(
            "DELETE FROM processes WHERE name = ?1 AND json_extract(json, '$.pid') = ?2",
            params![name, pid],
        )
        .map(|count| count > 0)
        .map_err(db_error)
    })
    .await
    .map_err(|error| ProcwatchError::Process(format!("state store task failed: {error}")))?
}
