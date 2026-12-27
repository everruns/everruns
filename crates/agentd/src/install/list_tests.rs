use super::*;

#[test]
fn pages_do_not_skip_sessions_with_equal_timestamps() {
    let sessions: Vec<Listed> = [20, 20, 20, 19, 18]
        .into_iter()
        .map(|created_ms| Listed {
            id: everruns_contracts::typed_id::SessionId::new().to_string(),
            agent: "test".into(),
            namespace: None,
            title: None,
            labels: BTreeMap::new(),
            created_ms,
            running: false,
        })
        .collect();
    let (full, _) = select_list_page(sessions.clone(), None, sessions.len());
    let (first, more) = select_list_page(sessions.clone(), None, 2);
    assert!(more);
    let last = first.last().unwrap();
    let cursor = parse_list_cursor(&format!("{}:{}", last.created_ms, last.id)).unwrap();
    let (second, more) = select_list_page(sessions.clone(), Some(&cursor), 2);
    assert!(more);
    let last = second.last().unwrap();
    let cursor = parse_list_cursor(&format!("{}:{}", last.created_ms, last.id)).unwrap();
    let (third, more) = select_list_page(sessions, Some(&cursor), 2);
    assert!(!more);
    let ids: Vec<_> = first
        .into_iter()
        .chain(second)
        .chain(third)
        .map(|session| session.id)
        .collect();
    assert_eq!(
        ids,
        full.into_iter()
            .map(|session| session.id)
            .collect::<Vec<_>>()
    );
}

#[test]
fn malformed_session_list_cursor_is_refused() {
    assert!(parse_list_cursor("not-a-cursor").is_err());
    assert!(parse_list_cursor("1:not-a-session").is_err());
}
