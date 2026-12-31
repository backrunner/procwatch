use super::*;
#[test]
fn tui_filter_matches_case_insensitive_substrings() {
    assert!(tui_name_matches_filter("PaymentsApi", "payments"));
    assert!(tui_name_matches_filter("PaymentsApi", "API"));
    assert!(tui_name_matches_filter("PaymentsApi", ""));
    assert!(!tui_name_matches_filter("PaymentsApi", "worker"));
}

fn model() -> TuiModel {
    let config: ProcwatchConfig = serde_json::from_str(
        r#"{"apps":[{"name":"two","script":"b.js"},{"name":"offline","script":"c.js"}]}"#,
    )
    .unwrap();
    let apps = procwatch_config::normalize_config(config, std::path::Path::new("test.json"))
        .unwrap()
        .apps;
    let mut model = TuiModel::new(apps, "ready".into());
    model.processes = ["one", "two"]
        .into_iter()
        .enumerate()
        .map(|(i, name)| ManagedProcess {
            name: name.into(),
            pid: i as u32 + 10,
            ..Default::default()
        })
        .collect();
    model
}

#[tokio::test]
async fn stop_targets_the_focused_app_and_can_be_cancelled() {
    let mut model = model();
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    model.handle_key(key(KeyCode::Tab)).await.unwrap();
    model.handle_key(key(KeyCode::Char('x'))).await.unwrap();
    assert_eq!(model.confirm_stop, Some(("two".into(), 11)));
    model.handle_key(key(KeyCode::Esc)).await.unwrap();
    assert_eq!(model.confirm_stop, None);
    model.handle_key(key(KeyCode::Down)).await.unwrap();
    assert!(selected_tui_process(&model).is_none());
    model.handle_key(key(KeyCode::Char('x'))).await.unwrap();
    assert_eq!(model.confirm_stop, None);
    model.handle_key(key(KeyCode::Char('/'))).await.unwrap();
    model.handle_key(key(KeyCode::Char('t'))).await.unwrap();
    assert_eq!(selected_tui_process(&model).unwrap().name, "two");
    model.handle_key(key(KeyCode::Esc)).await.unwrap();
    assert!(model.filter.is_empty());
    assert!(model
        .handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL))
        .await
        .unwrap());
}

#[test]
fn footer_and_selection_fit_an_eighty_column_terminal() {
    let mut model = model();
    model.confirm_stop = Some(("one".into(), 10));
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    terminal.draw(|frame| render::draw(frame, &model)).unwrap();
    let screen = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>();
    for text in [
        "Processes",
        "Config apps",
        "Details / Logs",
        "Stop PID 10 (one)?",
        "y confirm",
    ] {
        assert!(screen.contains(text), "missing {text}");
    }
}
