# Procwatch CLI

Implemented commands:

- `procwatch init [output]`
- `procwatch validate [config]`
- `procwatch doctor [config]`
- `procwatch start [config|script]`
- `procwatch start --wait [config|script]`
- `procwatch stop <name|pid|all>`
- `procwatch restart [config|script|name|all]`
- `procwatch reload [config|script|name|all]`
- `procwatch scale <config|name|all> <instances>`
- `procwatch status [name|pid]`
- `procwatch prune`
- `procwatch logs [name|pid] [-n lines] [--follow]`
- `procwatch watch [config|script] [--interval-ms milliseconds]`
- `procwatch daemon start|stop|status|ping|list`
- `procwatch service install|start|stop|uninstall|status`
- `procwatch tui [config]`

`procwatch daemon start` launches `procwatch daemon run <config>`, keeps desired apps reconciled, and exposes local IPC. On Unix platforms IPC uses a Unix socket under `PROCWATCH_HOME/daemon`; on Windows it uses a named pipe derived from `PROCWATCH_HOME`.

When the daemon is reachable, normal management commands such as `start`, `stop`, `restart`, `reload`, `scale`, `status`, and `list` route through daemon IPC and update daemon desired state where applicable. If no daemon is reachable, they fall back to direct local process management.

`procwatch prune` removes stale process records whose PID is no longer alive. It does not change daemon desired state.

For cluster apps, `scale` and `reload` use the cluster shim control channel when the app is already running, so the cluster master process can stay alive while workers are resized or replaced. The control channel is loopback-only, pid-checked, and token-checked through the local control address file. Non-cluster apps still use the supervisor restart path.

`stop`, `status`, and `logs` accept either an app name or a process PID. `restart`, `reload`, and `scale` accept an ecosystem config or script path. Bare names without extensions select a saved desired app first, including when a directory has the same name; use `./directory` to explicitly select a directory. Nonexistent targets are resolved as desired app names or PIDs. `all` selects all desired apps for restart/reload/scale and all running apps for stop.

JSON, YAML, and TOML files are treated as configs regardless of their filename. An explicit missing config path is an error. Daemon errors return a nonzero exit status in both text and `--json` modes.

Each Procwatch home allows one daemon. Applications also have cross-process ownership locks: independent lifecycle commands serialize stop/start/reload/scale for the same name. Foreground and watch supervisors own their apps until exit, so competing local mutations report a conflict. Stop that session with Ctrl+C before transferring ownership. A failed foreground start preserves any existing process record. Daemon mutations and reconciliation are serialized, and `daemon stop` requests graceful shutdown while keeping desired apps available for the next start. A cluster operation that exceeds its response timeout returns an error instead of silently restarting the master.

`procwatch watch` honors `watch.paths`, `watch.include`, `watch.ignore`, `ignore_watch`, `watch.debounce_ms`, and `watch.reload`. If no app has watch enabled, the explicit `watch` command watches all resolved apps. With a running daemon, the command enables watch on those desired apps and returns; daemon polling uses its one-second reconciliation interval. Otherwise it stays in the foreground, uses `--interval-ms` (minimum 100 ms), supervises restart policies, and stops its apps on Ctrl+C.

`procwatch start --wait` supervises all resolved apps concurrently in the foreground, keeps them visible to `procwatch list` and `procwatch status`, and shuts them down cleanly on `Ctrl+C`.

`logs` reads backwards for the requested tail and follows open-file cursors, including rotation and truncation. Follow buffers incomplete lines/UTF-8 until a newline; lines over 64 KiB are emitted in fragments to bound memory. CPU metrics keep samples between daemon/TUI refreshes; the first standalone query waits for a sampling interval.

`procwatch tui [config]` opens an interactive terminal manager. It can list managed processes, tail logs, filter by app name with `/`, stop a selected process, and, when a config is loaded, start all apps or start/restart/reload/scale the selected app.

Use `--env <name>` to select `env_<name>` overlays from an ecosystem config.
