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

`env_<name>` overlays are selected with `--env <name>`, `PROCWATCH_ENV`, `PROMON_ENV`, or `NODE_ENV`. Overlay values are merged over `env` and converted from string-compatible scalar JSON values.

Top-level `procwatch` config supports `home`, `node_path`, `daemon`, and `log_rotate`. `promon` is accepted as a compatibility alias for the same block. `home` maps to `PROCWATCH_HOME` / `PROMON_HOME`, and `node_path` maps to `PROCWATCH_NODE_PATH` / `PROMON_NODE_PATH` before runtime validation.

`watch` accepts either a boolean or an object. Object form supports `enabled`, `paths`, `include`, `ignore`, `debounce_ms`, and `reload`. `ignore_watch` is also accepted as a top-level PM2-style alias and is merged into `watch.ignore`.

`log.max_size_bytes` enables log rotation for stdout and stderr; `log.retain` controls how many rotated files are kept. Runtime rotation is active when Procwatch remains attached as supervisor, such as `daemon`, `watch`, or `start --wait`. Direct detached `start` still performs startup-time rotation. `log.merge: true` writes stderr to the stdout log path.

`procwatch.log_rotate` provides default log rotation values inherited by apps that do not override `log`.

Runtime validation resolves explicit interpreters and package managers from the app `cwd`, walking parent directories for monorepo `node_modules/.bin` layouts before falling back to `PATH`. Node loader references in `node_args` or `interpreter_args`, such as `--import tsx`, `--loader ts-node/esm`, or `--require ts-node/register`, are checked against the app workspace during `validate` and `doctor`.
