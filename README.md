# Procwatch

Procwatch is a Rust-first Node.js process manager for JavaScript and TypeScript projects. It provides PM2-like local and server workflows while keeping the supervisor, daemon, service integration, state, logging, and terminal UI in Rust.

## Quick Install

Use Node.js 24 or newer. For the changes on `main`, [build from source](#build-from-source). The [0.1.0-beta.1 prerelease](https://github.com/backrunner/procwatch/releases/tag/v0.1.0-beta.1) has binaries for macOS Apple Silicon, Linux x64 and Windows x64. Check the assets on your chosen release before installing.

Run the beta through npm or use a platform installer.

```sh
npx procwatch@0.1.0-beta.1 --version
```

### macOS and Linux

```sh
# macOS Apple Silicon
curl -fsSL https://raw.githubusercontent.com/backrunner/procwatch/main/scripts/install-macos.sh | PROCWATCH_VERSION=0.1.0-beta.1 sh

# Linux x64
curl -fsSL https://raw.githubusercontent.com/backrunner/procwatch/main/scripts/install-linux.sh | PROCWATCH_VERSION=0.1.0-beta.1 sh
```

### Windows PowerShell

```powershell
$env:PROCWATCH_VERSION = "0.1.0-beta.1"
irm https://raw.githubusercontent.com/backrunner/procwatch/main/scripts/install-windows.ps1 | iex
```

The installers verify the release checksum and install Procwatch and its runtime assets in user-level directories. Without a version they look for the latest stable release. The [release workflow](docs/release-channels.md) targets Windows x64, macOS x64/ARM64 and Linux x64/ARM64 with glibc 2.35 or newer.

### Homebrew

```sh
brew tap backrunner/tap
brew install backrunner/tap/procwatch
```

## Build From Source

Requirements:

- Rust stable toolchain.
- Node.js 24 or newer for bundled Node support assets.
- npm for building `packages/node-support`.

```sh
npm --prefix packages/node-support ci
npm --prefix packages/node-support run build
cargo build -p procwatch-cli
target/debug/procwatch --version
```

For local development, prefer the npm wrapper because it injects the bundled config loader and cluster shim paths:

```sh
chmod +x packages/procwatch/bin/procwatch.js
ln -sf "$(pwd)/packages/procwatch/bin/procwatch.js" "$HOME/.local/bin/procwatch"
procwatch --version
```

When this repository has a local `target/debug/procwatch`, `packages/procwatch/bin/procwatch.js` runs that development binary before falling back to downloaded release binaries.

Setting `PROCWATCH_RELEASE_VERSION` forces the wrapper to use the corresponding release binary, including when a development build exists.

## Configuration

Create a starter ecosystem file. The command preserves existing files.

```sh
procwatch init
```

Procwatch supports JavaScript, TypeScript, JSON, TOML, and YAML ecosystem files:

- `ecosystem.config.js`, `.cjs`, `.mjs`
- `ecosystem.config.ts`, `.cts`, `.mts`
- `ecosystem.config.json`, `.toml`, `.yaml`, `.yml`

Minimal example:

```json
{
  "apps": [
    {
      "name": "api",
      "script": "server.js",
      "cwd": ".",
      "env": {
        "NODE_ENV": "development"
      },
      "env_production": {
        "NODE_ENV": "production"
      },
      "restart": {
        "autorestart": true,
        "max_restarts": 10
      },
      "log": {
        "max_size_bytes": 10485760,
        "retain": 5
      }
    }
  ]
}
```

Validate or diagnose before starting:

```sh
procwatch validate ecosystem.config.json
procwatch doctor ecosystem.config.json
procwatch --env production validate ecosystem.config.json
```

See [`docs/configuration.md`](docs/configuration.md) for supported fields, TypeScript loader behavior, package-manager scripts, watch options, restart policy, and log rotation.

## Common Workflows

Start apps from a config or a direct script:

```sh
procwatch start ecosystem.config.json
procwatch start examples/basic/server.js
procwatch restart server
procwatch stop server
```

Run in the foreground and stop cleanly with `Ctrl+C`. This session owns its apps; competing local lifecycle commands report a conflict until the session exits:

```sh
procwatch start --wait ecosystem.config.json
```

Inspect running apps:

```sh
procwatch list             # or procwatch ls
procwatch status api
procwatch logs api -n 100
procwatch logs api --follow
procwatch tui ecosystem.config.json
```

Use `--json` for scripting. JSON process records may contain app environment variables. In the dashboard, use Tab to switch lists, `/` to filter, `x` then `y` to stop a selected process, and `q` to quit.

Detached apps support restart and reload by name or PID until stopped or pruned. Pass the config path to apply changes. Scaling requires a cluster app and a positive worker count.

```sh
procwatch stop api
procwatch stop all
procwatch restart ecosystem.config.json
procwatch reload api
procwatch scale examples/cluster/ecosystem.config.json 4
procwatch prune
```

Watch local files and restart or reload on change:

```sh
procwatch watch ecosystem.config.json --interval-ms 500
```

Apps with `watch` enabled are monitored automatically by a daemon/service or `start --wait`. If a daemon is already running, `watch` enables monitoring there and returns; otherwise it runs a foreground session and stops its apps on Ctrl+C.

## Daemon And Services

Run Procwatch as a user/session daemon:

```sh
procwatch daemon start ecosystem.config.json
procwatch daemon status
procwatch daemon list
procwatch daemon stop
```

When the daemon is reachable, management commands route through local IPC and update desired state. Without a daemon, commands fall back to direct local process management.

Install the daemon as a startup service:

```sh
procwatch service install ecosystem.config.json
procwatch service status
procwatch service start
procwatch service stop
procwatch service uninstall
```

Service backends:

- macOS: user LaunchAgent at `~/Library/LaunchAgents/top.backrunner.procwatch.plist`.
- Linux: user systemd service at `~/.config/systemd/user/procwatch.service`.
- Windows: Windows SCM service named `Procwatch`.

Service installation saves Node/PATH, npm runtime asset locations, selected environment, and the absolute Procwatch home for startup. Reinstall the service after moving or upgrading that runtime installation. See [`docs/service.md`](docs/service.md) for account requirements and verification limits.

See [`docs/service.md`](docs/service.md) for platform details and generated metadata paths.

## Implemented Surface

- JavaScript and TypeScript ecosystem config loading.
- `env_<name>` overlays, top-level runtime settings, and Procwatch/Promon environment aliases.
- Fork mode start, stop, restart, reload, list, and status.
- Foreground and daemon supervision with restart backoff, memory threshold, interval, and cron restart.
- Cluster worker scaling and rolling reload through the bundled Node cluster shim.
- Log capture, tailing, follow mode, and size-based rotation.
- Polling watch mode.
- macOS launchd, Linux systemd user service, and Windows SCM service registration.
- Interactive terminal dashboard with process metrics, filters, logs and app controls.
- SQLite-backed state persistence.
- GitHub Release and npm wrapper channel support.
- Stale process pruning.

## Development Checks

Pushes and pull requests use the same five-target build workflow as tagged releases. Each target runs Rust checks, Node tests, a release build, archive lifecycle tests, and a packed npm download/checksum test. CI artifacts are available without creating a release. Tags must match the Rust and Node package versions before publishing.

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm --prefix packages/node-support run build
npm --prefix packages/procwatch test
node scripts/test-cli.mjs
scripts/smoke.sh
```

More detailed CLI, release, and service documentation lives in [`docs/cli.md`](docs/cli.md), [`docs/release-channels.md`](docs/release-channels.md), and [`docs/service.md`](docs/service.md).
