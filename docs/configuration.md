# Configuration

Procwatch supports:

- `ecosystem.config.js`
- `ecosystem.config.cjs`
- `ecosystem.config.mjs`
- `ecosystem.config.ts`
- `ecosystem.config.mts`
- `ecosystem.config.cts`
- `ecosystem.config.json`
- `ecosystem.config.toml`
- `ecosystem.config.yaml`
- `ecosystem.config.yml`

Core fields: `name`, `script`, `command`, `cwd`, `args`, `node_args`, `interpreter`, `interpreter_args`, `package_manager`, `package_script`, `env`, `env_<name>`, `exec_mode`, `instances`, `watch`, `restart`, `max_memory_restart`, `cron_restart`, and `log`.

Give each app a unique, nonempty name. The names `all`, `.` and `..` are reserved. Names cannot contain path separators or control characters.

Default log directories and cluster control files keep lowercase letters, digits, hyphens and underscores readable. Procwatch escapes other bytes to keep names such as `api.v2`, `api_v2` and `API_v2` distinct on case-insensitive disks. Existing process records retain their old log paths until restart. Use `procwatch status <name>` to see current paths.

Choose exactly one of `script`, `command` or `package_script` for each app. The working directory defaults to the config’s directory. Relative `cwd` values resolve from there, and relative scripts resolve from the app’s `cwd`. Validation checks that the working directory exists and that a supplied `script` points to a file.

Omitted `restart` settings default to `autorestart: true`. Omitted log retention defaults to five rotated files. `cron_restart` intervals must be positive and fit in a 64-bit millisecond duration.

`exec_mode: "cluster"` requires `script` and uses the bundled cluster shim. Cluster workers inherit app environment variables from the master process. Procwatch keeps those values out of the shim’s command line. In cluster mode, `instances` accepts a positive integer up to 65535 or `"max"`. Fork mode runs one process. Omit `instances` or set it to `1` for a fork app.

`env_<name>` overlays are selected with `--env <name>`, `PROCWATCH_ENV`, `PROMON_ENV`, or `NODE_ENV`. Overlay values are merged over `env` and converted from string-compatible scalar JSON values. Variable names must be nonempty and cannot contain `=`. Names and values cannot contain a NUL character.

Top-level `procwatch` config supports `home`, `node_path`, `daemon`, and `log_rotate`. `promon` is accepted as a compatibility alias for the same block. `home` maps to `PROCWATCH_HOME` / `PROMON_HOME`, and `node_path` maps to `PROCWATCH_NODE_PATH` / `PROMON_NODE_PATH` before runtime validation. Neither setting may contain a NUL character.

`watch` is active automatically in daemon/service and `start --wait` supervision. Detached standalone `start` requires a daemon or an explicit `watch` session for file monitoring. `watch` accepts either a boolean or an object. Object form supports `enabled`, `paths`, `include`, `ignore`, `debounce_ms`, and `reload`. `ignore_watch` is also accepted as a top-level PM2-style alias and is merged into `watch.ignore`. File changes wait for the debounce window to settle; cluster apps with `reload: true` reload workers without replacing their master. Symlinks are not traversed, and the app's explicit log paths and numbered rotations are excluded to prevent restart loops. When `PROCWATCH_HOME` overlaps the project, generated state, log and control files are excluded. Files such as `service/api.ts` and `cluster/index.js` remain watched.

`log.max_size_bytes` enables log rotation for stdout and stderr; `log.retain` controls how many rotated files are kept. Runtime rotation is active when Procwatch remains attached as supervisor, such as `daemon`, `watch`, or `start --wait`. Direct detached `start` still performs startup-time rotation. `log.merge: true` writes stderr to the stdout log path.

`procwatch.log_rotate` provides defaults for omitted app log fields. An explicit app `log.retain` always takes precedence, including `5` and `0`. Omitting retention everywhere keeps five rotated files; `retain: 0` disables rotation.

Runtime validation resolves explicit interpreters and package managers from the app `cwd`, walking parent directories for monorepo `node_modules/.bin` layouts before falling back to `PATH`. On Windows, local tools installed with both a Unix shell script and a Windows command shim use the `.cmd` shim. For `package_script` apps, Procwatch reads scripts from the app `cwd` package. If `package_manager` is omitted, Procwatch looks for `packageManager` in that package and then in ancestor `package.json` files. An explicit manager skips ancestor manifest lookup.

For TypeScript scripts in fork or cluster mode, configure a runner such as `"interpreter": "tsx"`, a loader such as `"node_args": ["--import", "tsx"]`, or native Node type stripping with `"node_args": ["--experimental-strip-types"]` for compatible syntax. During `validate` and `doctor`, Procwatch checks that loader flags in `node_args` or `interpreter_args` have a module argument. It checks local paths and package presence in the workspace, including hoisted dependencies. Procwatch does not install loaders or run the app during validation.

The bundled JavaScript and TypeScript config loader separates the exported config from console output produced during evaluation. If all TypeScript loader attempts fail, Procwatch reports the first error so that the original config diagnostic remains visible.
