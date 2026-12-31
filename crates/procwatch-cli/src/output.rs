use super::*;
use std::io::IsTerminal;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub(super) fn mode(process: &ManagedProcess) -> String {
    match (process.exec_mode, process.instances) {
        (Some(ExecMode::Cluster), Some(workers)) => format!("cluster x{workers}"),
        (Some(ExecMode::Cluster), None) => "cluster".into(),
        (Some(ExecMode::Fork), _) => "fork".into(),
        _ => "-".into(),
    }
}

pub(super) fn print_process_status(process: &ManagedProcess) {
    println!("Name: {}", process.name);
    println!("PID: {}", process.pid);
    println!("Status: {}", process_status_label(&process.status));
    println!("Mode: {}", mode(process));
    println!("Restarts: {}", process.restart_count);
    println!("CWD: {}", process.cwd.display());
    println!("Started: {}", process.started_at);
    println!("Command: {}", process.command.display_command());
    println!("Stdout: {}", process.out_log.display());
    println!("Stderr: {}", process.err_log.display());
    if let Some(worker) = &process.worker_id {
        println!("Worker: {worker}");
    }
    if let Some(uptime_ms) = process.uptime_ms {
        println!("Uptime: {}", uptime(uptime_ms));
    }
    if let Some(memory_bytes) = process.memory_bytes {
        println!("Memory: {}", memory(memory_bytes));
    }
    if let Some(cpu_percent) = process.cpu_percent {
        println!("CPU: {:.1}%", cpu_percent);
    }
    if let Some(code) = process.last_exit_code {
        println!("Last exit code: {code}");
    }
    if let Some(signal) = process.last_exit_signal {
        println!("Last exit signal: {signal}");
    }
    if let Some(last_exit_at) = process.last_exit_at {
        println!("Last exit at: {last_exit_at}");
    }
}

pub(super) fn memory(bytes: u64) -> String {
    let mut n = bytes as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB"] {
        if n < 1024.0 || unit == "TiB" {
            return if unit == "B" {
                format!("{bytes} B")
            } else {
                format!("{n:.1} {unit}")
            };
        }
        n /= 1024.0;
    }
    unreachable!()
}

pub(super) fn uptime(ms: u64) -> String {
    let sec = ms / 1000;
    match sec {
        0..60 => format!("{sec}s"),
        60..3600 => format!("{}m {:02}s", sec / 60, sec % 60),
        3600..86400 => format!("{}h {:02}m", sec / 3600, sec / 60 % 60),
        _ => format!("{}d {:02}h", sec / 86400, sec / 3600 % 24),
    }
}

pub(super) fn print_payload(payload: serde_json::Value, json: bool) -> Result<()> {
    if json {
        return print_json(payload);
    }
    if payload.get("processes").is_some() {
        print_list(&processes_from_payload(payload)?);
        return Ok(());
    }
    if payload["pong"] == true {
        println!("Daemon is ready");
        return Ok(());
    }
    // Render only the fields used by the command. IPC records include app environments.
    for (key, label) in [
        ("started", "Started"),
        ("stopped", "Stopped"),
        ("restarted", "Restarted"),
        ("reloaded", "Reloaded"),
        ("scaled", "Scaled"),
        ("removed", "Pruned"),
    ] {
        let Some(items) = payload.get(key) else {
            continue;
        };
        if items.is_null() {
            println!("No matching managed process. Run `procwatch list` to see names and PIDs.");
            return Ok(());
        }
        let processes = items
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_else(|| std::slice::from_ref(items));
        if processes.is_empty() {
            println!(
                "{}",
                if key == "removed" {
                    "No stale managed processes"
                } else {
                    "No managed processes"
                }
            );
        }
        for item in processes {
            let name = item["name"].as_str().context("missing process name")?;
            let pid = item["pid"].as_u64().context("missing process PID")?;
            if let ("scaled", Some(count)) = (key, payload["instances"].as_u64()) {
                println!("Scaled {name} to {count} worker(s), supervisor pid={pid}");
            } else {
                println!("{label} {name} pid={pid}");
            }
        }
        return Ok(());
    }
    anyhow::bail!("unexpected daemon response")
}

pub(super) fn print_list(processes: &[ManagedProcess]) {
    if processes.is_empty() {
        println!("No managed processes. Run `procwatch start <script|config>` to start one.");
        return;
    }
    let tty = io::stdout().is_terminal();
    let width = tty
        .then(crossterm::terminal::size)
        .and_then(Result::ok)
        .map(|(width, _)| usize::from(width));
    let color = tty
        && std::env::var_os("NO_COLOR").is_none()
        && std::env::var("TERM").as_deref() != Ok("dumb");
    println!("{}", process_table(processes, width, color));
}

fn process_table(processes: &[ManagedProcess], width: Option<usize>, color: bool) -> String {
    let mut rows = vec![[
        "Name", "PID", "Status", "Mode", "Uptime", "CPU", "Memory", "Restarts",
    ]
    .map(String::from)];
    rows.extend(processes.iter().map(|p| {
        [
            p.name.clone(),
            p.pid.to_string(),
            process_status_label(&p.status),
            mode(p),
            p.uptime_ms.map(uptime).unwrap_or_else(|| "-".into()),
            p.cpu_percent
                .map(|cpu| format!("{cpu:.1}%"))
                .unwrap_or_else(|| "-".into()),
            p.memory_bytes.map(memory).unwrap_or_else(|| "-".into()),
            p.restart_count.to_string(),
        ]
    }));
    let mut widths = [0usize; 8];
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.width());
        }
    }
    let mut columns = widths.len();
    if let Some(available) = width {
        let min_name = widths[0].min(12);
        while columns > 3
            && min_name + widths[1..columns].iter().sum::<usize>() + 2 * (columns - 1) > available
        {
            columns -= 1;
        }
        let other = widths[1..columns].iter().sum::<usize>() + 2 * (columns - 1);
        widths[0] = widths[0].min(available.saturating_sub(other).max(1));
    }
    let mut lines = Vec::new();
    for (index, row) in rows.into_iter().enumerate() {
        let mut cells = Vec::new();
        for (column, mut cell) in row.into_iter().take(columns).enumerate() {
            let width = widths[column];
            if column == 0 && cell.width() > width {
                let mut used = 0;
                cell = cell
                    .chars()
                    .take_while(|ch| {
                        used += ch.width().unwrap_or(0);
                        used < width
                    })
                    .collect();
                cell.push('…');
            }
            let padding = " ".repeat(width.saturating_sub(cell.width()));
            if color && index > 0 && column == 2 {
                let code = match cell.as_str() {
                    "running" => 32,
                    "stopped" => 90,
                    _ => 33,
                };
                cell = format!("\x1b[{code}m{cell}\x1b[0m");
            }
            cells.push(if matches!(column, 0 | 2 | 3) {
                cell + &padding
            } else {
                padding + &cell
            });
        }
        let line = cells.join("  ");
        lines.push(if color && index == 0 {
            format!("\x1b[1m{}\x1b[0m", line.trim_end())
        } else {
            line.trim_end().to_string()
        });
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn table_handles_narrow_terminals_and_wide_names() {
        let mut app = ManagedProcess {
            name: "测试应用".repeat(6),
            pid: 12345,
            memory_bytes: Some(1 << 25),
            uptime_ms: Some(3605000),
            ..Default::default()
        };
        app.command.env.insert("TOKEN".into(), "private".into());
        let apps = [app];
        let narrow = process_table(&apps, Some(32), false);
        assert!(narrow.lines().all(|line| line.width() <= 32));
        assert!(narrow.contains("…") && narrow.contains("12345") && narrow.contains("unknown"));
        let full = process_table(&apps, None, false);
        assert!(
            full.contains(&apps[0].name) && full.contains("32.0 MiB") && full.contains("1h 00m")
        );
        assert!(!full.contains("private") && !full.contains('\x1b'));
    }
}
