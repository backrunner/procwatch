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
- `procwatch watch [config|script]`
- `procwatch daemon start|stop|status|ping|list`
- `procwatch service install|start|stop|uninstall|status`
- `procwatch tui [config]`

`procwatch daemon start` launches `procwatch daemon run <config>`, keeps desired apps reconciled, and exposes local IPC. On Unix platforms IPC uses a Unix socket under `PROCWATCH_HOME/daemon`; on Windows it uses a named pipe derived from `PROCWATCH_HOME`.

When the daemon is reachable, normal management commands such as `start`, `stop`, `restart`, `reload`, `scale`, `status`, and `list` route through daemon IPC and update daemon desired state where applicable. If no daemon is reachable, they fall back to direct local process management.

`procwatch prune` removes stale process records whose PID is no longer alive. It does not change daemon desired state.

For cluster apps, `scale` and `reload` use the cluster shim control channel when the app is already running, so the cluster master process can stay alive while workers are resized or replaced. The control channel is loopback-only, pid-checked, and token-checked through the local control address file. Non-cluster apps still use the supervisor restart path.

`stop`, `status`, and `logs` accept either an app name or a process PID. `restart`, `reload`, and `scale` accept an ecosystem config or script path; if the target is not an existing path, Procwatch treats it as a desired app name saved by the daemon, or maps a PID to the matching desired app when possible. `all` selects all desired apps for restart/reload/scale and all running apps for stop.

`procwatch watch` honors `watch.paths`, `watch.include`, `watch.ignore`, `ignore_watch`, `watch.debounce_ms`, and `watch.reload`. If no app has watch enabled, the explicit `watch` command watches all resolved apps.

`procwatch start --wait` supervises all resolved apps concurrently in the foreground, keeps them visible to `procwatch list` and `procwatch status`, and shuts them down cleanly on `Ctrl+C`.

`procwatch tui [config]` opens an interactive terminal manager. It can list managed processes, tail logs, filter by app name with `/`, stop a selected process, and, when a config is loaded, start all apps or start/restart/reload/scale the selected app.

Use `--env <name>` to select `env_<name>` overlays from an ecosystem config.
