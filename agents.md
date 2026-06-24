# Agent Instructions

## Project Goal

Procwatch is a Rust-first process manager for JavaScript and TypeScript Node.js applications. It should feel familiar to PM2 users without trying to be fully command-compatible in the first release. The core supervisor, daemon, service integration, state, logging, and TUI belong in Rust; small Node-side packages are only runtime glue for ecosystem config loading, TypeScript support, npm distribution, and cluster workers.

Primary user workflows:

- Install quickly on macOS, Linux, and Windows through release binaries or the npm wrapper.
- Define apps in ecosystem-style config files.
- Start, stop, restart, reload, scale, inspect, and tail logs for Node.js apps.
- Run foreground supervision, a user/session daemon, or a startup service.
- Support JavaScript, TypeScript loader-based apps, prebuilt TypeScript output, package-manager scripts, monorepos, fork mode, cluster mode, watch mode, restart policy, and log rotation.

## Architecture Boundaries

- `crates/procwatch-cli`: CLI parsing, output rendering, TUI entrypoint, daemon command dispatch.
- `crates/procwatch-core`: shared domain types and stable contracts. Keep OS APIs out.
- `crates/procwatch-config`: config detection, loading, normalization, overlays, and validation.
- `crates/procwatch-node-support`: Node-specific runtime resolution and config-loader invocation.
- `crates/procwatch-process`: process spawning, supervision, lifecycle operations, desired state helpers, and SQLite state use.
- `crates/procwatch-platform`: platform paths, process metrics, process lookup, and OS abstractions.
- `crates/procwatch-logging`: log writing, tailing, follow mode, and rotation.
- `packages/node-support`: bundled JavaScript built from TypeScript for config loading and package metadata.
- `packages/cluster-shim`: Node cluster runtime glue and control protocol.
- `packages/procwatch`: npm binary wrapper and release binary resolver. Do not put core product logic here.

## Development Standards

- Keep changes close to the current module boundaries; do not introduce broad refactors to deliver a narrow feature.
- Prefer typed Rust domain errors inside libraries and user-focused `anyhow` context at CLI boundaries.
- Preserve cross-platform behavior. Any path, process, signal, service, or metric behavior should live behind `procwatch-platform` or a clearly platform-scoped module.
- Treat JavaScript and TypeScript support as first-batch product requirements, not optional follow-up work.
- Do not auto-install user project dependencies. `doctor` and `validate` should explain missing Node.js, package managers, scripts, loaders, and entrypoints.
- Keep runtime state, service metadata, log files, and generated release assets deterministic and inspectable.
- Keep Rust source files cohesive. If a file is growing beyond roughly 300-400 lines, prefer extracting command groups, parsers, renderers, or platform modules instead of adding generic utilities.
- Keep Node support packages small and internal. They are runtime assets, not a public SDK.

## Documentation Standards

- Update `README.md` when installation, first-run, or common start/stop behavior changes.
- Update `docs/cli.md` when CLI command syntax or command routing changes.
- Update `docs/configuration.md` when ecosystem fields, defaults, or validation behavior changes.
- Update `docs/service.md` when service paths, install behavior, or platform support changes.
- Update `docs/release-channels.md` when artifact names, checksum behavior, npm tags, or release channels change.

## Verification

Use focused checks for the changed area, and broaden when touching shared lifecycle behavior.

Common checks:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm --prefix packages/node-support run build
npm --prefix packages/procwatch test
scripts/smoke.sh
```

For local development, `packages/procwatch/bin/procwatch.js` should run the workspace `target/debug/procwatch` when present and inject the Node support loader and cluster shim paths. Prefer linking this wrapper for a global development `procwatch` command instead of linking the raw Rust binary.

## Commit Messages

All future commits must use the format `xxx(comp): desc`.

Examples:

- `feat(cli): add daemon health check`
- `fix(ci): stabilize smoke cleanup`
- `docs(agents): add commit message convention`
