# Service Support

Procwatch generates a user service on macOS/Linux and an SCM service on Windows. Startup restores the environment saved during installation before loading configuration:

```text
procwatch --service-env <absolute-home>/service/environment.json daemon run <config>
```

Platform output:

- macOS: `~/Library/LaunchAgents/top.backrunner.procwatch.plist`
- Linux: `~/.config/systemd/user/procwatch.service`
- Windows: service metadata under `PROCWATCH_HOME/service`

Every install writes inspectable metadata to `PROCWATCH_HOME/service/metadata.json`. If platform registration fails after the service file is written, Procwatch removes the generated file and reports the rollback error.

On macOS the generated LaunchAgent writes stdout and stderr to `PROCWATCH_HOME/daemon/service.out.log` and `PROCWATCH_HOME/daemon/service.err.log`.

`procwatch service start` and `procwatch service stop` call `launchctl` on macOS, `systemctl --user` on Linux, and `sc.exe` on Windows. Windows installs an SCM service named `Procwatch` whose service entrypoint runs `procwatch daemon service-run <config>` and supervises a normal daemon child process.

Installation saves `PROCWATCH_HOME/service/environment.json` with an absolute home, PATH, resolved Node executable, npm wrapper loader/shim overrides, selected `--env`/`NODE_ENV`, and user runtime lookup directories. PATH entries and asset paths are resolved at installation time. The generated definition passes this file by absolute path, and the binary restores it before creating runtime threads or loading JavaScript configuration. On Unix, the snapshot is created with mode `0600`. Only the runtime variable allowlist is saved; configure application environment values in the ecosystem file.

Re-run `service install` after changing Node versions, npm installation locations, runtime assets, or the selected environment. Use the same `PROCWATCH_HOME` when managing that installation. Windows SCM still runs under its configured service account (LocalSystem for a new installation); saving lookup paths does not change that account or grant access to user files/network resources. The account must be able to read the saved environment, Node, config and runtime assets, and write the selected home. SCM stop requests graceful daemon shutdown, then forcibly stops the child tree if it does not exit within the bounded wait.

Release archive tests exercise environment restoration with an empty PATH, daemon lifecycle and watcher ownership. They do not register or start OS startup services; native service-manager activation under the intended account still needs platform testing.
