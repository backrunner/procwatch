use globset::{Glob, GlobBuilder, GlobSet, GlobSetBuilder};
use procwatch_core::{ProcwatchError, ProcwatchResult, ResolvedAppSpec};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

type Snapshot = std::collections::BTreeMap<PathBuf, (SystemTime, u64)>;

pub struct WatchState {
    pub app: ResolvedAppSpec,
    snapshot: Snapshot,
    pending: Option<(Snapshot, Instant)>,
}

impl WatchState {
    pub fn new(app: ResolvedAppSpec) -> ProcwatchResult<Self> {
        let snapshot = snapshot_app(&app)?;
        Ok(Self {
            app,
            snapshot,
            pending: None,
        })
    }

    pub fn changed(&mut self, now: Instant) -> ProcwatchResult<bool> {
        let next = snapshot_app(&self.app)?;
        if next == self.snapshot {
            self.pending = None;
            return Ok(false);
        }
        match &self.pending {
            Some((pending, since)) if pending == &next => {
                Ok(now.duration_since(*since) >= Duration::from_millis(self.app.watch.debounce_ms))
            }
            _ => {
                self.pending = Some((next, now));
                Ok(false)
            }
        }
    }

    /// A failed restart stays pending for retry on the next tick.
    pub fn acknowledge(&mut self) {
        if let Some((snapshot, _)) = self.pending.take() {
            self.snapshot = snapshot;
        }
    }
}

const DEFAULT_WATCH_IGNORES: &[&str] = &[
    ".git",
    ".procwatch",
    "node_modules",
    "target",
    "**/.git/**",
    "**/.procwatch/**",
    "**/node_modules/**",
    "**/target/**",
];

struct WatchMatcher {
    include: Option<GlobSet>,
    ignore: GlobSet,
    runtime_homes: Vec<PathBuf>,
}

fn snapshot_app(app: &ResolvedAppSpec) -> ProcwatchResult<Snapshot> {
    snapshot_with_home(app, &procwatch_platform::procwatch_home())
}

fn snapshot_with_home(app: &ResolvedAppSpec, home: &Path) -> ProcwatchResult<Snapshot> {
    let mut snapshot = std::collections::BTreeMap::new();
    let matcher = watch_matcher(app, home)?;
    for root in watch_roots(app) {
        if !root.exists() {
            continue;
        }
        collect_snapshot(&app.cwd, &root, &matcher, &mut snapshot)?;
    }
    snapshot.retain(|relative, _| {
        let path = app.cwd.join(relative);
        ![app.log.out_file.as_ref(), app.log.err_file.as_ref()]
            .into_iter()
            .flatten()
            .any(|log| {
                path == *log
                    || (path.parent() == log.parent()
                        && path
                            .file_name()
                            .zip(log.file_name())
                            .is_some_and(|(file, log)| {
                                file.to_string_lossy()
                                    .strip_prefix(&format!("{}.", log.to_string_lossy()))
                                    .is_some_and(|suffix| suffix.parse::<usize>().is_ok())
                            }))
            })
    });
    Ok(snapshot)
}

fn collect_snapshot(
    base: &std::path::Path,
    path: &std::path::Path,
    matcher: &WatchMatcher,
    snapshot: &mut Snapshot,
) -> ProcwatchResult<()> {
    if watch_ignored(base, path, matcher) {
        return Ok(());
    }
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if metadata.is_file() {
        collect_snapshot_file(base, path, &metadata, matcher, snapshot)?;
        return Ok(());
    }
    if !metadata.is_dir() {
        return Ok(());
    }

    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if matches!(
            name.as_ref(),
            ".git" | ".procwatch" | "node_modules" | "target"
        ) {
            continue;
        }
        if entry.file_type()?.is_symlink() {
            continue;
        }
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        if watch_ignored(base, &path, matcher) {
            continue;
        }
        if metadata.is_dir() {
            collect_snapshot(base, &path, matcher, snapshot)?;
        } else if metadata.is_file() {
            collect_snapshot_file(base, &path, &metadata, matcher, snapshot)?;
        }
    }
    Ok(())
}

fn collect_snapshot_file(
    base: &std::path::Path,
    path: &std::path::Path,
    metadata: &std::fs::Metadata,
    matcher: &WatchMatcher,
    snapshot: &mut Snapshot,
) -> ProcwatchResult<()> {
    if !watch_included(base, path, matcher)
        || matcher
            .runtime_homes
            .iter()
            .any(|home| path.strip_prefix(home).is_ok_and(is_runtime_file))
    {
        return Ok(());
    }
    let relative = path.strip_prefix(base).unwrap_or(path).to_path_buf();
    snapshot.insert(relative, (metadata.modified()?, metadata.len()));
    Ok(())
}

fn watch_roots(app: &ResolvedAppSpec) -> Vec<PathBuf> {
    if app.watch.paths.is_empty() {
        return vec![app.cwd.clone()];
    }
    app.watch
        .paths
        .iter()
        .map(|path| {
            if path.is_absolute() {
                path.clone()
            } else {
                app.cwd.join(path)
            }
        })
        .collect()
}

fn watch_matcher(app: &ResolvedAppSpec, home: &Path) -> ProcwatchResult<WatchMatcher> {
    let mut ignore = GlobSetBuilder::new();
    for pattern in DEFAULT_WATCH_IGNORES
        .iter()
        .copied()
        .chain(app.watch.ignore.iter().map(String::as_str))
    {
        add_watch_glob(&mut ignore, pattern)?;
    }
    let ignore = ignore
        .build()
        .map_err(|error| ProcwatchError::Config(error.to_string()))?;

    let include = if app.watch.include.is_empty() {
        None
    } else {
        let mut include = GlobSetBuilder::new();
        for pattern in &app.watch.include {
            add_watch_glob(&mut include, pattern)?;
        }
        Some(
            include
                .build()
                .map_err(|error| ProcwatchError::Config(error.to_string()))?,
        )
    };

    // Config loading can canonicalize the app cwd while PROCWATCH_HOME still
    // contains an alias, such as a Windows short path or macOS /tmp.
    let mut runtime_homes = vec![home.to_path_buf()];
    if let Ok(canonical) = home.canonicalize() {
        if canonical != home {
            runtime_homes.push(canonical);
        }
    }
    Ok(WatchMatcher {
        include,
        ignore,
        runtime_homes,
    })
}

// A project may use its own directory as PROCWATCH_HOME. Ignore generated
// files under that home, keeping e.g. service/api.ts and cluster/index.js.
fn is_runtime_file(path: &Path) -> bool {
    static FILES: OnceLock<GlobSet> = OnceLock::new();
    let patterns = FILES.get_or_init(|| {
        let mut files = GlobSetBuilder::new();
        for pattern in [
            "state/state.sqlite3",
            "state/state.sqlite3-{wal,shm,journal}",
            "state/locks/*.lock",
            "logs/*/{out,err}.log",
            "daemon/daemon.{log,pid,lock}",
            "daemon/procwatch.sock",
            "daemon/{service.out,service.err,windows-service}.log",
            "cluster/*.addr",
            "cluster/*.addr.*.tmp",
            "service/{environment,metadata,procwatch-service}.json",
            "service/environment.*.tmp",
        ] {
            files.add(
                GlobBuilder::new(pattern)
                    .literal_separator(true)
                    .case_insensitive(cfg!(windows))
                    .build()
                    .expect("valid Procwatch runtime file pattern"),
            );
        }
        files.build().expect("valid Procwatch runtime file set")
    });
    if path.extension().is_some_and(|ext| {
        ext.to_str()
            .is_some_and(|value| value.parse::<usize>().is_ok())
    }) {
        let base = path.with_extension("");
        return base.extension().is_some_and(|ext| ext == "log") && patterns.is_match(base);
    }
    patterns.is_match(path)
}

fn add_watch_glob(builder: &mut GlobSetBuilder, pattern: &str) -> ProcwatchResult<()> {
    builder.add(Glob::new(pattern).map_err(|error| {
        ProcwatchError::Config(format!("invalid watch glob {pattern}: {error}"))
    })?);
    if !pattern.chars().any(|ch| matches!(ch, '*' | '?' | '[')) && !pattern.contains('/') {
        builder.add(Glob::new(&format!("**/{pattern}")).map_err(|error| {
            ProcwatchError::Config(format!("invalid watch glob {pattern}: {error}"))
        })?);
        builder.add(Glob::new(&format!("**/{pattern}/**")).map_err(|error| {
            ProcwatchError::Config(format!("invalid watch glob {pattern}: {error}"))
        })?);
    }
    Ok(())
}

fn watch_ignored(base: &std::path::Path, path: &std::path::Path, matcher: &WatchMatcher) -> bool {
    let relative = path.strip_prefix(base).unwrap_or(path);
    matcher.ignore.is_match(relative)
}

fn watch_included(base: &std::path::Path, path: &std::path::Path, matcher: &WatchMatcher) -> bool {
    let Some(include) = &matcher.include else {
        return true;
    };
    let relative = path.strip_prefix(base).unwrap_or(path);
    include.is_match(relative)
}

#[cfg(test)]
mod tests;
