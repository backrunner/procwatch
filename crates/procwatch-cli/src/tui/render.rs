use super::*;
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    widgets::{Block, Borders, Cell, Paragraph, Row, Table, TableState},
    Frame,
};
fn exec_mode_label(mode: ExecMode) -> &'static str {
    match mode {
        ExecMode::Fork => "fork",
        ExecMode::Cluster => "cluster",
    }
}

fn instances_label(instances: &Instances) -> String {
    match instances {
        Instances::Count(value) => value.to_string(),
        Instances::Max(value) => value.clone(),
    }
}

fn bold(color: Color) -> Style {
    Style::default().fg(color).add_modifier(Modifier::BOLD)
}

pub(super) fn draw(frame: &mut Frame<'_>, model: &TuiModel) {
    let area = frame.area();
    if area.width < 40 || area.height < 12 {
        frame.render_widget(Paragraph::new("Enlarge terminal to 40x12 or press q"), area);
        return;
    }
    let [title, body, feedback, keys] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
        Constraint::Length(2),
    ])
    .areas(area);
    let header = if model.filter_editing || !model.filter.is_empty() {
        format!(
            " Procwatch   / {}{}    {} matches",
            model.filter,
            if model.filter_editing { "_" } else { "" },
            filtered_process_indices(model).len()
        )
    } else {
        format!(
            " Procwatch   {} processes   {} configured",
            model.processes.len(),
            model.config_apps.len()
        )
    };
    frame.render_widget(Paragraph::new(header).style(bold(Color::Cyan)), title);

    let wide = area.width >= 76;
    let [left, right] = if wide {
        Layout::horizontal([Constraint::Percentage(54), Constraint::Fill(1)]).areas(body)
    } else {
        Layout::vertical([Constraint::Percentage(55), Constraint::Fill(1)]).areas(body)
    };
    if !model.config_apps.is_empty() && left.height >= 10 {
        let [top, bottom] =
            Layout::vertical([Constraint::Percentage(55), Constraint::Fill(1)]).areas(left);
        process_table(frame, top, model);
        config_table(frame, bottom, model);
    } else if model.focus == TuiFocus::ConfigApps {
        config_table(frame, left, model);
    } else {
        process_table(frame, left, model);
    }
    details(frame, right, model);

    let (message, hints) = if let Some((name, pid)) = &model.confirm_stop {
        (
            format!(" Stop PID {pid} ({name})?"),
            " y confirm   any other key cancel",
        )
    } else if model.filter_editing {
        (" Filter by app name".into(), " Enter apply   Esc clear")
    } else {
        let hints = if model.config_apps.is_empty() {
            " ↑↓ select   / filter   R refresh\n x stop   q quit"
        } else if area.width >= 62 {
            " ↑↓ select   Tab switch   / filter   R refresh   q quit\n s start   a start all   x stop   r restart   l reload   ± scale"
        } else {
            " ↑↓ move  Tab switch  / filter  q quit\n s start  x stop  r restart  l reload"
        };
        (format!(" {}", model.message), hints)
    };
    frame.render_widget(Paragraph::new(message).style(bold(Color::Yellow)), feedback);
    frame.render_widget(Paragraph::new(hints), keys);
}

fn block(title: &'static str, active: bool) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .title(title)
        .border_style(Style::default().fg(if active { Color::Cyan } else { Color::DarkGray }))
}

fn process_table(frame: &mut Frame<'_>, area: Rect, model: &TuiModel) {
    let indices = filtered_process_indices(model);
    let active = model.focus == TuiFocus::Processes;
    let border = block(" Processes ", active);
    if indices.is_empty() {
        let hint = if model.filter.is_empty() {
            "No managed processes"
        } else {
            "No matching processes"
        };
        frame.render_widget(Paragraph::new(hint).block(border), area);
        return;
    }
    let rows = indices.iter().map(|&i| {
        let p = &model.processes[i];
        let color = match p.status {
            ProcessStatus::Running => Color::Green,
            ProcessStatus::Stopped => Color::DarkGray,
            ProcessStatus::Unknown => Color::Yellow,
        };
        Row::new([
            Cell::from(p.name.as_str()),
            Cell::from(p.pid.to_string()),
            Cell::from(process_status_label(&p.status)).style(Style::default().fg(color)),
            Cell::from(p.restart_count.to_string()),
        ])
    });
    let table = Table::new(
        rows,
        [
            Constraint::Fill(1),
            Constraint::Length(8),
            Constraint::Length(8),
            Constraint::Length(4),
        ],
    )
    .header(Row::new(["Name", "PID", "Status", "↻"]).style(bold(Color::Cyan)))
    .block(border)
    .row_highlight_style(Style::default().bg(Color::DarkGray));
    let selected = selected_tui_process(model).and_then(|p| {
        indices
            .iter()
            .position(|&i| model.processes[i].name == p.name)
    });
    frame.render_stateful_widget(
        table,
        area,
        &mut TableState::default().with_selected(selected),
    );
}

fn config_table(frame: &mut Frame<'_>, area: Rect, model: &TuiModel) {
    let indices = filtered_config_app_indices(model);
    let active = model.focus == TuiFocus::ConfigApps;
    let border = block(" Config apps ", active);
    if indices.is_empty() {
        frame.render_widget(Paragraph::new("No matching apps").block(border), area);
        return;
    }
    let rows = indices.iter().map(|&i| {
        let app = &model.config_apps[i];
        Row::new([
            Cell::from(app.name.as_str()),
            Cell::from(exec_mode_label(app.exec_mode)),
            Cell::from(instances_label(&app.instances)),
        ])
    });
    let table = Table::new(
        rows,
        [
            Constraint::Fill(1),
            Constraint::Length(8),
            Constraint::Length(9),
        ],
    )
    .header(Row::new(["Name", "Mode", "Instances"]).style(bold(Color::Cyan)))
    .block(border)
    .row_highlight_style(Style::default().bg(Color::DarkGray));
    let selected =
        selected_tui_app_index(model).and_then(|i| indices.iter().position(|&index| index == i));
    frame.render_stateful_widget(
        table,
        area,
        &mut TableState::default().with_selected(selected),
    );
}

fn details(frame: &mut Frame<'_>, area: Rect, model: &TuiModel) {
    let mut text = Vec::new();
    if let Some(p) = selected_tui_process(model) {
        text.push(format!("{}  ·  PID {}", p.name, p.pid));
        text.push(format!(
            "{}  ·  {} restarts",
            process_status_label(&p.status),
            p.restart_count
        ));
        if let Some(ms) = p.uptime_ms {
            text.push(format!("{}  ·  up {}", output::mode(p), output::uptime(ms)));
        }
        if let Some(memory) = p.memory_bytes {
            let cpu = p
                .cpu_percent
                .map(|v| format!("   CPU {v:.1}%"))
                .unwrap_or_default();
            text.push(format!("{}{}", output::memory(memory), cpu));
        }
        if let Some(code) = p.last_exit_code {
            text.push(format!("Last exit code {code}"));
        }
        if let Some(signal) = p.last_exit_signal {
            text.push(format!("Last exit signal {signal}"));
        }
        text.push(p.cwd.display().to_string());
        text.push(String::new());
        let visible = (area.height as usize).saturating_sub(2 + text.len());
        text.extend_from_slice(&model.logs[model.logs.len().saturating_sub(visible)..]);
    } else if let Some(app) = selected_tui_app(model) {
        text.push(app.name.clone());
        text.push("Stopped · s start".into());
        text.push(app.cwd.display().to_string());
    } else {
        text.push("No selection".into());
    }
    frame.render_widget(
        Paragraph::new(text.join("\n")).block(block(" Details / Logs ", false)),
        area,
    );
}
