# Procwatch CLI

Run `procwatch --help` for a quick start or `procwatch <command> --help` for options and examples.

## Configure and start

| Command | Purpose |
| --- | --- |
| `procwatch init [output]` | Create a starter JSON file. Existing files are preserved. |
| `procwatch validate [config]` | Check the configuration, runtime and restart policy. |
| `procwatch doctor [config]` | Inspect runtime paths, writable directories, services and app diagnostics. |
| `procwatch start [target]` | Start a script or the apps in an ecosystem config. |
| `procwatch start --wait [target]` | Supervise apps in the foreground until Ctrl+C. |
| `procwatch watch [target] [--interval-ms milliseconds]` | Restart or reload apps when files change. |

With no target, Procwatch looks for an ecosystem config in the current directory. A directory argument searches that directory. JSON, YAML and TOML files are configs regardless of filename. Use an `ecosystem.config.*` filename for JavaScript and TypeScript configs to distinguish them from direct scripts. An explicitly missing path is an error.

Use `--env <name>` to select an `env_<name>` overlay when loading a config. Procwatch checks the whole batch before changing any processes. A later runtime error such as an ownership conflict can still leave earlier operations in effect. The error reports how many apps completed.

## Inspect and manage

| Command | Purpose |
| --- | --- |
| `procwatch list` or `procwatch ls` | Show status, mode, uptime, CPU, memory and restarts. |
| `procwatch status [name or PID]` | Inspect one or all processes, including commands and log paths. |
| `procwatch logs [name or PID] [-n lines] [-f]` | Tail logs, optionally following new output. |
| `procwatch stop <name or PID or all>` | Stop selected processes and remove their saved settings. |
| `procwatch restart [target]` | Stop and start selected apps. |
| `procwatch reload [target]` | Replace cluster workers or restart forked apps. |
| `procwatch scale <target> <instances>` | Set a positive cluster worker count. |
| `procwatch prune` | Remove stale process records while retaining daemon desired state. |

`restart`, `reload` and `scale` accept a name, PID, `all` or config. You can also pass a direct script to `restart` and `reload`. A numeric app name takes precedence over a matching PID. A bare name without an extension selects a saved app even when a directory has the same name. Use `./directory` to select the directory.

Detached starts store resolved settings alongside the process record, separately from apps the daemon restores. You can restart a detached app by name or PID until you stop or prune it. For processes started with older versions, pass a config or script path once to save these settings. Pass the path again to pick up edits or select a new environment.

```sh
procwatch start server.js
procwatch restart server
procwatch status server
procwatch logs server -n 0 --follow
```

`scale` requires all selected apps to use cluster mode. Use a cluster name when a config contains both modes. A running cluster uses its loopback control channel for scaling and reloading. It checks the master PID and token. Reload keeps the current worker count and waits for replacements before retiring old workers. Use `restart <config>` to apply a changed entrypoint, interpreter or environment. On a control timeout, check the current status before retrying.

The mode column shows the configured cluster worker target, which may differ from the number of ready workers during startup or replacement. JSON includes `exec_mode` and `instances` on new process records. The table shortens long names and omits trailing columns in narrow terminals. Redirected output is uncolored. Set `NO_COLOR=1` to disable status colors in a terminal. The first CPU query waits for a sampling interval.

`logs` defaults to 80 lines per stream. Use `-n 0 -f` for new lines only. Follow mode handles rotation and truncation. It buffers partial lines until a newline and emits fragments for lines over 64 KiB. The text prefix identifies the app, worker if known, and stream. Merged logs appear once in `out` with an empty `err` array in JSON.

## Scripting

Use `--json` before or after the command. Local `list` returns `processes` directly. Daemon replies include `version`, `request_id`, `ok`, `payload` and `error`, so read `payload.processes` for daemon lists. `status` returns `count` and `processes` in either mode. JSON can include resolved app environments. Keep this output private.

Command failures after argument parsing return a nonzero status and a JSON error when requested. Argument syntax errors use the standard help on stderr. `doctor` reports problems in `issues`. JSON log snapshots cannot be combined with `--follow`. The dashboard requires an interactive terminal.

## Daemon and service

- `procwatch daemon start [config]` runs the background supervisor. Use `daemon status`, `daemon ping`, `daemon list` and `daemon stop` to manage it.
- `procwatch service install [config]` saves a [startup service](service.md). Use `service start`, `service stop`, `service status` and `service uninstall` to manage the service.

Each Procwatch home permits one daemon. Local IPC uses a Unix socket under `PROCWATCH_HOME/daemon` or a Windows named pipe derived from the home. Management commands use the daemon when reachable. Otherwise they operate directly on local state. Use the same `PROCWATCH_HOME` for commands without a config when a config overrides the home.

`daemon stop` requests graceful shutdown of the daemon and its apps. Their settings remain available for the next daemon launch. `stop all` also stops detached apps in that home and clears the daemon's desired apps. A config supplied at daemon startup selects those apps again. Cross-process locks serialize competing operations. Foreground and standalone watch sessions own their apps until exit. Stop them with Ctrl+C before transferring ownership.

`watch` honors the [watch settings](configuration.md). If no app has watch enabled, the explicit command watches all selected apps. With a running daemon it enables monitoring and returns. The daemon polls once per second. Otherwise `watch` stays in the foreground, polls at the requested interval (minimum 100 ms) and stops its apps on Ctrl+C.

## Interactive dashboard

Run `procwatch tui [config]`. The details and logs follow the focused selection. Start with a config to enable app actions.

| Keys | Action |
| --- | --- |
| Tab or Shift+Tab | Switch between processes and configured apps |
| ↑ / ↓ or k / j | Select a row |
| /, Enter, Esc | Edit, apply or clear a filter |
| s or a | Start the selected app or all configured apps |
| x or Delete | Review the selected name and PID. Press y to stop or any other key to cancel. |
| r or l | Restart or reload the selected app |
| + or - | Adjust the selected cluster's worker count |
| R | Refresh immediately |
| q or Ctrl+C | Leave the dashboard |
