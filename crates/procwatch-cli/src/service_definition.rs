use super::service_environment;
#[cfg(unix)]
use super::service_runtime_dir;
#[cfg(windows)]
use super::WINDOWS_SERVICE_NAME;
use anyhow::Result;

pub(super) fn service_file_content(
    exe: &std::path::Path,
    config: &std::path::Path,
) -> Result<String> {
    let environment = service_environment::path()?;
    #[cfg(target_os = "macos")]
    {
        let runtime_dir = std::path::absolute(service_runtime_dir())?;
        let stdout_log = runtime_dir.join("service.out.log");
        let stderr_log = runtime_dir.join("service.err.log");
        Ok(format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>top.backrunner.procwatch</string>
  <key>ProgramArguments</key>
  <array>
    <string>{}</string>
    <string>--service-env</string>
    <string>{}</string>
    <string>daemon</string>
    <string>run</string>
    <string>{}</string>
  </array>
  <key>WorkingDirectory</key><string>{}</string>
  <key>StandardOutPath</key><string>{}</string>
  <key>StandardErrorPath</key><string>{}</string>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
</dict>
</plist>
"#,
            plist_escape(exe),
            plist_escape(&environment),
            plist_escape(config),
            plist_escape(&runtime_dir),
            plist_escape(&stdout_log),
            plist_escape(&stderr_log),
        ))
    }

    #[cfg(target_os = "linux")]
    {
        let runtime_dir = std::path::absolute(service_runtime_dir())?;
        Ok(format!(
            "[Unit]\nDescription=Procwatch process supervisor\n\n[Service]\nWorkingDirectory={}\nExecStart={} --service-env {} daemon run {}\nRestart=always\n\n[Install]\nWantedBy=default.target\n",
            systemd_quote(&runtime_dir).replace("$$", "$"),
            systemd_quote(exe),
            systemd_quote(&environment),
            systemd_quote(config)
        ))
    }

    #[cfg(windows)]
    {
        Ok(serde_json::to_string_pretty(&serde_json::json!({
            "backend": "windows-service",
            "service_name": WINDOWS_SERVICE_NAME,
            "exe": exe,
            "config": config,
            "command": [
                exe.display().to_string(),
                "--service-env",
                environment.display().to_string(),
                "daemon",
                "service-run",
                config.display().to_string()
            ]
        }))?)
    }
}

#[cfg(target_os = "macos")]
fn plist_escape(path: &std::path::Path) -> String {
    path.display()
        .to_string()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(target_os = "linux")]
fn systemd_quote(path: &std::path::Path) -> String {
    let value = path
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
        .replace('$', "$$")
        .replace('\n', "\\n")
        .replace('\r', "\\r");
    format!("\"{value}\"")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn service_starts_through_environment_bootstrap() {
        let content = service_file_content(
            std::path::Path::new("/test/bin/procwatch"),
            std::path::Path::new("/test/ecosystem.json"),
        )
        .unwrap();
        assert!(content.contains("--service-env"));
        assert!(content.contains("environment.json"));
        assert!(content.contains("ecosystem.json"));
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn escapes_systemd_specifiers_and_environment_expansion() {
        assert_eq!(
            systemd_quote(std::path::Path::new("/test/%name/$value")),
            "\"/test/%%name/$$value\""
        );
    }
}
