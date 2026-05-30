# Service Support

The current service implementation generates a user-level startup definition that runs:

```text
procwatch daemon run <config>
```

Platform output:

- macOS: `~/Library/LaunchAgents/top.backrunner.procwatch.plist`
- Linux: `~/.config/systemd/user/procwatch.service`
- Windows: service metadata under `PROCWATCH_HOME/service`

Every install writes inspectable metadata to `PROCWATCH_HOME/service/metadata.json`. If platform registration fails after the service file is written, Procwatch removes the generated file and reports the rollback error.

On macOS the generated LaunchAgent writes stdout and stderr to `PROCWATCH_HOME/daemon/service.out.log` and `PROCWATCH_HOME/daemon/service.err.log`.

`procwatch service start` and `procwatch service stop` call `launchctl` on macOS, `systemctl --user` on Linux, and `sc.exe` on Windows. Windows installs an SCM service named `Procwatch` whose service entrypoint runs `procwatch daemon service-run <config>` and supervises a normal daemon child process.
