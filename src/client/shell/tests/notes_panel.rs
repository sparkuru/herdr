use super::*;
use crate::client::endpoint::{
    ClientEndpointId, EndpointNegotiation, EndpointRegistry, EndpointTransport,
};
use crate::client::shell::notes::{ScopeKind, Slot, SplitAxis};
use crate::input::{TerminalKey, TextCommit};
use crate::protocol::files::notes::{self, Command, Note, Reply, Scope};
use crate::protocol::files::{self, Action as FilesAction, Payload};
use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEventKind};
use std::sync::mpsc::{self, Receiver};
use std::time::Instant;

struct NoteRequests(mpsc::Sender<files::Request>);

impl EndpointTransport for NoteRequests {
    fn send(&mut self, message: &ClientMessage) -> std::io::Result<()> {
        if let ClientMessage::EndpointControl { kind, data } = message {
            if kind == files::REQUEST {
                let request: files::Request = serde_json::from_str(data)
                    .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
                self.0.send(request).map_err(|_| {
                    std::io::Error::new(std::io::ErrorKind::BrokenPipe, "notes receiver dropped")
                })?;
            }
        }
        Ok(())
    }
}

fn shell() -> (ClientShellState, EndpointRegistry, Receiver<files::Request>) {
    let (tx, rx) = mpsc::channel();
    let endpoints = EndpointRegistry::new(
        NoteRequests(tx),
        7,
        EndpointNegotiation::new(vec![], vec![notes::CAPABILITY.into()]),
    );
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_endpoint_snapshot_for_generation(&ClientEndpointId::Local, 7, Box::new(snapshot()));
    state.set_pane_surface(surface());
    state.compose(120, 30).expect("initial shell");
    (state, endpoints, rx)
}

#[test]
fn notes_paste_copied_files_as_source_paths_without_transfer_or_clipboard_readback() {
    use crate::client::remote_browser::RemoteBrowser;
    use crate::protocol::{
        files::{Data, Item},
        ClientMouseButton, ClientMouseKind, ClientMousePosition, ClientPaneInputEvent,
    };

    let (mut state, mut endpoints, rx) = shell();
    let mut browser = RemoteBrowser::default();
    let flags = [true, true, false, false];
    let mut outcome = ClientShellInput::default();
    browser.reconcile(&mut state, (120, 30), flags, &mut outcome);
    state.set_dock_visible(true, &mut outcome);
    browser.reset(false);
    browser.set_root("/srv/source".into());
    browser.copy_token = Some(42);
    browser.reconcile(&mut state, (120, 30), flags, &mut outcome);
    let list = browser.next_query().expect("file listing");
    browser.receive(
        list,
        Ok(Data::List {
            items: vec![
                Item {
                    path: "file one.md".into(),
                    dir: false,
                },
                Item {
                    path: "目录".into(),
                    dir: true,
                },
            ],
            more: false,
        }),
    );
    let mark = |row| {
        (
            "remote-workspace".to_owned(),
            ClientPaneInputEvent::Mouse {
                kind: ClientMouseKind::Down(ClientMouseButton::Left),
                position: ClientMousePosition::Cell { column: 0, row },
                geometry: None,
                modifiers: 0,
                lines: 1,
            },
        )
    };
    let copy = ClientPaneInputEvent::from_terminal_key(TerminalKey::new(
        KeyCode::Char('c'),
        KeyModifiers::CONTROL,
    ))
    .expect("copy key");
    browser.input(vec![mark(2), mark(3), ("remote-workspace".into(), copy)]);
    state.reader_route.clipboard = Some("old host value".into());
    let mut copied = ClientShellInput::default();
    browser.reconcile(&mut state, (120, 30), flags, &mut copied);
    let expected = "/srv/source/file one.md\n/srv/source/目录";
    assert!(copied.actions.is_empty());
    assert_eq!(state.copied_file_paths(), Some(expected));
    assert!(browser.take_transfer_action().is_none());
    assert!(browser.take_path_action().is_none());

    let scope = Scope::Workspace("ws_1".into());
    state.note_open(scope.clone());
    state.compose(120, 30).expect("notes panel");
    receive_note_read(&mut state, &mut endpoints, &rx, &scope, "");
    state.compose(120, 30).expect("loaded note");
    assert!(state.clipboard_image_target().is_none());
    let pasted = state.handle_raw_events(vec![RawInputEvent::Key(TerminalKey::new(
        KeyCode::Char('v'),
        KeyModifiers::CONTROL,
    ))]);
    assert!(pasted.requests.is_empty() && pasted.dock_events.is_empty());
    assert_eq!(state.notes.editor(&scope).unwrap().note_text(), expected);
    for text in [None, Some("new value")] {
        state.reader_route.clipboard = text.map(str::to_owned);
        state.handle_raw_events(vec![RawInputEvent::Key(TerminalKey::new(
            KeyCode::Char('v'),
            KeyModifiers::CONTROL,
        ))]);
    }
    assert_eq!(
        state.notes.editor(&scope).unwrap().note_text(),
        format!("{expected}{expected}new value")
    );
    assert_eq!(state.copied_file_paths(), None);
}

#[test]
fn notes_path_drop_inserts_at_point_and_autosaves_with_undo() {
    let (mut state, mut endpoints, rx) = shell();
    let scope = Scope::Workspace("ws_1".into());
    state.note_open(scope.clone());
    state.compose(120, 30).expect("notes panel");
    receive_note_read(&mut state, &mut endpoints, &rx, &scope, "alpha beta");
    let frame = state.compose(120, 30).expect("loaded note").frame;
    let (x, y) = cell_symbol_position(&frame, state.hits.notes, "alpha beta");
    let target = state.note_path_drop((x + 5, y)).expect("editable body");
    assert!(super::super::contains(target.area(), (x + 5, y)));

    state.handle_raw_events(vec![RawInputEvent::Key(TerminalKey::new(
        KeyCode::Char('a'),
        KeyModifiers::CONTROL,
    ))]);
    state.notes.focused = false;
    state.ports.focused = true;
    let paths = "/srv/file one\n/srv/目录";
    assert!(state.insert_note_paths(target, paths));
    assert!(state.notes.focused && !state.ports.focused);
    let inserted = format!("alpha{paths} beta");
    assert_eq!(state.notes.editor(&scope).unwrap().note_text(), inserted);
    assert!(state.notes.editor(&scope).unwrap().dirty());

    state.handle_raw_events(vec![RawInputEvent::Key(TerminalKey::new(
        KeyCode::Char('z'),
        KeyModifiers::CONTROL,
    ))]);
    assert_eq!(
        state.notes.editor(&scope).unwrap().note_text(),
        "alpha beta"
    );
    state.handle_raw_events(vec![RawInputEvent::Key(TerminalKey::new(
        KeyCode::Char('y'),
        KeyModifiers::CONTROL,
    ))]);
    assert_eq!(state.notes.editor(&scope).unwrap().note_text(), inserted);

    let later = Instant::now() + std::time::Duration::from_secs(3);
    let _ = state.notes_pump(&mut endpoints, later);
    let request = rx.try_recv().expect("automatic save");
    let FilesAction::Notes(Command::Write(note)) = request.action else {
        panic!("expected note write");
    };
    assert_eq!(note.scope, scope);
    assert_eq!(note.text, inserted);
}

#[test]
fn notes_path_drop_targets_visible_split_and_rejects_stale_targets() {
    let (mut state, mut endpoints, rx) = shell();
    state.notes.width = 120;
    let workspace = Scope::Workspace("ws_1".into());
    let global = Scope::Global;
    state.note_open(workspace.clone());
    state.compose(220, 30).expect("workspace note");
    receive_note_read(
        &mut state,
        &mut endpoints,
        &rx,
        &workspace,
        "workspace-text",
    );
    let mut outcome = ClientShellInput::default();
    state.note_split_to(
        SplitAxis::Columns,
        Slot::Note(ScopeKind::Global),
        &mut outcome,
    );
    state.compose(220, 30).expect("split notes");
    receive_note_read(&mut state, &mut endpoints, &rx, &global, "global-text");
    let frame = state.compose(220, 30).expect("loaded split notes").frame;
    let (x, y) = cell_symbol_position(&frame, state.hits.notes, "workspace-text");
    let point = (x + 9, y);
    let stale = state.note_path_drop(point).expect("workspace body");
    assert!(state
        .note_path_drop((state.hits.notes.x, state.hits.notes.y))
        .is_none());

    state.notes.visible = false;
    assert!(!state.insert_note_paths(stale.clone(), "/wrong"));
    state.notes.visible = true;
    state.active_snapshot_generation = Some(8);
    assert!(!state.insert_note_paths(stale.clone(), "/wrong"));
    state.active_snapshot_generation = Some(7);
    state.note_open(Scope::Tab("tab_1".into()));
    assert!(!state.insert_note_paths(stale.clone(), "/wrong"));
    state.note_open(workspace.clone());
    state.notes.width -= 1;
    assert!(!state.insert_note_paths(stale, "/wrong"));
    state.notes.width += 1;

    let target = state.note_path_drop(point).expect("same visible note");
    assert!(state.insert_note_paths(target, "/source"));
    assert_eq!(
        state.notes.editor(&workspace).unwrap().note_text(),
        "workspace/source-text"
    );
    assert_eq!(
        state.notes.editor(&global).unwrap().note_text(),
        "global-text"
    );
    state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new("!"))]);
    assert_eq!(
        state.notes.editor(&workspace).unwrap().note_text(),
        "workspace/source!-text"
    );
    assert_eq!(
        state.notes.editor(&global).unwrap().note_text(),
        "global-text"
    );
}

#[test]
fn notes_path_drop_rejects_read_only_body_and_mode_popup() {
    let (mut state, mut endpoints, rx) = shell();
    state.notes.width = 56;
    let scope = Scope::Workspace("ws_1".into());
    state.note_open(scope.clone());
    state.compose(120, 30).expect("notes panel");
    receive_note_read(&mut state, &mut endpoints, &rx, &scope, "readable text");
    let frame = state.compose(120, 30).expect("loaded note").frame;
    let panel = state.hits.notes;
    let point = cell_symbol_position(&frame, panel, "readable text");
    assert!(state.note_path_drop(point).is_some());
    let (edit_x, edit_y) = cell_symbol_position(&frame, panel, "Editing ▾");
    state.handle_raw_events(vec![left_down(edit_x, edit_y)]);
    assert!(state.note_path_drop(point).is_none());
    let menu = state.compose(120, 30).expect("mode menu").frame;
    let (read_x, read_y) = cell_symbol_position(&menu, panel, "Read only");
    state.handle_raw_events(vec![left_down(read_x, read_y)]);
    let readonly = state.compose(120, 30).expect("read-only note").frame;
    let point = cell_symbol_position(&readonly, panel, "readable text");
    assert!(state.note_path_drop(point).is_none());
}

#[test]
fn notes_focused_shortcuts_and_ime_anchor_follow_the_actual_caret() {
    let (mut state, mut endpoints, rx) = shell();
    let scope = Scope::Workspace("ws_1".into());
    state.note_open(scope.clone());
    state.compose(120, 30).expect("notes panel");
    receive_note_read(&mut state, &mut endpoints, &rx, &scope, "A界B");
    state
        .notes
        .editor(&scope)
        .unwrap()
        .toggle_note_line_numbers();
    let initial = state.compose(120, 30).expect("loaded note").frame;
    let start = initial.cursor.expect("note IME anchor");
    assert!(!start.visible);
    state.handle_raw_events(vec![
        RawInputEvent::Key(TerminalKey::new(KeyCode::Right, KeyModifiers::NONE)),
        RawInputEvent::Key(TerminalKey::new(KeyCode::Right, KeyModifiers::NONE)),
    ]);
    let moved = state.compose(120, 30).expect("moved caret").frame;
    let cursor = moved.cursor.expect("moved IME anchor");
    assert!(!cursor.visible);
    assert_eq!((cursor.x, cursor.y), (start.x + 3, start.y));
    let at = usize::from(cursor.y) * usize::from(moved.width) + usize::from(cursor.x);
    assert_eq!(moved.cells[at].symbol, "B");
    for modifiers in [KeyModifiers::CONTROL, KeyModifiers::SUPER] {
        state.handle_raw_events(vec![RawInputEvent::Key(TerminalKey::new(
            KeyCode::Right,
            KeyModifiers::NONE,
        ))]);
        assert!(state
            .notes
            .editor(&scope)
            .unwrap()
            .note_selection()
            .is_empty());
        let input = state.handle_raw_events(vec![RawInputEvent::Key(TerminalKey::new(
            KeyCode::Char('a'),
            modifiers,
        ))]);
        assert!(input.repaint && input.requests.is_empty() && input.dock_events.is_empty());
        assert_eq!(
            state.notes.editor(&scope).unwrap().note_selection(),
            0.."A界B".len()
        );
    }
    state.handle_raw_events(vec![RawInputEvent::Paste("replacement".into())]);
    assert_eq!(
        state.notes.editor(&scope).unwrap().note_text(),
        "replacement"
    );
    state.handle_raw_events(vec![RawInputEvent::Key(TerminalKey::new(
        KeyCode::Esc,
        KeyModifiers::NONE,
    ))]);
    let terminal = state.compose(120, 30).expect("terminal focus").frame;
    assert!(terminal.cursor.is_some_and(|cursor| cursor.visible));
}

#[test]
fn copied_file_path_fallback_expires_with_endpoint_generation_or_other_copy() {
    use crate::client::endpoint::ProfileId;

    let (mut state, _endpoints, _rx) = shell();
    state.remember_copied_file_paths("/source/file".into(), 7, "boot-1".into());
    assert_eq!(state.copied_file_paths(), Some("/source/file"));
    state.active_endpoint_id =
        ClientEndpointId::Ssh(ProfileId::parse("0123456789abcdef0123456789abcdef").unwrap());
    assert_eq!(state.copied_file_paths(), None);
    state.active_endpoint_id = ClientEndpointId::Local;
    state.active_snapshot_generation = Some(8);
    assert_eq!(state.copied_file_paths(), None);
    state.active_snapshot_generation = Some(7);
    let generation = crate::selection::clipboard_generation();
    state
        .reader_route
        .copied_file_paths
        .as_mut()
        .unwrap()
        .clipboard_generation = generation.wrapping_sub(1);
    assert_eq!(state.copied_file_paths(), None);
}

fn left_down(column: u16, row: u16) -> RawInputEvent {
    RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

fn left_up(column: u16, row: u16) -> RawInputEvent {
    RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

fn scope_tab_rows(frame: &crate::protocol::FrameData, panel: Rect) -> Vec<u16> {
    let right = panel.right().min(frame.width);
    let bottom = panel.bottom().min(frame.height);
    let mut rows = vec![panel.y];
    for y in panel.y.saturating_add(1)..bottom {
        let start = usize::from(y) * usize::from(frame.width);
        let divider = frame.cells[start + usize::from(panel.x)..start + usize::from(right)]
            .windows(3)
            .any(|cells| cells.iter().all(|cell| cell.symbol == "─"));
        let secondary_row = y.saturating_add(1);
        if divider && secondary_row < bottom {
            rows.push(secondary_row);
        }
    }
    rows.sort_unstable();
    rows.dedup();
    rows
}

fn cell_label_points(
    frame: &crate::protocol::FrameData,
    panel: Rect,
    y: u16,
    label: &str,
) -> Vec<(u16, u16)> {
    let symbols = label.chars().map(|ch| ch.to_string()).collect::<Vec<_>>();
    if symbols.is_empty() {
        return Vec::new();
    }
    let right = panel.right().min(frame.width);
    let width = symbols.len() as u16;
    if width > right.saturating_sub(panel.x) {
        return Vec::new();
    }
    let last = right - width;
    let label_offset = if label.starts_with(' ') { 1 } else { 0 };
    (panel.x..=last)
        .filter_map(|x| {
            let matches = symbols.iter().enumerate().all(|(offset, symbol)| {
                let index =
                    usize::from(y) * usize::from(frame.width) + usize::from(x + offset as u16);
                frame.cells[index].symbol == *symbol
            });
            matches.then_some((x + label_offset, y))
        })
        .collect()
}

fn scope_tab_points(
    frame: &crate::protocol::FrameData,
    panel: Rect,
    kind: ScopeKind,
) -> Vec<(u16, u16)> {
    let labels = match kind {
        ScopeKind::Global => [" Global ", " G "],
        ScopeKind::Workspace => [" Workspace ", " W "],
        ScopeKind::Tab => [" Tab ", " T "],
    };
    scope_tab_rows(frame, panel)
        .into_iter()
        .flat_map(|y| {
            labels
                .iter()
                .flat_map(move |label| cell_label_points(frame, panel, y, label))
        })
        .collect()
}

fn scope_tab_point(frame: &crate::protocol::FrameData, panel: Rect, kind: ScopeKind) -> (u16, u16) {
    scope_tab_points(frame, panel, kind)
        .into_iter()
        .next()
        .unwrap_or_else(|| {
            let rows = frame_rows(frame);
            let visible = (panel.y..panel.bottom().min(frame.height))
                .map(|y| rows[y as usize].clone())
                .collect::<Vec<_>>()
                .join(" / ");
            panic!("scope tab {kind:?} not found in panel headers: {visible:?}")
        })
}

fn assert_scope_tab_order(frame: &crate::protocol::FrameData, panel: Rect) {
    let [global, workspace, tab] =
        [ScopeKind::Global, ScopeKind::Workspace, ScopeKind::Tab].map(|kind| {
            let points = scope_tab_points(frame, panel, kind);
            assert_eq!(points.len(), 1, "{kind:?} should occur once");
            points[0]
        });
    assert_eq!(global.1, workspace.1);
    assert_eq!(workspace.1, tab.1);
    assert!(
        global.0 < workspace.0 && workspace.0 < tab.0,
        "expected Global, Workspace, Tab: {global:?}, {workspace:?}, {tab:?}"
    );
}

fn right_click(column: u16, row: u16) -> Vec<RawInputEvent> {
    [
        MouseEventKind::Down(MouseButton::Right),
        MouseEventKind::Up(MouseButton::Right),
    ]
    .into_iter()
    .map(|kind| {
        RawInputEvent::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        })
    })
    .collect()
}

fn assert_tab_bar(frame: &crate::protocol::FrameData, panel: Rect, y: u16, file_count: usize) {
    for label in ["Zoom", " Z "] {
        assert!(
            cell_label_points(frame, panel, y, label).is_empty(),
            "unexpected {label} on row {y}"
        );
    }
    let close_count = cell_label_points(frame, panel, y, "×").len();
    if file_count > 0 {
        assert_eq!(
            close_count, file_count,
            "file tabs retain their close targets"
        );
    } else {
        assert!(close_count > 0, "note groups retain a close target");
    }
}

fn click_point(state: &mut ClientShellState, point: (u16, u16)) -> ClientShellInput {
    state.handle_raw_events(vec![left_down(point.0, point.1), left_up(point.0, point.1)])
}

fn receive_pending_note_reads(
    state: &mut ClientShellState,
    endpoints: &mut EndpointRegistry,
    rx: &Receiver<files::Request>,
    replies: &[(&Scope, &str)],
) {
    let mut reads = 0;
    while reads < replies.len() {
        let _ = state.notes_pump(endpoints, Instant::now());
        let Ok(request) = rx.try_recv() else {
            break;
        };
        if acknowledge_note_write(state, &request) {
            continue;
        }
        let FilesAction::Notes(Command::Read(scope)) = &request.action else {
            panic!("expected a notes read, got {:?}", request.action);
        };
        reads += 1;
        let text = replies
            .iter()
            .find_map(|(expected, text)| (*expected == scope).then_some(*text))
            .unwrap_or_else(|| panic!("unexpected notes read scope: {scope:?}"));
        state.notes_receive(
            &ClientEndpointId::Local,
            7,
            request.id,
            Ok(Payload::Notes(Reply::Current(Note {
                scope: scope.clone(),
                key: "test-key".to_owned(),
                version: 1,
                text: text.to_owned(),
            }))),
        );
    }
}

fn acknowledge_note_write(state: &mut ClientShellState, request: &files::Request) -> bool {
    let FilesAction::Notes(Command::Write(note)) = &request.action else {
        return false;
    };
    let mut saved = note.clone();
    saved.version += 1;
    state.notes_receive(
        &ClientEndpointId::Local,
        7,
        request.id,
        Ok(Payload::Notes(Reply::Current(saved))),
    );
    true
}

fn receive_note_read_if_missing(
    state: &mut ClientShellState,
    endpoints: &mut EndpointRegistry,
    rx: &Receiver<files::Request>,
    scope: &Scope,
    text: &str,
) {
    if state
        .notes
        .editor(scope)
        .is_some_and(|editor| editor.note_text().contains(text))
    {
        return;
    }
    receive_note_read(state, endpoints, rx, scope, text);
}

fn note_view_close_points(frame: &crate::protocol::FrameData, panel: Rect) -> Vec<(u16, u16)> {
    (panel.y..panel.bottom().min(frame.height))
        .flat_map(|y| {
            (panel.x..panel.right().min(frame.width)).filter_map(move |x| {
                let index = usize::from(y) * usize::from(frame.width) + usize::from(x);
                (frame.cells[index].symbol == "×").then_some((x, y))
            })
        })
        .collect()
}

fn click_rect(state: &mut ClientShellState, rect: Rect) -> ClientShellInput {
    assert!(rect.width > 0 && rect.height > 0, "empty click target");
    let column = rect.x + rect.width.saturating_sub(1) / 2;
    state.handle_raw_events(vec![left_down(column, rect.y)])
}

fn choose_notes_menu_entry(
    state: &mut ClientShellState,
    cols: u16,
    rows: u16,
    action: ClientContextMenuAction,
) -> ClientShellInput {
    let launcher = state.hits.notes_launcher;
    assert!(!launcher.is_empty(), "notes launcher should be visible");
    let opened = state.handle_raw_events(right_click(launcher.x, launcher.y));
    assert!(opened.repaint);
    assert!(matches!(
        state.overlay,
        Some(ClientShellOverlay::ContextMenu(_))
    ));
    state.compose(cols, rows).expect("notes menu frame");
    let Some(ClientShellOverlay::ContextMenu(menu)) = &state.overlay else {
        panic!("notes launcher should open a context menu");
    };
    let index = menu
        .items()
        .into_iter()
        .position(|item| item.action == action)
        .expect("notes menu entry");
    let (rect, row_index) = state
        .hits
        .context_menu_rows
        .iter()
        .find(|(_, row)| *row == index)
        .copied()
        .expect("rendered notes menu row");
    assert_eq!(row_index, index);
    click_rect(state, rect)
}

fn receive_note_read(
    state: &mut ClientShellState,
    endpoints: &mut EndpointRegistry,
    rx: &Receiver<files::Request>,
    scope: &Scope,
    text: &str,
) {
    let request = loop {
        let _ = state.notes_pump(endpoints, Instant::now());
        let request = rx.try_recv().expect("queued notes read request");
        if !acknowledge_note_write(state, &request) {
            break request;
        }
    };
    assert_eq!(request.boot, "boot-1");
    let FilesAction::Notes(Command::Read(requested)) = &request.action else {
        panic!("expected notes read, got {:?}", request.action);
    };
    assert_eq!(requested, scope);
    state.notes_receive(
        &ClientEndpointId::Local,
        7,
        request.id,
        Ok(Payload::Notes(Reply::Current(Note {
            scope: scope.clone(),
            key: "test-key".to_owned(),
            version: 1,
            text: text.to_owned(),
        }))),
    );
}

fn drag(state: &mut ClientShellState, from: (u16, u16), to: (u16, u16)) -> ClientShellInput {
    state.handle_raw_events(vec![
        RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: from.0,
            row: from.1,
            modifiers: KeyModifiers::NONE,
        }),
        RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: to.0,
            row: to.1,
            modifiers: KeyModifiers::NONE,
        }),
        RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: to.0,
            row: to.1,
            modifiers: KeyModifiers::NONE,
        }),
    ])
}

fn frame_text_position_case_insensitive(
    frame: &crate::protocol::FrameData,
    needle: &str,
) -> Option<(u16, u16)> {
    let needle = needle.to_ascii_lowercase();
    frame_rows(frame).iter().enumerate().find_map(|(y, row)| {
        let row = row.to_ascii_lowercase();
        let byte = row.find(&needle)?;
        let x = row[..byte].chars().count() as u16;
        Some((x, y as u16))
    })
}

fn scroll_to_note_menu_item(
    state: &mut ClientShellState,
    cols: u16,
    rows: u16,
    needle: &str,
) -> Option<(u16, u16)> {
    scroll_to_note_menu_item_any(state, cols, rows, &[needle])
}

fn panel_action(state: &mut ClientShellState, cols: u16, rows: u16, label: &str) -> (u16, u16) {
    let point = scroll_to_note_menu_item_any(state, cols, rows, &[label, "More"])
        .unwrap_or_else(|| panic!("missing {label} or More"));
    let frame = state.compose(cols, rows).expect("context menu").frame;
    if frame_text_position_case_insensitive(&frame, label).is_some() {
        return point;
    }
    assert!(click_point(state, point).requests.is_empty());
    scroll_to_note_menu_item(state, cols, rows, label).unwrap_or_else(|| panic!("missing {label}"))
}

fn scroll_to_note_menu_item_any(
    state: &mut ClientShellState,
    cols: u16,
    rows: u16,
    needles: &[&str],
) -> Option<(u16, u16)> {
    for _ in 0..64 {
        let frame = state.compose(cols, rows)?.frame;
        if let Some(position) = needles
            .iter()
            .find_map(|needle| frame_text_position_case_insensitive(&frame, needle))
        {
            return Some(position);
        }
        let panel = state.hits.notes;
        if panel.is_empty() {
            return None;
        }
        state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: panel.x + panel.width / 2,
            row: panel.y + panel.height / 2,
            modifiers: KeyModifiers::NONE,
        })]);
    }
    None
}

#[test]
fn notes_launcher_directly_opens_panel_and_resizes_real_terminal() {
    let (mut state, _endpoints, _rx) = shell();
    let hidden_size = state.surface_size(120, 30);
    let launcher = state.hits.notes_launcher;
    let opened = click_rect(&mut state, launcher);
    assert!(opened.repaint && opened.resize);
    assert!(state.notes.visible && state.notes.focused);
    state.compose(120, 30).expect("notes panel frame");
    let shown_size = state.surface_size(120, 30);
    assert_eq!(
        shown_size.cols + DEFAULT_NOTES_WIDTH + NOTES_DIVIDER_WIDTH,
        hidden_size.cols
    );
    assert_eq!(shown_size.rows, hidden_size.rows);

    let hidden = click_rect(&mut state, launcher);
    assert!(hidden.repaint && hidden.resize);
    assert!(!state.notes.visible && !state.notes.focused);
    state.compose(120, 30).expect("restored terminal frame");
    assert_eq!(state.surface_size(120, 30), hidden_size);
}

#[test]
fn visible_panel_separates_main_tabs_from_terminal_and_preserves_hits() {
    for position in [TabBarPositionConfig::Top, TabBarPositionConfig::Bottom] {
        let (mut state, _endpoints, _rx) = shell();
        state.config.tab_bar_position = position;
        state.config.preview_transparent = Some(true);
        let hidden = state.layout(120, 30);
        assert!(!hidden.tab_bar.is_empty());
        state.notes.visible = true;
        let shown = state.layout(120, 30);
        assert_eq!(shown.tab_bar, hidden.tab_bar);
        assert_eq!(shown.pane_surface.height, hidden.pane_surface.height);
        assert_eq!(shown.notes.y, shown.pane_surface.y);
        assert_eq!(shown.notes.height, shown.pane_surface.height);
        assert_eq!(shown.notes_divider.y, shown.pane_surface.y);
        assert_eq!(shown.notes_divider.height, shown.pane_surface.height);
        assert_eq!(state.surface_size(120, 30).rows, shown.pane_surface.height);
        let separator_y = match position {
            TabBarPositionConfig::Top => {
                assert_eq!(shown.pane_surface.y, hidden.pane_surface.y);
                shown.tab_bar.bottom()
            }
            TabBarPositionConfig::Bottom => {
                assert_eq!(shown.pane_surface.y, hidden.pane_surface.y);
                shown.pane_surface.bottom()
            }
        };

        // Keep a valid pre-resize frame so its former last row and hit regions
        // would overlap the separator unless the client clips them.
        let mut old_surface = surface();
        let old_cols = hidden.pane_surface.width;
        let old_rows = hidden.pane_surface.height + 1;
        let mut buffer = Buffer::empty(Rect::new(0, 0, old_cols, old_rows));
        buffer.set_stringn(0, 0, "FIRST", 5, Style::default());
        buffer.set_stringn(
            0,
            shown.pane_surface.height - 1,
            "KEPT",
            4,
            Style::default(),
        );
        buffer.set_stringn(0, shown.pane_surface.height, "LAST", 4, Style::default());
        old_surface.frame = FrameData::from_ratatui_buffer_with_hyperlinks(&buffer, None, &[]);
        let old_rect = SurfaceRect {
            x: 0,
            y: 0,
            width: old_cols,
            height: old_rows,
        };
        old_surface.panes[0].rect = old_rect;
        old_surface.panes[0].inner_rect = old_rect;
        old_surface.panes[0].scrollbar_rect = Some(SurfaceRect {
            x: 1,
            y: 0,
            width: 1,
            height: old_rows,
        });
        old_surface.splits.push(PaneSurfaceSplit {
            direction: PaneSurfaceSplitDirection::Vertical,
            pos: shown.pane_surface.height,
            area: old_rect,
            hit_rect: SurfaceRect {
                x: 0,
                y: shown.pane_surface.height,
                width: 4,
                height: 1,
            },
            path: Vec::new(),
        });
        state.set_pane_surface(old_surface);
        let frame = state.compose(120, 30).expect("separated panel").frame;
        let cell = |x: u16, y: u16| {
            &frame.cells[usize::from(y) * usize::from(frame.width) + usize::from(x)]
        };
        assert_eq!(cell(shown.pane_surface.x, shown.pane_surface.y).symbol, "F");
        assert_eq!(
            cell(shown.pane_surface.x, shown.pane_surface.bottom() - 1).symbol,
            "K"
        );
        assert_eq!(cell(shown.tab_bar.x, separator_y).symbol, "─");
        assert_eq!(cell(shown.tab_bar.right() - 1, separator_y).symbol, "─");
        assert_eq!(cell(shown.notes.x, separator_y).symbol, "─");
        let sidebar_separator_x = shown.sidebar.right().saturating_sub(1);
        assert_eq!(cell(sidebar_separator_x, separator_y).symbol, "│");
        let separator_fg = cell(sidebar_separator_x, separator_y).fg;
        for x in shown.tab_bar.x..shown.tab_bar.right() {
            assert_eq!(cell(x, separator_y).fg, separator_fg);
            assert_eq!(
                cell(x, separator_y).bg,
                crate::protocol::color_to_u32(ratatui::style::Color::Reset),
                "tab separator must preserve the transparent background"
            );
        }
        let junction = shown.notes_divider.x + shown.notes_divider.width / 2;
        assert_eq!(
            cell(junction, separator_y).symbol,
            match position {
                TabBarPositionConfig::Top => "┬",
                TabBarPositionConfig::Bottom => "┴",
            }
        );
        let vertical_y = match position {
            TabBarPositionConfig::Top => separator_y + 1,
            TabBarPositionConfig::Bottom => separator_y - 1,
        };
        assert_eq!(cell(junction, vertical_y).symbol, "│");
        assert_eq!(cell(junction, vertical_y).fg, separator_fg);
        assert_eq!(
            cell(junction, vertical_y).bg,
            crate::protocol::color_to_u32(ratatui::style::Color::Reset),
            "panel divider must preserve the transparent background"
        );

        let point = (shown.pane_surface.x, separator_y);
        assert!(state.hits.panes.iter().any(|hit| {
            super::super::contains(hit.inner_rect, (shown.pane_surface.x, shown.pane_surface.y))
        }));
        assert!(!state.hits.tabs.is_empty());
        assert!(state
            .hits
            .tabs
            .iter()
            .all(|(rect, _)| !super::super::contains(*rect, point)));
        assert!(state.hits.panes.iter().all(|hit| {
            !super::super::contains(hit.rect, point)
                && !super::super::contains(hit.inner_rect, point)
                && hit
                    .scrollbar_rect
                    .is_none_or(|rect| !super::super::contains(rect, point))
        }));
        assert!(state.hits.panes.iter().all(|hit| {
            hit.rect.bottom() <= shown.pane_surface.bottom()
                && hit.inner_rect.bottom() <= shown.pane_surface.bottom()
                && hit
                    .scrollbar_rect
                    .is_none_or(|rect| rect.bottom() <= shown.pane_surface.bottom())
        }));
        assert!(state
            .hits
            .pane_splits
            .iter()
            .all(|hit| { !super::super::contains(hit.hit_rect, point) }));
        assert!(!super::super::contains(state.hits.notes, point));
        assert!(!super::super::contains(state.hits.notes_divider, point));
        let pressed = state.handle_raw_events(vec![left_down(point.0, point.1)]);
        assert!(pressed.requests.is_empty());
        assert!(pressed.actions.is_empty());
        assert!(!pressed.resize);
        state.handle_raw_events(vec![left_down(shown.pane_surface.x, shown.pane_surface.y)]);
        assert!(state
            .selection
            .as_ref()
            .is_some_and(|selection| selection.pane_id == "pane_1"));
    }
}

#[test]
fn notes_separator_keeps_hidden_tabless_and_tiny_layouts_unchanged() {
    for position in [TabBarPositionConfig::Top, TabBarPositionConfig::Bottom] {
        let (mut state, _endpoints, _rx) = shell();
        state.config.tab_bar_position = position;
        state.dock_available = false;
        let hidden = state.layout(120, 30);
        state.notes.visible = true;
        let shown = state.layout(120, 30);
        assert_eq!(shown.pane_surface.height, hidden.pane_surface.height);
        state.notes.visible = false;
        assert_eq!(state.layout(120, 30), hidden);

        state.config.hide_tab_bar_when_single_tab = true;
        let tabless_hidden = state.layout(120, 30);
        state.notes.visible = true;
        let tabless_shown = state.layout(120, 30);
        assert!(tabless_shown.tab_bar.is_empty());
        assert!(!tabless_shown.notes.is_empty());
        assert_eq!(tabless_shown.pane_surface.y, tabless_hidden.pane_surface.y);
        assert_eq!(
            tabless_shown.pane_surface.height,
            tabless_hidden.pane_surface.height
        );

        state.config.hide_tab_bar_when_single_tab = false;
        state.notes.visible = false;
        let tiny_hidden = state.layout(120, 6);
        state.notes.visible = true;
        let tiny_shown = state.layout(120, 6);
        assert!(!tiny_shown.notes.is_empty());
        assert_eq!(tiny_shown.pane_surface.y, tiny_hidden.pane_surface.y);
        assert_eq!(
            tiny_shown.pane_surface.height,
            tiny_hidden.pane_surface.height
        );

        state.notes.visible = false;
        let minimum_hidden = state.layout(120, 7);
        assert_eq!(minimum_hidden.pane_surface.height, 5);
        state.notes.visible = true;
        let minimum_shown = state.layout(120, 7);
        assert_eq!(minimum_shown.pane_surface.height, 5);

        state.notes.zoom = true;
        let zoom = state.layout(120, 30);
        assert!(zoom.notes_divider.is_empty());
        assert_eq!(zoom.notes.height, hidden.pane_surface.height);
        let frame = state.compose(120, 30).expect("zoomed panel").frame;
        let y = match position {
            TabBarPositionConfig::Top => zoom.tab_bar.bottom(),
            TabBarPositionConfig::Bottom => zoom.notes.bottom(),
        };
        let index = usize::from(y) * usize::from(frame.width) + usize::from(zoom.tab_bar.x);
        assert_eq!(frame.cells[index].symbol, "─");
    }
}

#[test]
fn focused_note_edit_stays_in_panel_and_escape_returns_to_terminal() {
    let (mut state, mut endpoints, rx) = shell();
    let workspace = Scope::Workspace("ws_1".into());
    choose_notes_menu_entry(
        &mut state,
        120,
        30,
        ClientContextMenuAction::NoteOpen(NoteScopeTarget::Workspace),
    );
    state.compose(120, 30).expect("open notes frame");
    receive_note_read(&mut state, &mut endpoints, &rx, &workspace, "seed");
    let seeded = frame_rows(&state.compose(120, 30).expect("loaded notes frame").frame).join("\n");
    assert!(seeded.contains("seed"));

    let typed = state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new(" note-edit"))]);
    assert!(typed.repaint);
    assert!(typed.requests.is_empty(), "note typing leaked to terminal");
    assert!(typed.actions.is_empty());
    let edited = frame_rows(&state.compose(120, 30).expect("edited notes frame").frame).join("\n");
    assert!(edited.contains("note-edit"));
    assert!(state.notes.focused && state.notes.visible);

    let escaped = state.handle_raw_events(vec![RawInputEvent::Key(TerminalKey::new(
        KeyCode::Esc,
        KeyModifiers::NONE,
    ))]);
    assert!(escaped.repaint);
    assert!(!state.notes.focused && state.notes.visible);
    let returned = state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new("x"))]);
    assert!(
        matches!(
            returned.requests.as_slice(),
            [ClientMessage::ClientShellPaneInput { pane_id, .. }] if pane_id == "pane_1"
        ),
        "typing after escape should return to the focused terminal: {:?}",
        returned.requests
    );
    let note_text = state
        .notes
        .editor(&workspace)
        .map(|editor| editor.note_text().to_owned())
        .expect("workspace note editor");
    assert!(!note_text.contains('x'));
}

#[test]
fn single_note_close_hover_hides_panel_and_preserves_draft() {
    let (mut state, mut endpoints, rx) = shell();
    let workspace = Scope::Workspace("ws_1".into());
    let hidden_size = state.surface_size(120, 30);
    choose_notes_menu_entry(
        &mut state,
        120,
        30,
        ClientContextMenuAction::NoteOpen(NoteScopeTarget::Workspace),
    );
    state.compose(120, 30).expect("open notes");
    receive_note_read(&mut state, &mut endpoints, &rx, &workspace, "seed");
    let edited = state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new(" draft"))]);
    assert!(edited.requests.is_empty(), "note edit leaked to terminal");
    let draft = state
        .notes
        .editor(&workspace)
        .expect("loaded workspace note")
        .note_text()
        .to_owned();
    assert!(draft.contains("seed") && draft.contains("draft"));

    let frame = state.compose(120, 30).expect("single note").frame;
    let panel = state.hits.notes;
    let closes = note_view_close_points(&frame, panel);
    assert_eq!(closes.len(), 1, "single note must have one close button");
    let close = closes[0];
    assert_eq!(close.1, panel.y, "close belongs on the shared toolbar row");
    assert!(
        close.0 >= panel.right() - 4,
        "close belongs at the right edge"
    );
    let index = usize::from(close.1) * usize::from(frame.width) + usize::from(close.0);
    let original_style = (
        frame.cells[index].fg,
        frame.cells[index].bg,
        frame.cells[index].modifier,
    );
    let moved = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Moved,
        column: close.0,
        row: close.1,
        modifiers: KeyModifiers::NONE,
    })]);
    assert!(moved.repaint && moved.requests.is_empty());
    assert!(state.notes.visible && state.notes.focused);
    let hovered = state.compose(120, 30).expect("hovered close").frame;
    assert_eq!(hovered.cells[index].symbol, "×");
    assert_ne!(
        (
            hovered.cells[index].fg,
            hovered.cells[index].bg,
            hovered.cells[index].modifier,
        ),
        original_style,
        "close button must show hover feedback"
    );
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Moved,
        column: panel.x + 2,
        row: panel.y + 2,
        modifiers: KeyModifiers::NONE,
    })]);
    let unhovered = state.compose(120, 30).expect("unhovered close").frame;
    assert_eq!(
        (
            unhovered.cells[index].fg,
            unhovered.cells[index].bg,
            unhovered.cells[index].modifier,
        ),
        original_style
    );
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Moved,
        column: close.0,
        row: close.1,
        modifiers: KeyModifiers::NONE,
    })]);

    let down = state.handle_raw_events(vec![left_down(close.0, close.1)]);
    assert!(down.repaint && down.resize);
    assert!(down.requests.is_empty() && down.actions.is_empty() && down.dock_events.is_empty());
    assert!(!state.notes.visible && !state.notes.focused);
    state.compose(120, 30).expect("hidden panel");
    assert_eq!(state.surface_size(120, 30), hidden_size);
    let up = state.handle_raw_events(vec![left_up(close.0, close.1)]);
    assert!(up.requests.is_empty() && up.actions.is_empty() && up.dock_events.is_empty());
    assert!(!state.notes.visible && !state.notes.focused);
    let terminal = state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new("terminal"))]);
    assert!(matches!(
        terminal.requests.as_slice(),
        [ClientMessage::ClientShellPaneInput { pane_id, .. }] if pane_id == "pane_1"
    ));

    state.compose(120, 30).expect("terminal after close");
    choose_notes_menu_entry(
        &mut state,
        120,
        30,
        ClientContextMenuAction::NoteOpen(NoteScopeTarget::Workspace),
    );
    let reopened = state.compose(120, 30).expect("reopened note").frame;
    assert!(state.notes.visible && state.notes.focused);
    assert!(frame_rows(&reopened).join("\n").contains("draft"));
    assert_eq!(
        state
            .notes
            .editor(&workspace)
            .expect("reopened draft")
            .note_text(),
        draft
    );
}

#[test]
fn notes_split_keeps_scope_tabs_unique_and_switches_each_group_independently() {
    let (mut state, mut endpoints, rx) = shell();
    let workspace = Scope::Workspace("ws_1".into());
    let tab = Scope::Tab("tab_1".into());
    choose_notes_menu_entry(
        &mut state,
        120,
        30,
        ClientContextMenuAction::NoteOpen(NoteScopeTarget::Workspace),
    );
    receive_note_read(
        &mut state,
        &mut endpoints,
        &rx,
        &workspace,
        "WORKSPACE_MARKER",
    );
    let frame = state.compose(120, 30).expect("workspace note frame").frame;
    let notes = state.hits.notes;
    assert!(!notes.is_empty());
    let tab_tab = scope_tab_point(&frame, notes, ScopeKind::Tab);
    let target = (notes.x + 4, notes.y + notes.height.saturating_sub(3));

    let split = drag(&mut state, tab_tab, target);
    assert!(split.requests.is_empty(), "Tab drag leaked to terminal");
    state.compose(120, 30).expect("split tab frame");
    receive_note_read(&mut state, &mut endpoints, &rx, &tab, "TAB_MARKER");
    let split = state.compose(120, 30).expect("loaded split frame").frame;
    let notes = state.hits.notes;
    assert!(frame_rows(&split).join("\n").contains("WORKSPACE_MARKER"));
    assert!(frame_rows(&split).join("\n").contains("TAB_MARKER"));
    for kind in [ScopeKind::Global, ScopeKind::Workspace, ScopeKind::Tab] {
        assert_eq!(scope_tab_points(&split, notes, kind).len(), 1);
    }

    let global_tab = scope_tab_point(&split, notes, ScopeKind::Global);
    let selected = click_point(&mut state, global_tab);
    assert!(
        selected.requests.is_empty(),
        "Global tab click leaked to terminal"
    );
    receive_note_read(
        &mut state,
        &mut endpoints,
        &rx,
        &Scope::Global,
        "GLOBAL_MARKER",
    );
    let global_frame = state
        .compose(120, 30)
        .expect("selected Global group tab")
        .frame;
    assert!(frame_rows(&global_frame)
        .join("\n")
        .contains("GLOBAL_MARKER"));
    assert!(frame_rows(&global_frame).join("\n").contains("TAB_MARKER"));
    assert_eq!(
        state.note_visible_slots(),
        vec![Slot::Note(ScopeKind::Global), Slot::Note(ScopeKind::Tab)]
    );

    let workspace_tab = scope_tab_point(&global_frame, state.hits.notes, ScopeKind::Workspace);
    let selected = click_point(&mut state, workspace_tab);
    assert!(
        selected.requests.is_empty(),
        "Workspace tab click leaked to terminal"
    );
    let workspace_frame = state
        .compose(120, 30)
        .expect("switching the first group keeps Tab selected")
        .frame;
    assert!(frame_rows(&workspace_frame)
        .join("\n")
        .contains("WORKSPACE_MARKER"));
    assert!(frame_rows(&workspace_frame)
        .join("\n")
        .contains("TAB_MARKER"));
    assert_eq!(
        state.note_visible_slots(),
        vec![Slot::Note(ScopeKind::Workspace), Slot::Note(ScopeKind::Tab)]
    );
}

#[test]
fn workspace_scope_moves_between_local_tab_groups_and_merges_back_without_losing_drafts() {
    for split_right in [true, false] {
        let (mut state, mut endpoints, rx) = shell();
        let workspace = Scope::Workspace("ws_1".into());
        let global = Scope::Global;
        let tab = Scope::Tab("tab_1".into());
        choose_notes_menu_entry(
            &mut state,
            220,
            30,
            ClientContextMenuAction::NoteOpen(NoteScopeTarget::Workspace),
        );
        receive_note_read(
            &mut state,
            &mut endpoints,
            &rx,
            &workspace,
            "WORKSPACE_MARKER",
        );

        let frame = state.compose(220, 30).expect("single note group").frame;
        let panel = state.hits.notes;
        let workspace_tab = scope_tab_point(&frame, panel, ScopeKind::Workspace);
        let split_target = if split_right {
            (panel.right().saturating_sub(2), panel.y + panel.height / 2)
        } else {
            (panel.x + 2, panel.bottom().saturating_sub(3))
        };
        let split = drag(&mut state, workspace_tab, split_target);
        assert!(
            split.requests.is_empty(),
            "Workspace drag leaked to terminal"
        );
        let frame = state.compose(220, 30).expect("two local tab groups").frame;
        let panel = state.hits.notes;
        receive_pending_note_reads(
            &mut state,
            &mut endpoints,
            &rx,
            &[
                (&global, "GLOBAL_MARKER"),
                (&workspace, "WORKSPACE_MARKER"),
                (&tab, "TAB_MARKER"),
            ],
        );

        let global_tab = scope_tab_points(&frame, panel, ScopeKind::Global);
        let workspace_tabs = scope_tab_points(&frame, panel, ScopeKind::Workspace);
        let tab_tabs = scope_tab_points(&frame, panel, ScopeKind::Tab);
        assert_eq!(global_tab.len(), 1, "Global belongs to one group");
        assert_eq!(workspace_tabs.len(), 1, "Workspace belongs to one group");
        assert_eq!(tab_tabs.len(), 1, "Tab belongs to one group");
        assert_tab_bar(&frame, panel, global_tab[0].1, 0);
        assert_tab_bar(&frame, panel, workspace_tabs[0].1, 0);
        if split_right {
            let midpoint = panel.x + panel.width / 2;
            assert!(global_tab[0].0 < midpoint && tab_tabs[0].0 < midpoint);
            assert!(workspace_tabs[0].0 >= midpoint);
            assert_eq!(global_tab[0].1, workspace_tabs[0].1);
        } else {
            assert!(workspace_tabs[0].1 > global_tab[0].1);
            assert!(workspace_tabs[0].1 > tab_tabs[0].1);
        }

        let selected = click_point(&mut state, global_tab[0]);
        assert!(
            selected.requests.is_empty(),
            "Global tab click leaked to terminal"
        );
        receive_note_read_if_missing(&mut state, &mut endpoints, &rx, &global, "GLOBAL_MARKER");
        assert_eq!(
            state.note_visible_slots(),
            vec![
                Slot::Note(ScopeKind::Global),
                Slot::Note(ScopeKind::Workspace)
            ]
        );
        let edited =
            state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new(" global draft"))]);
        assert!(edited.requests.is_empty(), "Global edit leaked to terminal");

        let frame = state
            .compose(220, 30)
            .expect("Global and Workspace visible")
            .frame;
        let panel = state.hits.notes;
        let tab_tab = scope_tab_point(&frame, panel, ScopeKind::Tab);
        let selected = click_point(&mut state, tab_tab);
        assert!(selected.requests.is_empty(), "Tab click leaked to terminal");
        receive_note_read_if_missing(&mut state, &mut endpoints, &rx, &tab, "TAB_MARKER");
        assert_eq!(
            state.note_visible_slots(),
            vec![Slot::Note(ScopeKind::Tab), Slot::Note(ScopeKind::Workspace)]
        );
        let edited =
            state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new(" tab draft"))]);
        assert!(edited.requests.is_empty(), "Tab edit leaked to terminal");

        let frame = state
            .compose(220, 30)
            .expect("Tab and Workspace visible")
            .frame;
        let panel = state.hits.notes;
        let workspace_tab = scope_tab_point(&frame, panel, ScopeKind::Workspace);
        let selected = click_point(&mut state, workspace_tab);
        assert!(
            selected.requests.is_empty(),
            "Workspace click leaked to terminal"
        );
        let edited = state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new(
            " workspace draft",
        ))]);
        assert!(
            edited.requests.is_empty(),
            "Workspace edit leaked to terminal"
        );

        let frame = state
            .compose(220, 30)
            .expect("Workspace tab before merge")
            .frame;
        let panel = state.hits.notes;
        let workspace_tab = scope_tab_point(&frame, panel, ScopeKind::Workspace);
        let global_tab = scope_tab_point(&frame, panel, ScopeKind::Global);
        let merged = drag(&mut state, workspace_tab, global_tab);
        assert!(
            merged.requests.is_empty(),
            "cross-group merge leaked to terminal"
        );
        let frame = state
            .compose(220, 30)
            .expect("merged local tab group")
            .frame;
        let panel = state.hits.notes;
        assert_eq!(
            state.note_visible_slots(),
            vec![Slot::Note(ScopeKind::Workspace)],
            "the emptied group should collapse and the dragged scope should be selected"
        );
        for kind in [ScopeKind::Global, ScopeKind::Workspace, ScopeKind::Tab] {
            assert_eq!(
                scope_tab_points(&frame, panel, kind).len(),
                1,
                "{kind:?} should occur in only the remaining group"
            );
        }
        for (scope, marker, draft) in [
            (&global, "GLOBAL_MARKER", "global draft"),
            (&workspace, "WORKSPACE_MARKER", "workspace draft"),
            (&tab, "TAB_MARKER", "tab draft"),
        ] {
            let text = state
                .notes
                .editor(scope)
                .expect("note editor remains loaded after merge")
                .note_text();
            assert!(
                text.contains(marker) && text.contains(draft),
                "{scope:?}: {text:?}"
            );
        }

        let global_tab = scope_tab_point(&frame, panel, ScopeKind::Global);
        let selected = click_point(&mut state, global_tab);
        assert!(selected.requests.is_empty());
        assert_eq!(
            state.note_visible_slots(),
            vec![Slot::Note(ScopeKind::Global)]
        );
        let frame = state.compose(220, 30).expect("merged Global tab").frame;
        let tab_tab = scope_tab_point(&frame, state.hits.notes, ScopeKind::Tab);
        let selected = click_point(&mut state, tab_tab);
        assert!(selected.requests.is_empty());
        assert_eq!(state.note_visible_slots(), vec![Slot::Note(ScopeKind::Tab)]);
    }
}

#[test]
fn merging_tab_and_global_workspace_groups_keeps_scope_order_selection_and_drafts() {
    #[derive(Clone, Copy, Debug)]
    enum Merge {
        CloseTab,
        CloseGlobalWorkspace,
        DragTab,
    }

    for merge in [Merge::CloseTab, Merge::CloseGlobalWorkspace, Merge::DragTab] {
        let (mut state, mut endpoints, rx) = shell();
        let global = Scope::Global;
        let workspace = Scope::Workspace("ws_1".into());
        let tab = Scope::Tab("tab_1".into());
        state.note_open(workspace.clone());
        state.compose(120, 30).expect("workspace note");
        receive_note_read(
            &mut state,
            &mut endpoints,
            &rx,
            &workspace,
            "WORKSPACE_SEED",
        );
        let edited =
            state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new(" W_DRAFT"))]);
        assert!(edited.requests.is_empty());

        let frame = state.compose(120, 30).expect("workspace draft").frame;
        let panel = state.hits.notes;
        let tab_point = scope_tab_point(&frame, panel, ScopeKind::Tab);
        let bottom = (panel.x + 2, panel.bottom() - 3);
        assert!(drag(&mut state, tab_point, bottom).requests.is_empty());
        state.compose(120, 30).expect("split Tab");
        receive_note_read(&mut state, &mut endpoints, &rx, &tab, "TAB_SEED");
        let edited =
            state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new(" T_DRAFT"))]);
        assert!(edited.requests.is_empty());

        let frame = state.compose(120, 30).expect("tab draft").frame;
        let global_point = scope_tab_point(&frame, panel, ScopeKind::Global);
        assert!(click_point(&mut state, global_point).requests.is_empty());
        receive_note_read(&mut state, &mut endpoints, &rx, &global, "GLOBAL_SEED");
        let edited =
            state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new(" G_DRAFT"))]);
        assert!(edited.requests.is_empty());
        let frame = state.compose(120, 30).expect("global draft").frame;
        let workspace_point = scope_tab_point(&frame, panel, ScopeKind::Workspace);
        assert!(click_point(&mut state, workspace_point).requests.is_empty());

        let frame = state.compose(120, 30).expect("groups before merge").frame;
        assert_eq!(
            state.note_visible_slots(),
            vec![Slot::Note(ScopeKind::Workspace), Slot::Note(ScopeKind::Tab)]
        );
        let closes = note_view_close_points(&frame, panel);
        assert_eq!(closes.len(), 2);
        assert!(closes[0].1 < closes[1].1);
        let selected = match merge {
            Merge::CloseTab | Merge::CloseGlobalWorkspace => {
                let close = match merge {
                    Merge::CloseTab => closes[1],
                    _ => closes[0],
                };
                let down = state.handle_raw_events(vec![left_down(close.0, close.1)]);
                assert!(down.requests.is_empty() && down.actions.is_empty());
                let up = state.handle_raw_events(vec![left_up(close.0, close.1)]);
                assert!(up.requests.is_empty() && up.actions.is_empty());
                match merge {
                    Merge::CloseTab => ScopeKind::Workspace,
                    _ => ScopeKind::Tab,
                }
            }
            Merge::DragTab => {
                let tab_point = scope_tab_point(&frame, panel, ScopeKind::Tab);
                let global_point = scope_tab_point(&frame, panel, ScopeKind::Global);
                let moved = drag(&mut state, tab_point, global_point);
                assert!(moved.requests.is_empty() && moved.actions.is_empty());
                ScopeKind::Tab
            }
        };
        assert!(state.notes.visible && state.notes.focused, "{merge:?}");
        assert_eq!(
            state.note_visible_slots(),
            vec![Slot::Note(selected)],
            "{merge:?}"
        );
        let mut frame = state.compose(120, 30).expect("merged groups").frame;
        assert_scope_tab_order(&frame, panel);
        assert_eq!(note_view_close_points(&frame, panel).len(), 1);

        for (scope, kind, seed, draft) in [
            (&global, ScopeKind::Global, "GLOBAL_SEED", "G_DRAFT"),
            (
                &workspace,
                ScopeKind::Workspace,
                "WORKSPACE_SEED",
                "W_DRAFT",
            ),
            (&tab, ScopeKind::Tab, "TAB_SEED", "T_DRAFT"),
        ] {
            let point = scope_tab_point(&frame, panel, kind);
            assert!(click_point(&mut state, point).requests.is_empty());
            assert_eq!(state.note_visible_slots(), vec![Slot::Note(kind)]);
            frame = state.compose(120, 30).expect("merged draft").frame;
            let visible = frame_rows(&frame).join("\n");
            assert!(
                visible.contains(seed) && visible.contains(draft),
                "{merge:?}: {visible:?}"
            );
            let text = state
                .notes
                .editor(scope)
                .expect("retained draft")
                .note_text();
            assert!(
                text.contains(seed) && text.contains(draft),
                "{merge:?}: {text:?}"
            );
        }
    }
}

#[test]
fn notes_drag_shows_right_drop_preview_and_splits_only_on_release() {
    let (mut state, _endpoints, _rx) = shell();
    state.note_open(Scope::Workspace("ws_1".into()));
    state.compose(120, 30).expect("initial note frame");
    assert_eq!(
        state.note_visible_slots(),
        vec![Slot::Note(ScopeKind::Workspace)]
    );

    let frame = state.compose(120, 30).expect("note tabs").frame;
    let notes = state.hits.notes;
    let (tab_x, tab_y) = scope_tab_point(&frame, notes, ScopeKind::Global);
    let point = (notes.right().saturating_sub(2), notes.y + notes.height / 2);
    state.handle_raw_events(vec![left_down(tab_x, tab_y)]);
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Drag(MouseButton::Left),
        column: point.0,
        row: point.1,
        modifiers: KeyModifiers::NONE,
    })]);
    assert_eq!(
        state.note_visible_slots(),
        vec![Slot::Note(ScopeKind::Workspace)]
    );

    let preview = state.compose(120, 30).expect("visible drop preview").frame;
    assert!(
        preview.cells.iter().any(|cell| cell.symbol == "┏"),
        "dragging to the right edge should draw a landing outline"
    );
    let released = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: point.0,
        row: point.1,
        modifiers: KeyModifiers::NONE,
    })]);
    assert!(released.repaint);
    state.compose(120, 30).expect("right split after release");
    assert_eq!(
        state.note_visible_slots(),
        vec![
            Slot::Note(ScopeKind::Workspace),
            Slot::Note(ScopeKind::Global)
        ]
    );
}

#[test]
fn notes_drag_center_selects_a_scope_and_outside_release_cancels() {
    let (mut state, _endpoints, _rx) = shell();
    state.note_open(Scope::Workspace("ws_1".into()));
    state.compose(120, 30).expect("initial note frame");
    let frame = state.compose(120, 30).expect("note tabs").frame;
    let notes = state.hits.notes;
    let global = scope_tab_point(&frame, notes, ScopeKind::Global);
    let center = (notes.x + notes.width / 2, notes.y + notes.height / 2);
    drag(&mut state, global, center);
    assert_eq!(
        state.note_visible_slots(),
        vec![Slot::Note(ScopeKind::Global)]
    );

    let frame = state.compose(120, 30).expect("replaced note frame").frame;
    let notes = state.hits.notes;
    let tab = scope_tab_point(&frame, notes, ScopeKind::Tab);
    let outside = (0, notes.y + notes.height / 2);
    drag(&mut state, tab, outside);
    assert_eq!(
        state.note_visible_slots(),
        vec![Slot::Note(ScopeKind::Global)]
    );
}

#[test]
fn notes_edge_drop_wraps_existing_groups_and_collapses_only_empty_sources() {
    let (mut state, _endpoints, _rx) = shell();
    state.notes.width = 120;
    state.note_open(Scope::Workspace("ws_1".into()));
    state.compose(220, 30).expect("initial note frame");
    let mut outcome = ClientShellInput::default();
    state.note_split_to(
        SplitAxis::Columns,
        Slot::Note(ScopeKind::Global),
        &mut outcome,
    );
    state.compose(220, 30).expect("initial right split");
    assert_eq!(
        state.note_visible_slots(),
        vec![
            Slot::Note(ScopeKind::Workspace),
            Slot::Note(ScopeKind::Global)
        ]
    );

    let frame = state.compose(220, 30).expect("split note tabs").frame;
    let notes = state.hits.notes;
    let down = scope_tab_point(&frame, notes, ScopeKind::Tab);
    let bottom_edge = (notes.x + 2, notes.bottom().saturating_sub(3));
    state.handle_raw_events(vec![left_down(down.0, down.1)]);
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Drag(MouseButton::Left),
        column: bottom_edge.0,
        row: bottom_edge.1,
        modifiers: KeyModifiers::NONE,
    })]);
    assert_eq!(
        state.note_visible_slots(),
        vec![
            Slot::Note(ScopeKind::Workspace),
            Slot::Note(ScopeKind::Global)
        ]
    );
    let preview = state.compose(220, 30).expect("bottom split preview").frame;
    assert!(preview.cells.iter().any(|cell| cell.symbol == "┏"));
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: bottom_edge.0,
        row: bottom_edge.1,
        modifiers: KeyModifiers::NONE,
    })]);
    state.compose(220, 30).expect("bottom split committed");
    assert_eq!(
        state.note_visible_slots(),
        vec![
            Slot::Note(ScopeKind::Workspace),
            Slot::Note(ScopeKind::Global),
            Slot::Note(ScopeKind::Tab)
        ]
    );

    let frame = state
        .compose(220, 30)
        .expect("tabs after bottom split")
        .frame;
    let notes = state.hits.notes;
    let (global_x, global_y) = scope_tab_point(&frame, notes, ScopeKind::Global);
    let right_edge = (notes.right().saturating_sub(2), notes.y + 3);
    state.handle_raw_events(vec![left_down(global_x, global_y)]);
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Drag(MouseButton::Left),
        column: right_edge.0,
        row: right_edge.1,
        modifiers: KeyModifiers::NONE,
    })]);
    let preview = state.compose(220, 30).expect("right split preview").frame;
    assert!(preview.cells.iter().any(|cell| cell.symbol == "┏"));
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: right_edge.0,
        row: right_edge.1,
        modifiers: KeyModifiers::NONE,
    })]);
    state.compose(220, 30).expect("right split committed");
    assert_eq!(
        state.note_visible_slots(),
        vec![
            Slot::Note(ScopeKind::Workspace),
            Slot::Note(ScopeKind::Tab),
            Slot::Note(ScopeKind::Global)
        ]
    );
}

#[test]
fn workspace_right_drop_preserves_stacked_groups_and_independent_drafts() {
    let (mut state, mut endpoints, rx) = shell();
    state.notes.width = 120;
    state.note_open(Scope::Global);
    let frame = state.compose(220, 40).expect("Global").frame;
    let panel = state.hits.notes;
    let tab = scope_tab_point(&frame, panel, ScopeKind::Tab);
    let bottom = (panel.x + panel.width / 2, panel.bottom() - 2);
    assert!(drag(&mut state, tab, bottom).requests.is_empty());
    let frame = state.compose(220, 40).expect("stacked groups").frame;
    let original = scope_tab_point(&frame, panel, ScopeKind::Tab);
    let x = panel.x + panel.width / 2;
    assert!(drag(&mut state, (x, original.1 - 1), (x, original.1 + 3))
        .requests
        .is_empty());
    let frame = state.compose(220, 40).expect("resized stack").frame;
    let workspace = scope_tab_point(&frame, panel, ScopeKind::Workspace);
    let tab = scope_tab_point(&frame, panel, ScopeKind::Tab);
    assert!(tab.1 > original.1);
    assert!(drag(&mut state, workspace, tab).requests.is_empty());
    let frame = state.compose(220, 40).expect("Workspace beside Tab").frame;
    let workspace = scope_tab_point(&frame, panel, ScopeKind::Workspace);
    assert_eq!(workspace.1, tab.1);
    assert!(tab.1 > panel.y);
    let scopes = [
        (ScopeKind::Global, Scope::Global, "g-draft"),
        (ScopeKind::Tab, Scope::Tab("tab_1".into()), "t-draft"),
        (
            ScopeKind::Workspace,
            Scope::Workspace("ws_1".into()),
            "w-draft",
        ),
    ];
    receive_pending_note_reads(
        &mut state,
        &mut endpoints,
        &rx,
        &scopes.each_ref().map(|(_, scope, _)| (scope, "")),
    );

    let edge = (panel.right() - 1, panel.y + panel.height / 2);
    state.handle_raw_events(vec![
        left_down(workspace.0, workspace.1),
        RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: edge.0,
            row: edge.1,
            modifiers: KeyModifiers::NONE,
        }),
    ]);
    let preview = state.compose(220, 40).expect("full-height preview").frame;
    let corner = cell_symbol_position(&preview, panel, "┏");
    assert!(corner.1 <= panel.y + 1);
    let end = cell_symbol_position(&preview, panel, "┛");
    assert_eq!(end.0, panel.right() - 1);
    assert!(end.1 >= panel.bottom() - 2, "allow a status row");
    assert_eq!(state.note_visible_slots().len(), 2);
    assert!(state
        .handle_raw_events(vec![left_up(edge.0, edge.1)])
        .requests
        .is_empty());
    let frame = state.compose(220, 40).expect("three groups").frame;
    let global = scope_tab_point(&frame, panel, ScopeKind::Global);
    let lower = scope_tab_point(&frame, panel, ScopeKind::Tab);
    let right = scope_tab_point(&frame, panel, ScopeKind::Workspace);
    assert_eq!(lower.1, tab.1);
    assert_eq!(global.1, right.1);
    assert!(global.0 < corner.0 && lower.0 < corner.0 && right.0 >= corner.0);
    assert!(cell_label_points(&frame, panel, lower.1 - 1, "─")
        .iter()
        .all(|p| p.0 < corner.0));
    assert!(
        cell_label_points(&frame, panel, lower.1 + 2, "│").contains(&(corner.0 - 1, lower.1 + 2))
    );
    for (kind, scope, draft) in &scopes {
        let points = scope_tab_points(&frame, panel, *kind);
        assert_eq!(points.len(), 1);
        assert!(click_point(&mut state, points[0]).requests.is_empty());
        let edit = state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new(*draft))]);
        assert!(edit.requests.is_empty() && state.notes.focused);
        assert_eq!(
            state.notes.editor(scope).expect("loaded draft").note_text(),
            *draft
        );
    }
    let frame = state.compose(220, 40).expect("independent drafts").frame;
    let closes = note_view_close_points(&frame, panel);
    assert_eq!(closes.len(), 3);
    let close = closes
        .into_iter()
        .max_by_key(|point| point.0)
        .expect("right close");
    assert!(click_point(&mut state, close).requests.is_empty());
    let frame = state.compose(220, 40).expect("restored stack").frame;
    assert_eq!(note_view_close_points(&frame, panel).len(), 2);
    assert_eq!(scope_tab_point(&frame, panel, ScopeKind::Tab).1, tab.1);
    for (kind, _, draft) in &scopes {
        let frame = state.compose(220, 40).expect("merged headers").frame;
        let points = scope_tab_points(&frame, panel, *kind);
        assert_eq!(points.len(), 1);
        assert!(click_point(&mut state, points[0]).requests.is_empty());
        let frame = state.compose(220, 40).expect("reopened draft").frame;
        assert!(frame_rows(&frame).join("\n").contains(*draft));
    }
}

#[test]
fn split_note_close_buttons_remove_the_hit_view_and_consume_release() {
    let (mut state, mut endpoints, rx) = shell();
    let workspace = Scope::Workspace("ws_1".into());
    let global = Scope::Global;
    let tab = Scope::Tab("tab_1".into());

    state.note_open(workspace.clone());
    state.compose(120, 30).expect("workspace note");
    receive_note_read(
        &mut state,
        &mut endpoints,
        &rx,
        &workspace,
        "workspace seed",
    );
    let edited = state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new(
        " workspace draft",
    ))]);
    assert!(edited.requests.is_empty(), "note edit leaked to terminal");

    let frame = state.compose(120, 30).expect("workspace draft frame").frame;
    let panel = state.hits.notes;
    let global_tab = scope_tab_point(&frame, panel, ScopeKind::Global);
    let right = (panel.right().saturating_sub(2), panel.y + panel.height / 2);
    let split = drag(&mut state, global_tab, right);
    assert!(split.requests.is_empty(), "scope drag leaked to terminal");
    state.compose(120, 30).expect("right split");
    receive_note_read(&mut state, &mut endpoints, &rx, &global, "global seed");
    let edited =
        state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new(" global draft"))]);
    assert!(edited.requests.is_empty(), "note edit leaked to terminal");

    let frame = state
        .compose(120, 30)
        .expect("right split draft frame")
        .frame;
    let panel = state.hits.notes;
    let close_points = note_view_close_points(&frame, panel);
    assert_eq!(
        close_points.len(),
        2,
        "both split views draw a close target"
    );
    assert!(
        close_points[0].0 < close_points[1].0,
        "left split comes first"
    );
    assert_eq!(
        state.note_visible_slots(),
        vec![
            Slot::Note(ScopeKind::Workspace),
            Slot::Note(ScopeKind::Global)
        ]
    );

    let close_global = close_points[1];
    let down = state.handle_raw_events(vec![left_down(close_global.0, close_global.1)]);
    assert!(down.requests.is_empty(), "close press leaked to terminal");
    assert!(state.notes.visible && state.notes.focused);
    assert_eq!(
        state.note_visible_slots(),
        vec![Slot::Note(ScopeKind::Workspace)]
    );
    let up = state.handle_raw_events(vec![left_up(close_global.0, close_global.1)]);
    assert!(up.requests.is_empty(), "close release leaked to terminal");
    let global_text = state
        .notes
        .editor(&global)
        .expect("closed global draft remains loaded")
        .note_text();
    assert!(global_text.contains("global seed") && global_text.contains("global draft"));
    let workspace_text = state
        .notes
        .editor(&workspace)
        .expect("workspace draft remains loaded")
        .note_text();
    assert!(
        workspace_text.contains("workspace seed") && workspace_text.contains("workspace draft")
    );
    let frame = state.compose(120, 30).expect("workspace fills panel").frame;
    assert_eq!(note_view_close_points(&frame, state.hits.notes).len(), 1);
    assert_scope_tab_order(&frame, state.hits.notes);
    assert!(frame_rows(&frame).join("\n").contains("workspace draft"));
    for kind in [ScopeKind::Global, ScopeKind::Workspace, ScopeKind::Tab] {
        assert_eq!(
            scope_tab_points(&frame, state.hits.notes, kind).len(),
            1,
            "closing a split should return {kind:?} to the remaining group"
        );
    }

    let global_tab = scope_tab_point(&frame, state.hits.notes, ScopeKind::Global);
    let selected = click_point(&mut state, global_tab);
    assert!(
        selected.requests.is_empty(),
        "merged Global tab leaked to terminal"
    );
    let frame = state.compose(120, 30).expect("merged Global view").frame;
    assert!(frame_rows(&frame).join("\n").contains("global draft"));
    let workspace_tab = scope_tab_point(&frame, state.hits.notes, ScopeKind::Workspace);
    let selected = click_point(&mut state, workspace_tab);
    assert!(
        selected.requests.is_empty(),
        "merged Workspace tab leaked to terminal"
    );
    let frame = state
        .compose(120, 30)
        .expect("remaining Workspace view")
        .frame;
    assert!(frame_rows(&frame).join("\n").contains("workspace draft"));

    let frame = state.compose(120, 30).expect("workspace tab frame").frame;
    let panel = state.hits.notes;
    let tab_tab = scope_tab_point(&frame, panel, ScopeKind::Tab);
    let bottom = (panel.x + 2, panel.bottom().saturating_sub(3));
    let split = drag(&mut state, tab_tab, bottom);
    assert!(split.requests.is_empty(), "scope drag leaked to terminal");
    state.compose(120, 30).expect("bottom split");
    receive_note_read(&mut state, &mut endpoints, &rx, &tab, "tab seed");
    let edited = state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new(" tab draft"))]);
    assert!(edited.requests.is_empty(), "note edit leaked to terminal");

    let frame = state
        .compose(120, 30)
        .expect("bottom split draft frame")
        .frame;
    let panel = state.hits.notes;
    let close_points = note_view_close_points(&frame, panel);
    assert_eq!(
        close_points.len(),
        2,
        "both stacked views draw a close target"
    );
    assert!(
        close_points[0].1 < close_points[1].1,
        "top split comes first"
    );
    assert_eq!(
        state.note_visible_slots(),
        vec![Slot::Note(ScopeKind::Workspace), Slot::Note(ScopeKind::Tab)]
    );
    let tab_before = frame_text_position_case_insensitive(&frame, "tab draft")
        .expect("tab draft is visible in the lower view");

    let close_workspace = close_points[0];
    let down = state.handle_raw_events(vec![left_down(close_workspace.0, close_workspace.1)]);
    assert!(down.requests.is_empty(), "close press leaked to terminal");
    assert!(state.notes.visible && state.notes.focused);
    assert_eq!(state.note_visible_slots(), vec![Slot::Note(ScopeKind::Tab)]);
    let up = state.handle_raw_events(vec![left_up(close_workspace.0, close_workspace.1)]);
    assert!(up.requests.is_empty(), "close release leaked to terminal");
    let workspace_text = state
        .notes
        .editor(&workspace)
        .expect("closed workspace draft remains loaded")
        .note_text();
    assert!(
        workspace_text.contains("workspace seed") && workspace_text.contains("workspace draft")
    );
    let tab_text = state
        .notes
        .editor(&tab)
        .expect("tab draft remains loaded")
        .note_text();
    assert!(tab_text.contains("tab seed") && tab_text.contains("tab draft"));

    let frame = state.compose(120, 30).expect("tab fills panel").frame;
    assert_eq!(note_view_close_points(&frame, state.hits.notes).len(), 1);
    assert_scope_tab_order(&frame, state.hits.notes);
    assert_eq!(
        scope_tab_points(&frame, state.hits.notes, ScopeKind::Workspace).len(),
        1,
        "closing a split should return Workspace to the remaining group"
    );
    assert_eq!(
        scope_tab_points(&frame, state.hits.notes, ScopeKind::Tab).len(),
        1,
        "the remaining Tab should stay in its group"
    );
    let workspace_tab = scope_tab_point(&frame, state.hits.notes, ScopeKind::Workspace);
    let selected = click_point(&mut state, workspace_tab);
    assert!(selected.requests.is_empty());
    let workspace_frame = state.compose(120, 30).expect("merged Workspace view").frame;
    assert!(frame_rows(&workspace_frame)
        .join("\n")
        .contains("workspace draft"));
    let tab_tab = scope_tab_point(&workspace_frame, state.hits.notes, ScopeKind::Tab);
    let selected = click_point(&mut state, tab_tab);
    assert!(selected.requests.is_empty());
    let frame = state.compose(120, 30).expect("remaining Tab view").frame;
    assert!(frame_rows(&frame).join("\n").contains("tab draft"));
    let tab_after = frame_text_position_case_insensitive(&frame, "tab draft")
        .expect("tab draft remains visible after close");
    assert!(
        tab_after.1 < tab_before.1,
        "remaining tab view should expand into the main panel"
    );
}

#[test]
fn panel_toolbar_context_menu_opens_zoom_and_hide_without_leaking_clicks() {
    let (mut state, _endpoints, _rx) = shell();
    state.note_open(Scope::Global);
    for action in ["Zoom", "Zoom", "Hide panel"] {
        let frame = state.compose(220, 40).expect("panel").frame;
        let panel = state.hits.notes;
        assert_tab_bar(&frame, panel, panel.y, 0);
        let (x, y) = (panel.right() - 2, panel.y);
        let zoomed = state.notes.zoom;
        let opened = state.handle_raw_events(right_click(x, y));
        assert!(opened.repaint && opened.requests.is_empty());
        let zoom = scroll_to_note_menu_item(&mut state, 220, 40, "Zoom").expect("Zoom");
        let menu = state.compose(220, 40).expect("panel menu").frame;
        let rows = frame_rows(&menu);
        let (_, after_zoom) = rows[usize::from(zoom.1)]
            .split_once("Zoom")
            .expect("Zoom row");
        assert_eq!(after_zoom.contains('✓'), zoomed);
        let point = scroll_to_note_menu_item(&mut state, 220, 40, action).expect("panel action");
        assert!(click_point(&mut state, point).requests.is_empty());
        if action == "Zoom" {
            assert_eq!(state.notes.zoom, !zoomed);
        } else {
            assert!(!state.notes.visible);
        }
    }
}

#[test]
fn notes_center_drop_replaces_the_pane_under_the_pointer() {
    let (mut state, _endpoints, _rx) = shell();
    state.note_open(Scope::Workspace("ws_1".into()));
    state.compose(220, 30).expect("initial note frame");
    let mut outcome = ClientShellInput::default();
    state.note_split_to(
        SplitAxis::Columns,
        Slot::Note(ScopeKind::Global),
        &mut outcome,
    );
    state.compose(220, 30).expect("initial right split");

    let frame = state.compose(220, 30).expect("split note tabs").frame;
    let notes = state.hits.notes;
    let tab = scope_tab_point(&frame, notes, ScopeKind::Tab);
    let primary = (notes.x + notes.width / 4, notes.y + notes.height / 2);
    drag(&mut state, tab, primary);
    state.compose(220, 30).expect("primary pane replacement");
    assert_eq!(
        state.note_visible_slots(),
        vec![Slot::Note(ScopeKind::Tab), Slot::Note(ScopeKind::Global)]
    );

    let frame = state
        .compose(220, 30)
        .expect("tabs after primary replacement")
        .frame;
    let notes = state.hits.notes;
    let workspace = scope_tab_point(&frame, notes, ScopeKind::Workspace);
    let secondary = (notes.x + notes.width * 2 / 3, notes.y + notes.height / 2);
    drag(&mut state, workspace, secondary);
    state.compose(220, 30).expect("secondary pane replacement");
    assert_eq!(
        state.note_visible_slots(),
        vec![Slot::Note(ScopeKind::Tab), Slot::Note(ScopeKind::Workspace)]
    );
}

#[test]
fn notes_split_request_reports_when_panel_is_too_short() {
    let (mut state, _endpoints, _rx) = shell();
    state.note_open(Scope::Workspace("ws_1".into()));
    state.compose(120, 8).expect("short notes panel");

    let mut outcome = ClientShellInput::default();
    state.note_split_to(SplitAxis::Rows, Slot::Note(ScopeKind::Tab), &mut outcome);
    assert!(outcome.repaint);
    let frame = state.compose(120, 8).expect("split size feedback").frame;
    assert_eq!(
        state.note_visible_slots(),
        vec![Slot::Note(ScopeKind::Workspace)]
    );
    assert!(frame_rows(&frame).join("\n").contains("too small to split"));
}

#[test]
fn panel_can_split_open_files_and_close_views_without_closing_documents() {
    let (mut state, _endpoints, _rx) = shell();
    state.note_open(Scope::Global);
    state.notes.files.insert_document(
        &ClientEndpointId::Local,
        "a".into(),
        super::super::file_preview::FilePreview::note("a".into(), "first body".into()),
        false,
    );
    state.notes.files.insert_document(
        &ClientEndpointId::Local,
        "b".into(),
        super::super::file_preview::FilePreview::note("b".into(), "second body".into()),
        false,
    );
    state.note_select_file(0);
    let frame = state.compose(120, 30).expect("first file view").frame;
    let notes = state.hits.notes;
    let file_header = Rect::new(notes.x, notes.y, notes.width, 1);
    let (file_x, file_y) = cell_symbol_position(&frame, file_header, " b");
    let point = (notes.right().saturating_sub(2), notes.y + notes.height / 2);
    state.handle_raw_events(vec![left_down(file_x + 1, file_y)]);
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Drag(MouseButton::Left),
        column: point.0,
        row: point.1,
        modifiers: KeyModifiers::NONE,
    })]);
    assert_eq!(state.note_visible_slots(), vec![Slot::File(0)]);
    let preview = state.compose(120, 30).expect("file drop preview").frame;
    assert!(
        preview.cells.iter().any(|cell| cell.symbol == "┏"),
        "dragging an open file to the right edge should draw a landing outline"
    );
    let released = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: point.0,
        row: point.1,
        modifiers: KeyModifiers::NONE,
    })]);
    assert!(released.repaint);
    state.compose(120, 30).expect("two file views");
    assert_eq!(
        state.note_visible_slots(),
        vec![Slot::File(0), Slot::File(1)]
    );

    state.note_close_view(&mut ClientShellInput::default());
    assert!(state.notes.visible);
    assert_eq!(state.note_visible_slots(), vec![Slot::File(0)]);
    assert_eq!(state.note_file_titles().len(), 2);
    assert_eq!(
        state
            .notes
            .files
            .preview(&ClientEndpointId::Local, 1)
            .map(|preview| preview.note_text()),
        Some("second body")
    );

    state.note_close_view(&mut ClientShellInput::default());
    assert!(!state.notes.visible);
    assert!(state.note_visible_slots().is_empty());
    assert_eq!(
        state
            .notes
            .files
            .preview(&ClientEndpointId::Local, 0)
            .map(|preview| preview.note_text()),
        Some("first body")
    );
}

#[test]
fn notes_scope_header_keeps_all_tabs_and_reserves_file_room() {
    let (mut state, _endpoints, _rx) = shell();
    choose_notes_menu_entry(
        &mut state,
        120,
        30,
        ClientContextMenuAction::NoteOpen(NoteScopeTarget::Workspace),
    );
    state.notes.files.insert_document(
        &ClientEndpointId::Local,
        "a.md".into(),
        super::super::file_preview::FilePreview::note("a.md".into(), "file".into()),
        false,
    );
    state.notes.width = 36;
    let frame = state.compose(120, 30).expect("medium notes frame").frame;
    let notes = state.hits.notes;
    let rows = frame_rows(&frame);
    let global = scope_tab_points(&frame, notes, ScopeKind::Global);
    let workspace = scope_tab_points(&frame, notes, ScopeKind::Workspace);
    let tab = scope_tab_points(&frame, notes, ScopeKind::Tab);
    assert_eq!(global.len(), 1, "Global tab should be visible once");
    assert_eq!(workspace.len(), 1, "Workspace tab should be visible once");
    assert_eq!(tab.len(), 1, "Tab tab should be visible once");
    let header_y = global[0].1;
    assert_eq!(workspace[0].1, header_y);
    assert_eq!(tab[0].1, header_y);
    let controls = &rows[usize::from(header_y)];
    assert!(
        controls.contains("a.md"),
        "file tab not reachable: {controls:?}"
    );
    assert_tab_bar(&frame, notes, header_y, 1);

    state.notes.width = 30;
    let frame = state.compose(120, 30).expect("compact notes frame").frame;
    let notes = state.hits.notes;
    let rows = frame_rows(&frame);
    let global = scope_tab_points(&frame, notes, ScopeKind::Global);
    let workspace = scope_tab_points(&frame, notes, ScopeKind::Workspace);
    let tab = scope_tab_points(&frame, notes, ScopeKind::Tab);
    assert_eq!(global.len(), 1, "Global tab should be visible once");
    assert_eq!(workspace.len(), 1, "Workspace tab should be visible once");
    assert_eq!(tab.len(), 1, "Tab tab should be visible once");
    let header_y = global[0].1;
    assert_eq!(workspace[0].1, header_y);
    assert_eq!(tab[0].1, header_y);
    let controls = &rows[usize::from(header_y)];
    assert!(
        controls.contains("a.md"),
        "file tab not reachable: {controls:?}"
    );
    assert_tab_bar(&frame, notes, header_y, 1);

    state.notes.width = 24;
    let frame = state.compose(120, 30).expect("tight notes frame").frame;
    let notes = state.hits.notes;
    let rows = frame_rows(&frame);
    let controls = &rows[usize::from(notes.y)];
    state.handle_raw_events(right_click(notes.right() - 1, notes.y));
    let header = controls
        .chars()
        .skip(usize::from(notes.x))
        .take(usize::from(notes.width))
        .collect::<String>();
    for (short, full, entry) in [
        ("G", "Global", "Open Global"),
        ("W", "Workspace", "Open Workspace"),
        ("T", "Tab", "Open Tab"),
        ("a.md", "a.md", "File: a.md"),
    ] {
        assert!(
            header.contains(full)
                || header.contains(short)
                || scroll_to_note_menu_item(&mut state, 120, 30, entry).is_some(),
            "{full} missing from both header and overflow: {header:?}"
        );
    }
}

#[test]
fn notes_scope_tabs_use_scope_colors_and_readable_selection() {
    let (mut state, _endpoints, _rx) = shell();
    choose_notes_menu_entry(
        &mut state,
        120,
        30,
        ClientContextMenuAction::NoteOpen(NoteScopeTarget::Workspace),
    );
    let frame = state.compose(120, 30).expect("notes frame").frame;
    let notes = state.hits.notes;
    let (workspace_x, workspace_y) = scope_tab_point(&frame, notes, ScopeKind::Workspace);
    let palette = state.config.palette.clone();
    let workspace_color = super::super::space_colors::accent_color(
        super::super::space_colors::accent_index(&ClientEndpointId::Local, "ws_1"),
    );
    let selected_workspace_ink = super::super::space_colors::protect_foreground(
        palette.accent_foreground(),
        Some(workspace_color),
        4.5,
    );
    fn cell(frame: &FrameData, x: u16, y: u16) -> &crate::protocol::CellData {
        &frame.cells[usize::from(y) * usize::from(frame.width) + usize::from(x)]
    }
    assert_eq!(
        cell(&frame, workspace_x, workspace_y).bg,
        crate::protocol::color_to_u32(workspace_color)
    );
    assert_eq!(
        cell(&frame, workspace_x, workspace_y).fg,
        crate::protocol::color_to_u32(selected_workspace_ink)
    );
    let (global_x, global_y) = scope_tab_point(&frame, notes, ScopeKind::Global);
    state.handle_raw_events(vec![
        left_down(global_x, global_y),
        RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: global_x,
            row: global_y,
            modifiers: KeyModifiers::NONE,
        }),
    ]);
    let frame = state.compose(120, 30).expect("selected global frame").frame;
    let notes = state.hits.notes;
    let (global_x, global_y) = scope_tab_point(&frame, notes, ScopeKind::Global);
    let (workspace_x, workspace_y) = scope_tab_point(&frame, notes, ScopeKind::Workspace);
    let (tab_x, tab_y) = scope_tab_point(&frame, notes, ScopeKind::Tab);
    assert_eq!(
        cell(&frame, global_x, global_y).fg,
        crate::protocol::color_to_u32(palette.accent_foreground())
    );
    assert_eq!(
        cell(&frame, global_x, global_y).bg,
        crate::protocol::color_to_u32(palette.accent)
    );
    let workspace_ink = super::super::space_colors::protect_foreground(
        super::super::space_colors::accent_color(super::super::space_colors::accent_index(
            &ClientEndpointId::Local,
            "ws_1",
        )),
        Some(palette.surface0),
        3.0,
    );
    assert_eq!(
        cell(&frame, workspace_x, workspace_y).fg,
        crate::protocol::color_to_u32(workspace_ink)
    );
    assert_eq!(
        cell(&frame, workspace_x, workspace_y).bg,
        crate::protocol::color_to_u32(palette.surface0)
    );
    let tab_ink = super::super::space_colors::protect_foreground(
        palette.overlay1,
        Some(palette.surface0),
        3.0,
    );
    assert_eq!(
        cell(&frame, tab_x, tab_y).fg,
        crate::protocol::color_to_u32(tab_ink)
    );
    assert_eq!(
        cell(&frame, tab_x, tab_y).bg,
        crate::protocol::color_to_u32(palette.surface0)
    );

    let moved = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Moved,
        column: tab_x,
        row: tab_y,
        modifiers: KeyModifiers::NONE,
    })]);
    assert!(moved.repaint && moved.requests.is_empty());
    let hovered = state.compose(120, 30).expect("hovered tab").frame;
    assert_ne!(
        cell(&hovered, tab_x, tab_y).bg,
        cell(&frame, tab_x, tab_y).bg
    );
    state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Moved,
        column: notes.x + 2,
        row: notes.y + 2,
        modifiers: KeyModifiers::NONE,
    })]);
    let restored = state.compose(120, 30).expect("unhovered tab").frame;
    assert_eq!(cell(&restored, tab_x, tab_y), cell(&frame, tab_x, tab_y));

    state.handle_raw_events(vec![
        left_down(tab_x, tab_y),
        RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: tab_x,
            row: tab_y,
            modifiers: KeyModifiers::NONE,
        }),
    ]);
    let selected_tab = state.compose(120, 30).expect("selected tab").frame;
    let (tab_x, tab_y) = scope_tab_point(&selected_tab, state.hits.notes, ScopeKind::Tab);
    assert_eq!(
        cell(&selected_tab, tab_x, tab_y).bg,
        crate::protocol::color_to_u32(palette.accent)
    );
}

#[test]
fn notes_panel_header_and_live_preview_preserve_body_and_undo_history() {
    let (mut state, mut endpoints, rx) = shell();
    let workspace = Scope::Workspace("ws_1".into());
    let original = "# Panel heading\nbody text";
    choose_notes_menu_entry(
        &mut state,
        120,
        30,
        ClientContextMenuAction::NoteOpen(NoteScopeTarget::Workspace),
    );
    state.notes.width = 56;
    state.compose(120, 30).expect("normal-width notes frame");
    receive_note_read(&mut state, &mut endpoints, &rx, &workspace, original);

    let frame = state.compose(120, 30).expect("loaded notes frame").frame;
    let panel = state.hits.notes;
    let rows = frame_rows(&frame);
    let panel_row = |row: u16| {
        rows[usize::from(row)]
            .chars()
            .skip(usize::from(panel.x))
            .take(usize::from(panel.width))
            .collect::<String>()
    };
    let (_, controls_y) = scope_tab_point(&frame, panel, ScopeKind::Global);
    let (_, document_y) = cell_symbol_position(&frame, panel, "# Panel heading");
    assert_eq!(
        document_y,
        controls_y + 1,
        "document should begin immediately below the shared toolbar"
    );
    let controls = panel_row(controls_y);
    assert_tab_bar(&frame, panel, controls_y, 0);
    for control in [
        " Global ",
        " Workspace ",
        " Tab ",
        "↶",
        "↷",
        "Saved",
        "⌕",
        "×",
    ] {
        assert!(
            controls.contains(control),
            "missing toolbar control {control:?}: {controls:?}"
        );
    }
    assert_eq!(controls.matches("Saved").count(), 1);
    assert!(!panel_row(document_y).contains("Workspace"));
    let footer = panel_row(panel.bottom() - 1);
    assert!(
        footer.contains("Ln ") && footer.contains("Col "),
        "{footer:?}"
    );
    assert!(!footer.contains("Saved"));

    state.handle_raw_events(vec![
        RawInputEvent::Key(TerminalKey::new(KeyCode::Down, KeyModifiers::NONE)),
        RawInputEvent::Key(TerminalKey::new(KeyCode::End, KeyModifiers::NONE)),
    ]);
    let typed = state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new(" updated"))]);
    assert!(typed.repaint && typed.requests.is_empty());
    let edited = "# Panel heading\nbody text updated";
    assert_eq!(
        state
            .notes
            .editor(&workspace)
            .expect("workspace note")
            .note_text(),
        edited
    );

    let frame = state.compose(120, 30).expect("edited notes frame").frame;
    let (editing_x, editing_y) = cell_symbol_position(&frame, panel, "Editing ▾");
    state.handle_raw_events(vec![left_down(editing_x, editing_y)]);
    let menu = state.compose(120, 30).expect("Live Preview menu").frame;
    let (read_x, read_y) = cell_symbol_position(&menu, panel, "Read only");
    let (mode_x, mode_y) = cell_symbol_position(&menu, panel, "Editing");
    let (live_x, live_y) = cell_symbol_position(&menu, panel, "Live Preview");
    assert_eq!((read_x, mode_x, live_x), (read_x, read_x, read_x));
    assert_eq!((mode_y, live_y), (read_y + 1, read_y + 2));
    assert!(!frame_rows(&menu).join("\n").contains("Editing mode"));
    state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new("search"))]);
    let menu = state.compose(120, 30).expect("unfiltered mode menu").frame;
    for option in ["Read only", "Editing", "Live Preview"] {
        assert!(frame_rows(&menu).iter().any(|row| row.contains(option)));
    }
    assert_eq!(
        state.notes.editor(&workspace).expect("note").note_text(),
        edited
    );
    state.handle_raw_events(vec![left_down(live_x, live_y)]);

    let live = state.compose(120, 30).expect("live preview frame").frame;
    let rendered = frame_rows(&live).join("\n");
    assert!(
        rendered.contains("Panel heading"),
        "heading should render in Live Preview"
    );
    assert!(
        !rendered.contains("# Panel heading"),
        "Live Preview should hide the heading marker"
    );
    assert_eq!(
        state
            .notes
            .editor(&workspace)
            .expect("workspace note")
            .note_text(),
        edited,
        "changing the view must preserve note text"
    );

    let undone = state.handle_raw_events(vec![RawInputEvent::Key(TerminalKey::new(
        KeyCode::Char('z'),
        KeyModifiers::CONTROL,
    ))]);
    assert!(undone.repaint);
    assert_eq!(
        state
            .notes
            .editor(&workspace)
            .expect("workspace note")
            .note_text(),
        original,
        "undo history must survive the Live Preview toggle"
    );
    state.handle_raw_events(vec![RawInputEvent::Key(TerminalKey::new(
        KeyCode::Char('y'),
        KeyModifiers::CONTROL,
    ))]);
    assert_eq!(
        state
            .notes
            .editor(&workspace)
            .expect("workspace note")
            .note_text(),
        edited,
        "redo history must survive the Live Preview toggle"
    );
}

#[test]
fn notes_toolbar_actions_share_one_row_and_follow_save_receipts() {
    let (mut state, mut endpoints, rx) = shell();
    let scope = Scope::Workspace("ws_1".into());
    choose_notes_menu_entry(
        &mut state,
        120,
        30,
        ClientContextMenuAction::NoteOpen(NoteScopeTarget::Workspace),
    );
    state.notes.width = 56;
    state.compose(120, 30).expect("notes panel");
    receive_note_read(&mut state, &mut endpoints, &rx, &scope, "seed");
    state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new(" draft"))]);
    let draft = state
        .notes
        .editor(&scope)
        .expect("note")
        .note_text()
        .to_owned();
    assert_ne!(draft, "seed");

    let frame = state.compose(120, 30).expect("dirty toolbar").frame;
    let panel = state.hits.notes;
    let toolbar = Rect::new(panel.x, panel.y, panel.width, 1);
    let position = |label| cell_symbol_position(&frame, toolbar, label);
    let positions = ["Global", "Workspace", "Tab", "↶", "↷", "Save", "⌕", "×"].map(position);
    assert!(positions.windows(2).all(|pair| pair[0].0 < pair[1].0));
    assert!(positions.iter().all(|point| point.1 == panel.y));

    assert!(click_point(&mut state, position("↶")).requests.is_empty());
    assert_eq!(
        state.notes.editor(&scope).expect("note").note_text(),
        "seed"
    );
    let frame = state.compose(120, 30).expect("undone toolbar").frame;
    let redo = cell_symbol_position(&frame, toolbar, "↷");
    assert!(click_point(&mut state, redo).requests.is_empty());
    assert_eq!(state.notes.editor(&scope).expect("note").note_text(), draft);

    let frame = state.compose(120, 30).expect("redone toolbar").frame;
    let save = cell_symbol_position(&frame, toolbar, "Save");
    assert!(click_point(&mut state, save).requests.is_empty());
    let frame = state.compose(120, 30).expect("saving toolbar").frame;
    assert_eq!(cell_symbol_position(&frame, toolbar, "Saving…").1, panel.y);
    let _ = state.notes_pump(&mut endpoints, Instant::now());
    let request = rx.try_recv().expect("toolbar save request");
    let FilesAction::Notes(Command::Write(mut saved)) = request.action else {
        panic!("expected a note write");
    };
    assert_eq!(saved.scope, scope);
    assert_eq!(saved.text, draft);
    saved.version += 1;
    state.notes_receive(
        &ClientEndpointId::Local,
        7,
        request.id,
        Ok(Payload::Notes(Reply::Current(saved))),
    );
    let frame = state.compose(120, 30).expect("saved toolbar").frame;
    assert_eq!(cell_symbol_position(&frame, toolbar, "Saved").1, panel.y);
    let find = cell_symbol_position(&frame, toolbar, "⌕");
    assert!(click_point(&mut state, find).requests.is_empty());
    let frame = state.compose(120, 30).expect("search prompt").frame;
    assert!(frame_rows(&frame).iter().any(|row| row.contains("Find…")));
    state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new("seed"))]);
    assert_eq!(state.notes.editor(&scope).expect("note").note_text(), draft);
    state.handle_raw_events(vec![RawInputEvent::Key(TerminalKey::new(
        KeyCode::Esc,
        KeyModifiers::NONE,
    ))]);
    let frame = state.compose(120, 30).expect("toolbar after search").frame;
    let close = cell_symbol_position(&frame, toolbar, "×");
    assert!(click_point(&mut state, close).requests.is_empty());
    assert!(!state.notes.visible);
    assert_eq!(state.notes.editor(&scope).expect("note").note_text(), draft);
}

#[test]
fn narrow_notes_panel_overflow_menu_reaches_actions() {
    let (mut state, mut endpoints, rx) = shell();
    state.compose(70, 20).expect("narrow shell");
    choose_notes_menu_entry(
        &mut state,
        70,
        20,
        ClientContextMenuAction::NoteOpen(NoteScopeTarget::Workspace),
    );
    state.notes.width = MIN_NOTES_WIDTH;
    state.compose(70, 20).expect("narrow notes frame");
    receive_note_read(
        &mut state,
        &mut endpoints,
        &rx,
        &Scope::Workspace("ws_1".into()),
        "seed",
    );
    state.compose(70, 20).expect("loaded narrow notes frame");
    let typed = state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new("draft"))]);
    assert!(typed.repaint && typed.requests.is_empty());

    let frame = state.compose(70, 20).expect("narrow edited frame").frame;
    let notes = state.hits.notes;
    assert!(notes.width > 0);
    assert!(state.surface_size(70, 20).cols >= MIN_NOTES_MAIN_WIDTH);
    assert_tab_bar(&frame, notes, notes.y, 0);
    let footer = Rect::new(notes.x, notes.bottom() - 1, notes.width, 1);
    assert!(
        cell_symbol_position(&frame, footer, "Ln").0
            < cell_symbol_position(&frame, footer, "Col").0
    );
    let (x, y) = (notes.right() - 1, notes.y);
    let opened = state.handle_raw_events(right_click(x, y));
    assert!(opened.repaint && opened.requests.is_empty());
    for label in ["Copy", "Insert", "Transfer", "Trash"] {
        assert!(
            scroll_to_note_menu_item(&mut state, 70, 20, label).is_some(),
            "missing {label}"
        );
    }
    let undo = scroll_to_note_menu_item(&mut state, 70, 20, "Undo").expect("Undo");
    assert!(click_point(&mut state, undo).requests.is_empty());
    assert_eq!(
        state
            .notes
            .editor(&Scope::Workspace("ws_1".into()))
            .expect("editor")
            .note_text(),
        "seed"
    );
    state.compose(70, 20).expect("after undo");
    state.handle_raw_events(right_click(x, y));
    let redo = scroll_to_note_menu_item(&mut state, 70, 20, "Redo").expect("Redo");
    assert!(click_point(&mut state, redo).requests.is_empty());
    assert!(state
        .notes
        .editor(&Scope::Workspace("ws_1".into()))
        .expect("editor")
        .note_text()
        .contains("draft"));
    let frame = state.compose(70, 20).expect("editor toolbar frame").frame;
    let editor_area = notes;
    let (editor_more_x, editor_more_y) = cell_symbol_position(&frame, editor_area, "⋯");
    state.handle_raw_events(vec![
        left_down(editor_more_x, editor_more_y),
        RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: editor_more_x,
            row: editor_more_y,
            modifiers: KeyModifiers::NONE,
        }),
    ]);
    let (find_x, find_y) = scroll_to_note_menu_item(&mut state, 70, 20, "Find")
        .expect("Find action in the editor overflow menu");
    state.handle_raw_events(vec![
        left_down(find_x, find_y),
        RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: find_x,
            row: find_y,
            modifiers: KeyModifiers::NONE,
        }),
    ]);
    let before_find = state
        .notes
        .editor(&Scope::Workspace("ws_1".into()))
        .expect("editor")
        .note_text()
        .to_owned();
    let searched = state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new("needle"))]);
    assert!(searched.requests.is_empty());
    assert_eq!(
        state
            .notes
            .editor(&Scope::Workspace("ws_1".into()))
            .expect("editor")
            .note_text(),
        before_find
    );
    state.handle_raw_events(vec![RawInputEvent::Key(TerminalKey::new(
        KeyCode::Esc,
        KeyModifiers::NONE,
    ))]);
    let frame = state.compose(70, 20).expect("editor after find").frame;
    let editor_area = notes;
    let (editor_more_x, editor_more_y) = cell_symbol_position(&frame, editor_area, "⋯");
    state.handle_raw_events(vec![
        left_down(editor_more_x, editor_more_y),
        RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: editor_more_x,
            row: editor_more_y,
            modifiers: KeyModifiers::NONE,
        }),
    ]);
    let (save_x, save_y) = scroll_to_note_menu_item(&mut state, 70, 20, "Save")
        .expect("Save action in the editor overflow menu");
    let saved = state.handle_raw_events(vec![
        left_down(save_x, save_y),
        RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: save_x,
            row: save_y,
            modifiers: KeyModifiers::NONE,
        }),
    ]);
    assert!(saved.repaint);
    assert_eq!(state.notes.status, "Saving…");
}

#[test]
fn notes_divider_hover_and_drag_respect_grab_position_and_available_space() {
    let (mut state, _endpoints, _rx) = shell();
    state.config.preview_transparent = Some(true);
    state.config.palette.sidebar_bg = ratatui::style::Color::Reset;
    state.config.palette.surface_dim = ratatui::style::Color::Rgb(80, 80, 80);
    state.config.palette.accent = ratatui::style::Color::Rgb(240, 80, 80);
    state.compose(220, 30).expect("wide shell");
    choose_notes_menu_entry(
        &mut state,
        220,
        30,
        ClientContextMenuAction::NoteOpen(NoteScopeTarget::Workspace),
    );
    let frame = state.compose(220, 30).expect("panel frame").frame;
    let divider = state.hits.notes_divider;
    assert_eq!(divider.width, NOTES_DIVIDER_WIDTH);
    assert_eq!(divider.right(), state.hits.notes.x);
    let x = divider.x + divider.width / 2;
    let y = divider.y + divider.height / 2;
    let rest = &frame.cells[usize::from(y) * usize::from(frame.width) + usize::from(x)];
    assert_eq!(rest.symbol, "│");
    let rest_fg = rest.fg;
    let rest_bg = rest.bg;
    assert_eq!(
        rest_bg,
        crate::protocol::color_to_u32(ratatui::style::Color::Reset)
    );
    for grip_y in divider.y..divider.bottom() {
        for grip_x in divider.x..divider.right() {
            let grip =
                &frame.cells[usize::from(grip_y) * usize::from(frame.width) + usize::from(grip_x)];
            assert_eq!(
                grip.bg, rest_bg,
                "the grip must not paint a background band"
            );
        }
    }
    let hover = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Moved,
        column: x,
        row: y,
        modifiers: KeyModifiers::NONE,
    })]);
    assert!(hover.repaint);
    let hovered = state.compose(220, 30).expect("hovered divider").frame;
    let cell = &hovered.cells[usize::from(y) * usize::from(hovered.width) + usize::from(x)];
    assert_eq!(cell.symbol, "│");
    assert_ne!(cell.fg, rest_fg);
    assert_eq!(cell.bg, rest_bg);
    for grip_y in divider.y..divider.bottom() {
        for grip_x in divider.x..divider.right() {
            let index = usize::from(grip_y) * usize::from(frame.width) + usize::from(grip_x);
            let before = &frame.cells[index];
            let after = &hovered.cells[index];
            assert_eq!(after.bg, before.bg);
            assert_eq!(after.symbol, before.symbol);
            if grip_x == x {
                assert_ne!(after.fg, before.fg);
            } else {
                assert_eq!(after.fg, before.fg);
            }
        }
    }
    let tab_bar = state.layout(220, 30).tab_bar;
    let tab_separator_y = tab_bar.bottom();
    for tab_x in tab_bar.x..tab_bar.right() {
        let index = usize::from(tab_separator_y) * usize::from(hovered.width) + usize::from(tab_x);
        let before = &frame.cells[index];
        let after = &hovered.cells[index];
        assert_eq!(after.symbol, before.symbol);
        assert_eq!(after.bg, rest_bg);
        assert_eq!(before.fg, rest_fg);
        assert_eq!(
            after.fg, before.fg,
            "hover must not recolor the tab separator"
        );
    }

    for offset in 0..NOTES_DIVIDER_WIDTH {
        state.compose(220, 30).expect("current divider");
        let divider = state.hits.notes_divider;
        let before = state.layout(220, 30).notes.width;
        let pressed = state.handle_raw_events(vec![left_down(divider.x + offset, y)]);
        assert!(!pressed.resize, "pressing a grip must not jump");
        let moved = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: divider.x + offset - 2,
            row: y,
            modifiers: KeyModifiers::NONE,
        })]);
        assert!(moved.resize);
        assert_eq!(state.layout(220, 30).notes.width, before + 2);
        let dragged = state.compose(220, 30).expect("dragged divider").frame;
        let current_divider = state.hits.notes_divider;
        let current_x = current_divider.x + current_divider.width / 2;
        let current_index = usize::from(y) * usize::from(dragged.width) + usize::from(current_x);
        let current = &dragged.cells[current_index];
        assert_eq!(current.symbol, "│");
        assert_ne!(current.fg, rest_fg);
        assert_eq!(current.bg, rest_bg);
        state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: divider.x + offset - 2,
            row: y,
            modifiers: KeyModifiers::NONE,
        })]);
    }

    state.compose(220, 30).expect("divider after small drags");
    let divider = state.hits.notes_divider;
    let result = drag(&mut state, (divider.x, y), (0, y));
    let layout = state.layout(220, 30);
    assert!(result.resize);
    assert!(layout.notes.width > 80);
    assert!(layout.pane_surface.width >= MIN_NOTES_MAIN_WIDTH);
}

#[test]
fn open_panel_menu_consumes_divider_press_before_resize() {
    let (mut state, _endpoints, _rx) = shell();
    choose_notes_menu_entry(
        &mut state,
        120,
        30,
        ClientContextMenuAction::NoteOpen(NoteScopeTarget::Workspace),
    );
    state.notes.width = MIN_NOTES_WIDTH;
    let frame = state.compose(120, 30).expect("compact panel").frame;
    let (x, y) = scope_tab_point(&frame, state.hits.notes, ScopeKind::Workspace);
    state.handle_raw_events(right_click(x, y));
    assert!(scroll_to_note_menu_item(&mut state, 120, 30, "Zoom").is_some());
    let divider = state.hits.notes_divider;
    let width = state.layout(120, 30).notes.width;
    let dismissed = state.handle_raw_events(vec![
        left_down(divider.x + 1, divider.y),
        RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: divider.x + 1,
            row: divider.y,
            modifiers: KeyModifiers::NONE,
        }),
    ]);
    assert!(!dismissed.resize);
    assert!(dismissed.requests.is_empty());
    assert_eq!(state.layout(120, 30).notes.width, width);
}

#[test]
fn notes_editor_release_crossing_divider_reaches_the_editor() {
    let (mut state, mut endpoints, rx) = shell();
    let scope = Scope::Workspace("ws_1".into());
    choose_notes_menu_entry(
        &mut state,
        120,
        30,
        ClientContextMenuAction::NoteOpen(NoteScopeTarget::Workspace),
    );
    state.compose(120, 30).expect("panel frame");
    receive_note_read(&mut state, &mut endpoints, &rx, &scope, "editable text");
    let frame = state.compose(120, 30).expect("loaded note").frame;
    let (text_x, text_y) = cell_symbol_position(&frame, state.hits.notes, "editable text");
    state.handle_raw_events(vec![left_down(text_x + 2, text_y)]);
    assert!(state
        .notes
        .editor(&scope)
        .is_some_and(|editor| editor.captured()));
    let divider = state.hits.notes_divider;
    let released = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: divider.x + 1,
        row: text_y,
        modifiers: KeyModifiers::NONE,
    })]);
    assert!(released.requests.is_empty());
    assert!(!state
        .notes
        .editor(&scope)
        .is_some_and(|editor| editor.captured()));
}

#[test]
fn panel_file_release_crossing_divider_reaches_the_editor() {
    let (mut state, _endpoints, _rx) = shell();
    let file_index = state.notes.files.insert_document(
        &ClientEndpointId::Local,
        "sample.md".into(),
        super::super::file_preview::FilePreview::note("sample.md".into(), "file content".into()),
        false,
    );
    state.note_select_file(file_index);
    let frame = state.compose(120, 30).expect("file panel").frame;
    let (text_x, text_y) = cell_symbol_position(&frame, state.hits.notes, "file content");
    state.handle_raw_events(vec![left_down(text_x + 2, text_y)]);
    assert!(state
        .notes
        .files
        .preview(&ClientEndpointId::Local, file_index)
        .is_some_and(|editor| editor.captured()));
    let divider = state.hits.notes_divider;
    let released = state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: divider.x + 1,
        row: text_y,
        modifiers: KeyModifiers::NONE,
    })]);
    assert!(released.requests.is_empty());
    assert!(!state
        .notes
        .files
        .preview(&ClientEndpointId::Local, file_index)
        .is_some_and(|editor| editor.captured()));
}

#[test]
fn editing_after_a_saved_note_reports_unsaved_changes() {
    let (mut state, mut endpoints, rx) = shell();
    let scope = Scope::Workspace("ws_1".into());
    choose_notes_menu_entry(
        &mut state,
        120,
        30,
        ClientContextMenuAction::NoteOpen(NoteScopeTarget::Workspace),
    );
    state.compose(120, 30).expect("panel frame");
    receive_note_read(&mut state, &mut endpoints, &rx, &scope, "seed");
    state.notes.status = "Saved".into();
    state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new(" draft"))]);
    let frame = state.compose(120, 30).expect("dirty note").frame;
    let text = frame_rows(&frame).join("\n");
    assert!(text.contains("Save"));
    assert!(!text.contains("Unsaved changes"));
    assert!(!text.contains("Saved"));
}

#[test]
fn note_save_receipts_update_editor_dirty_state_without_losing_later_edits() {
    let (mut state, mut endpoints, rx) = shell();
    let scope = Scope::Workspace("ws_1".into());
    choose_notes_menu_entry(
        &mut state,
        120,
        30,
        ClientContextMenuAction::NoteOpen(NoteScopeTarget::Workspace),
    );
    state.compose(120, 30).expect("panel frame");
    receive_note_read(&mut state, &mut endpoints, &rx, &scope, "seed");
    state.compose(120, 30).expect("loaded note");
    state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new(" first"))]);
    state.handle_raw_events(vec![RawInputEvent::Key(TerminalKey::new(
        KeyCode::Char('s'),
        KeyModifiers::CONTROL,
    ))]);
    let _ = state.notes_pump(&mut endpoints, Instant::now());
    let request = rx.try_recv().expect("note write");
    let FilesAction::Notes(Command::Write(mut saved)) = request.action else {
        panic!("expected a note write");
    };
    saved.version += 1;
    state.notes_receive(
        &ClientEndpointId::Local,
        7,
        request.id,
        Ok(Payload::Notes(Reply::Current(saved.clone()))),
    );
    assert_eq!(state.notes.status, "Saved");
    assert!(!state.notes.editor(&scope).expect("editor").dirty());

    state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new(" second"))]);
    state.handle_raw_events(vec![RawInputEvent::Key(TerminalKey::new(
        KeyCode::Char('s'),
        KeyModifiers::CONTROL,
    ))]);
    let _ = state.notes_pump(&mut endpoints, Instant::now());
    let request = rx.try_recv().expect("second note write");
    let FilesAction::Notes(Command::Write(mut in_flight)) = request.action else {
        panic!("expected a second note write");
    };
    state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new(" later"))]);
    let draft = state
        .notes
        .editor(&scope)
        .expect("editor")
        .note_text()
        .to_owned();
    in_flight.version += 1;
    state.notes_receive(
        &ClientEndpointId::Local,
        7,
        request.id,
        Ok(Payload::Notes(Reply::Current(in_flight.clone()))),
    );
    let editor = state.notes.editor(&scope).expect("editor");
    assert_eq!(editor.note_text(), draft);
    assert!(editor.dirty());
    assert_eq!(state.notes.status, "Unsaved changes");

    state.handle_raw_events(vec![RawInputEvent::Key(TerminalKey::new(
        KeyCode::Char('z'),
        KeyModifiers::CONTROL,
    ))]);
    let editor = state.notes.editor(&scope).expect("editor");
    assert_eq!(editor.note_text(), in_flight.text);
    assert!(!editor.dirty());
}

#[test]
fn reverting_while_a_note_write_is_in_flight_does_not_report_saved() {
    let (mut state, mut endpoints, rx) = shell();
    let scope = Scope::Workspace("ws_1".into());
    choose_notes_menu_entry(
        &mut state,
        120,
        30,
        ClientContextMenuAction::NoteOpen(NoteScopeTarget::Workspace),
    );
    state.compose(120, 30).expect("panel frame");
    receive_note_read(&mut state, &mut endpoints, &rx, &scope, "seed");
    state.compose(120, 30).expect("loaded note");
    state.handle_raw_events(vec![RawInputEvent::Text(TextCommit::new(" change"))]);
    state.handle_raw_events(vec![RawInputEvent::Key(TerminalKey::new(
        KeyCode::Char('s'),
        KeyModifiers::CONTROL,
    ))]);
    let _ = state.notes_pump(&mut endpoints, Instant::now());
    let request = rx.try_recv().expect("note write");
    let FilesAction::Notes(Command::Write(mut saved)) = request.action else {
        panic!("expected a note write");
    };
    state.handle_raw_events(vec![RawInputEvent::Key(TerminalKey::new(
        KeyCode::Char('z'),
        KeyModifiers::CONTROL,
    ))]);
    state.handle_raw_events(vec![RawInputEvent::Key(TerminalKey::new(
        KeyCode::Char('s'),
        KeyModifiers::CONTROL,
    ))]);
    assert_eq!(state.notes.status, "Saving…");
    assert!(
        state.notes_dirty(),
        "an in-flight write can still change the saved baseline"
    );
    saved.version += 1;
    state.notes_receive(
        &ClientEndpointId::Local,
        7,
        request.id,
        Ok(Payload::Notes(Reply::Current(saved))),
    );
    let editor = state.notes.editor(&scope).expect("editor");
    assert_eq!(editor.note_text(), "seed");
    assert!(editor.dirty());
    assert_eq!(state.notes.status, "Unsaved changes");
}

#[test]
fn narrow_panel_overflow_reaches_hidden_file_tabs_by_mouse() {
    let (mut state, mut endpoints, rx) = shell();
    let scope = Scope::Workspace("ws_1".into());
    state.compose(70, 14).expect("compact shell");
    choose_notes_menu_entry(
        &mut state,
        70,
        14,
        ClientContextMenuAction::NoteOpen(NoteScopeTarget::Workspace),
    );
    state.compose(70, 14).expect("panel frame");
    receive_note_read(&mut state, &mut endpoints, &rx, &scope, "seed");
    for (title, content) in [
        ("first.md", "first"),
        ("second.md", "second"),
        ("third.md", "third"),
        ("fourth.md", "fourth"),
        ("fifth.md", "fifth"),
        ("sixth.md", "sixth"),
        ("tail.md", "TAIL_CONTENT"),
    ] {
        state.notes.files.insert_document(
            &ClientEndpointId::Local,
            title.into(),
            super::super::file_preview::FilePreview::note(title.into(), content.into()),
            false,
        );
    }
    let frame = state.compose(70, 14).expect("panel with files").frame;
    let notes = state.hits.notes;
    assert!(cell_label_points(&frame, notes, notes.y, "tail.md").is_empty());
    let (x, y) = scope_tab_point(&frame, notes, ScopeKind::Workspace);
    assert!(state
        .handle_raw_events(right_click(x, y))
        .requests
        .is_empty());
    let tail = panel_action(&mut state, 70, 14, "File: tail.md");
    assert!(click_point(&mut state, tail).requests.is_empty());
    let selected = state.compose(70, 14).expect("selected file").frame;
    assert!(frame_rows(&selected)
        .iter()
        .any(|row| row.contains("TAIL_CONTENT")));
}

#[test]
fn notes_context_menu_targets_body_and_tab_without_leaking_or_changing_text() {
    let (mut state, mut endpoints, rx) = shell();
    let scope = Scope::Workspace("ws_1".into());
    let original = "# Menu target\nfirst line\nsecond line";
    choose_notes_menu_entry(
        &mut state,
        120,
        30,
        ClientContextMenuAction::NoteOpen(NoteScopeTarget::Workspace),
    );
    state.compose(120, 30).expect("notes panel frame");
    receive_note_read(&mut state, &mut endpoints, &rx, &scope, original);

    let frame = state.compose(120, 30).expect("loaded note").frame;
    let panel = state.hits.notes;
    assert!(!state
        .notes
        .editor(&scope)
        .expect("workspace note")
        .note_line_numbers());
    let (body_x, body_y) = cell_symbol_position(&frame, panel, "first line");
    let opened = state.handle_raw_events(right_click(body_x + 1, body_y));
    assert!(opened.repaint);
    assert!(opened.requests.is_empty());
    assert!(scroll_to_note_menu_item(&mut state, 120, 30, "Zoom").is_some());
    assert!(scroll_to_note_menu_item(&mut state, 120, 30, "show line numbers").is_some());
    assert!(scroll_to_note_menu_item(&mut state, 120, 30, "Hide panel").is_some());

    let pane = state.layout(120, 30).pane_surface;
    let dismissed = state.handle_raw_events(vec![
        left_down(pane.x + 1, pane.y + 1),
        RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: pane.x + 1,
            row: pane.y + 1,
            modifiers: KeyModifiers::NONE,
        }),
    ]);
    assert!(
        dismissed.requests.is_empty(),
        "outside dismissal leaked to the terminal"
    );
    assert!(dismissed.actions.is_empty());

    let frame = state
        .compose(120, 30)
        .expect("panel after outside dismissal")
        .frame;
    assert!(frame_text_position_case_insensitive(&frame, "line numbers").is_none());
    let (body_x, body_y) = cell_symbol_position(&frame, panel, "first line");
    state.handle_raw_events(right_click(body_x + 1, body_y));
    assert!(scroll_to_note_menu_item(&mut state, 120, 30, "show line numbers").is_some());
    let escaped = state.handle_raw_events(vec![RawInputEvent::Key(TerminalKey::new(
        KeyCode::Esc,
        KeyModifiers::NONE,
    ))]);
    assert!(escaped.requests.is_empty(), "Escape leaked to the terminal");
    assert!(escaped.actions.is_empty());

    let frame = state.compose(120, 30).expect("panel after Escape").frame;
    assert!(frame_text_position_case_insensitive(&frame, "line numbers").is_none());
    let (body_x, body_y) = cell_symbol_position(&frame, panel, "first line");
    state.handle_raw_events(right_click(body_x + 1, body_y));
    let (line_numbers_x, line_numbers_y) =
        scroll_to_note_menu_item(&mut state, 120, 30, "show line numbers")
            .expect("Show line numbers action");
    let toggled = state.handle_raw_events(vec![
        left_down(line_numbers_x, line_numbers_y),
        RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: line_numbers_x,
            row: line_numbers_y,
            modifiers: KeyModifiers::NONE,
        }),
    ]);
    assert!(toggled.requests.is_empty());
    assert!(toggled.actions.is_empty());
    let editor = state.notes.editor(&scope).expect("workspace note");
    assert!(
        editor.note_line_numbers(),
        "Show Line Numbers should enable the editor gutter"
    );
    assert_eq!(
        editor.note_text(),
        original,
        "line number display must not edit the note body"
    );

    state.notes.width = 56;
    let frame = state.compose(120, 30).expect("expanded note scopes").frame;
    let panel = state.hits.notes;
    let (tab_x, tab_y) = scope_tab_point(&frame, panel, ScopeKind::Global);
    let tab_menu = state.handle_raw_events(right_click(tab_x, tab_y));
    assert!(tab_menu.requests.is_empty());
    assert!(
        scroll_to_note_menu_item(&mut state, 120, 30, "split right").is_some(),
        "Split right should remain reachable in the tab menu"
    );
    assert!(
        scroll_to_note_menu_item_any(&mut state, 120, 30, &["split down", "split below"]).is_some(),
        "Split down should remain reachable in the tab menu"
    );
    assert!(scroll_to_note_menu_item(&mut state, 120, 30, "Zoom").is_some());
    assert!(scroll_to_note_menu_item(&mut state, 120, 30, "Hide panel").is_some());
    assert_eq!(
        state
            .notes
            .editor(&scope)
            .expect("workspace note")
            .note_text(),
        original,
        "opening a tab context menu must not edit the note body"
    );
}
