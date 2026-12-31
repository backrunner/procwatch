use super::*;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::io::IsTerminal;

mod actions;
mod render;

use actions::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TuiFocus {
    Processes,
    ConfigApps,
}

struct TuiModel {
    processes: Vec<ManagedProcess>,
    config_apps: Vec<ResolvedAppSpec>,
    focus: TuiFocus,
    selected_process: usize,
    selected_config_app: usize,
    filter: String,
    filter_editing: bool,
    confirm_stop: Option<(String, u32)>,
    logs: Vec<String>,
    message: String,
}

async fn load_tui_config_apps(config: Option<PathBuf>) -> Result<(Vec<ResolvedAppSpec>, String)> {
    if let Some(config) = config {
        return Ok((
            resolve_apps(Some(config)).await?,
            "config loaded".to_string(),
        ));
    }

    match resolve_config(None) {
        Ok(config) => Ok((
            load_config_apps(&config).await?,
            format!("config loaded from {}", config.display()),
        )),
        Err(_) => Ok((
            Vec::new(),
            "no config loaded; pass procwatch tui <config> for start/restart/reload actions"
                .to_string(),
        )),
    }
}

fn clamp_tui_selection(model: &mut TuiModel) {
    let process_len = filtered_process_indices(model).len();
    if model.selected_process >= process_len {
        model.selected_process = process_len.saturating_sub(1);
    }
    let config_len = filtered_config_app_indices(model).len();
    if model.selected_config_app >= config_len {
        model.selected_config_app = config_len.saturating_sub(1);
    }
}

fn move_tui_selection(model: &mut TuiModel, delta: isize) {
    let len = match model.focus {
        TuiFocus::Processes => filtered_process_indices(model).len(),
        TuiFocus::ConfigApps => filtered_config_app_indices(model).len(),
    };
    if len == 0 {
        return;
    }
    let current = match model.focus {
        TuiFocus::Processes => model.selected_process,
        TuiFocus::ConfigApps => model.selected_config_app,
    };
    let next = (current as isize + delta).clamp(0, len as isize - 1) as usize;
    match model.focus {
        TuiFocus::Processes => model.selected_process = next,
        TuiFocus::ConfigApps => model.selected_config_app = next,
    }
}

fn selected_tui_app(model: &TuiModel) -> Option<&ResolvedAppSpec> {
    selected_tui_app_index(model).and_then(|index| model.config_apps.get(index))
}

fn selected_tui_app_index(model: &TuiModel) -> Option<usize> {
    match model.focus {
        TuiFocus::ConfigApps => filtered_config_app_indices(model)
            .get(model.selected_config_app)
            .copied(),
        TuiFocus::Processes => {
            let process = selected_tui_process(model)?;
            model
                .config_apps
                .iter()
                .position(|app| app.name == process.name)
        }
    }
}

fn selected_tui_process(model: &TuiModel) -> Option<&ManagedProcess> {
    if model.focus == TuiFocus::ConfigApps {
        let index = *filtered_config_app_indices(model).get(model.selected_config_app)?;
        let name = &model.config_apps.get(index)?.name;
        return model.processes.iter().find(|process| &process.name == name);
    }
    filtered_process_indices(model)
        .get(model.selected_process)
        .and_then(|index| model.processes.get(*index))
}

fn filtered_process_indices(model: &TuiModel) -> Vec<usize> {
    model
        .processes
        .iter()
        .enumerate()
        .filter_map(|(index, process)| {
            tui_name_matches_filter(&process.name, &model.filter).then_some(index)
        })
        .collect()
}

fn filtered_config_app_indices(model: &TuiModel) -> Vec<usize> {
    model
        .config_apps
        .iter()
        .enumerate()
        .filter_map(|(index, app)| {
            tui_name_matches_filter(&app.name, &model.filter).then_some(index)
        })
        .collect()
}

fn tui_name_matches_filter(name: &str, filter: &str) -> bool {
    filter.trim().is_empty() || name.to_lowercase().contains(&filter.to_lowercase())
}

pub(super) async fn run(config: Option<PathBuf>) -> Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        anyhow::bail!("tui requires an interactive terminal. Use `procwatch list` in a pipe");
    }
    let (config_apps, message) = load_tui_config_apps(config).await?;
    let mut model = TuiModel::new(config_apps, message);
    model.refresh().await?;
    if model.processes.is_empty() && !model.config_apps.is_empty() {
        model.focus = TuiFocus::ConfigApps;
        model.refresh_logs().await;
    }
    let result = async {
        let mut terminal = ratatui::try_init()?;
        let mut last_refresh = std::time::Instant::now();
        loop {
            terminal.draw(|frame| render::draw(frame, &model))?;
            if event::poll(std::time::Duration::from_millis(150))? {
                if let Event::Key(key) = event::read()? {
                    if key.kind == KeyEventKind::Press && model.handle_key(key).await? {
                        break;
                    }
                }
            }
            if last_refresh.elapsed() >= std::time::Duration::from_secs(1) {
                model.refresh().await?;
                last_refresh = std::time::Instant::now();
            }
        }
        Ok(())
    }
    .await;
    ratatui::restore();
    result
}

impl TuiModel {
    fn new(config_apps: Vec<ResolvedAppSpec>, message: String) -> Self {
        Self {
            processes: Vec::new(),
            config_apps,
            focus: TuiFocus::Processes,
            selected_process: 0,
            selected_config_app: 0,
            filter: String::new(),
            filter_editing: false,
            confirm_stop: None,
            logs: Vec::new(),
            message,
        }
    }

    async fn refresh(&mut self) -> Result<()> {
        let previous = selected_tui_process(self).map(|p| p.name.clone());
        self.processes = current_processes()
            .await
            .context("cannot refresh process list")?;
        if let Some(index) = filtered_process_indices(self)
            .into_iter()
            .position(|i| Some(&self.processes[i].name) == previous.as_ref())
        {
            self.selected_process = index;
        }
        self.refresh_logs().await;
        Ok(())
    }

    async fn refresh_logs(&mut self) {
        clamp_tui_selection(self);
        self.logs = selected_tui_logs(self)
            .await
            .unwrap_or_else(|error| vec![format!("failed to read logs: {error}")]);
    }

    async fn handle_key(&mut self, key: KeyEvent) -> Result<bool> {
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return Ok(true);
        }
        if let Some((name, pid)) = self.confirm_stop.take() {
            if matches!(key.code, KeyCode::Char('y' | 'Y')) {
                self.refresh().await?;
                if selected_tui_process(self).is_some_and(|p| p.name == name && p.pid == pid) {
                    self.message = tui_stop_selected(self).await;
                    self.refresh().await?;
                    return Ok(false);
                }
            }
            self.message = "Stop cancelled".into();
            return Ok(false);
        }
        if self.filter_editing {
            match key.code {
                KeyCode::Enter => self.filter_editing = false,
                KeyCode::Esc => {
                    self.filter.clear();
                    self.filter_editing = false;
                }
                KeyCode::Backspace => {
                    self.filter.pop();
                }
                KeyCode::Char(c) => self.filter.push(c),
                _ => return Ok(false),
            }
            self.refresh_logs().await;
            return Ok(false);
        }
        match key.code {
            KeyCode::Esc if !self.filter.is_empty() => self.filter.clear(),
            KeyCode::Char('q') | KeyCode::Esc => return Ok(true),
            KeyCode::Char('/') => {
                self.filter.clear();
                self.filter_editing = true;
            }
            KeyCode::Tab | KeyCode::BackTab if !self.config_apps.is_empty() => {
                self.focus = match self.focus {
                    TuiFocus::Processes => TuiFocus::ConfigApps,
                    TuiFocus::ConfigApps => TuiFocus::Processes,
                };
            }
            KeyCode::Up | KeyCode::Char('k') => move_tui_selection(self, -1),
            KeyCode::Down | KeyCode::Char('j') => move_tui_selection(self, 1),
            KeyCode::Char('x') | KeyCode::Delete => {
                self.confirm_stop = selected_tui_process(self).map(|p| (p.name.clone(), p.pid));
                if self.confirm_stop.is_none() {
                    self.message = "No matching process to stop".into();
                }
                return Ok(false);
            }
            _ => {
                self.message = match key.code {
                    KeyCode::Char('a') => tui_start_all(&self.config_apps).await,
                    KeyCode::Char('s') => tui_start_selected(self).await,
                    KeyCode::Char('r') => tui_restart_selected(self).await,
                    KeyCode::Char('l') => tui_reload_selected(self).await,
                    KeyCode::Char('+' | '=') => tui_scale_selected(self, 1).await,
                    KeyCode::Char('-') => tui_scale_selected(self, -1).await,
                    KeyCode::Char('R') => "Refreshed".into(),
                    _ => return Ok(false),
                };
                self.refresh().await?;
                return Ok(false);
            }
        }
        self.refresh_logs().await;
        Ok(false)
    }
}

async fn selected_tui_logs(model: &TuiModel) -> Result<Vec<String>> {
    let Some(process) = selected_tui_process(model) else {
        return Ok(Vec::new());
    };
    let mut lines = Vec::new();
    let merged = process.out_log == process.err_log;
    for (stream, path) in [("out", &process.out_log), ("err", &process.err_log)] {
        if stream == "err" && merged {
            break;
        }
        for line in tail_file(path, 12).await? {
            lines.push(if merged {
                line
            } else {
                format!("{stream} | {line}")
            });
        }
    }
    Ok(lines)
}

#[cfg(test)]
mod tests;
