use std::collections::HashMap;
use std::fs::File;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use procwatch_core::{ProcwatchError, ProcwatchResult};
use procwatch_platform::{app_lock_path, lock_contended, open_lock, try_lock};

// Only long-lived supervised apps are retained here. Standalone commands hold a
// temporary lease for the whole read/stop/spawn/update transaction.
fn owners() -> &'static Mutex<HashMap<PathBuf, Arc<File>>> {
    static OWNERS: OnceLock<Mutex<HashMap<PathBuf, Arc<File>>>> = OnceLock::new();
    OWNERS.get_or_init(Default::default)
}

pub(crate) struct OperationGuard {
    _operation: File,
    owner: Arc<File>,
    key: PathBuf,
}

impl OperationGuard {
    pub(crate) fn retain_owner(&self) {
        owners()
            .lock()
            .unwrap()
            .insert(self.key.clone(), self.owner.clone());
    }

    pub(crate) fn release_owner(&self) {
        owners().lock().unwrap().remove(&self.key);
    }

    pub(crate) fn into_foreground(self) -> ProcwatchResult<Arc<File>> {
        if owners().lock().unwrap().contains_key(&self.key) {
            return Err(ProcwatchError::Process(
                "app already has a supervisor".into(),
            ));
        }
        Ok(self.owner)
    }
}

pub(crate) async fn lock_operation(name: &str) -> ProcwatchResult<OperationGuard> {
    let operation = open_lock(&app_lock_path(name, "operation")?)?;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        match try_lock(&operation) {
            Ok(()) => break,
            Err(error) if lock_contended(&error) && Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            Err(error) => {
                return Err(ProcwatchError::Process(format!(
                    "app {name} has another lifecycle operation in progress: {error}"
                )))
            }
        }
    }
    let key = app_lock_path(name, "owner")?;
    let existing = owners().lock().unwrap().get(&key).cloned();
    let owner = if let Some(owner) = existing {
        owner
    } else {
        let file = open_lock(&key)?;
        try_lock(&file).map_err(|error| ProcwatchError::Process(format!(
            "app {name} is owned by another supervisor; use its daemon commands or stop its foreground/watch session first: {error}"
        )))?;
        Arc::new(file)
    };
    Ok(OperationGuard {
        _operation: operation,
        owner,
        key,
    })
}
