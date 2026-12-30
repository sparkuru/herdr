use super::*;
use crate::input::TerminalKey;
use crossterm::event::{KeyCode, KeyModifiers, MouseButton};

fn reader(preview: &FilePreview) -> &Reader {
    let Body::Text(reader) = &preview.body else {
        panic!("expected a text reader");
    };
    reader
}

fn bounds(area: Rect) -> Rect {
    Rect::new(0, 0, area.width, area.height)
}

fn control(preview: &FilePreview, area: Rect, action: Action) -> Rect {
    reader(preview)
        .layout(bounds(area))
        .controls
        .iter()
        .find(|control| control.action == action)
        .map(|control| control.area)
        .expect("control is visible")
}

fn paint(preview: &FilePreview, area: Rect, palette: &Palette) -> Buffer {
    let bounds = bounds(area);
    let mut buffer = Buffer::empty(bounds);
    reader(preview).paint(&mut buffer, bounds, palette, &preview.title);
    buffer
}

fn send_mouse(preview: &mut FilePreview, area: Rect, kind: MouseEventKind, x: u16, y: u16) {
    let event = MouseEvent {
        kind,
        column: area.x + x,
        row: area.y + y,
        modifiers: KeyModifiers::NONE,
    };
    assert!(matches!(preview.mouse(area, event, 1), Intent::Handled));
}

fn click(preview: &mut FilePreview, area: Rect, target: Rect) {
    send_mouse(
        preview,
        area,
        MouseEventKind::Down(MouseButton::Left),
        target.x,
        target.y,
    );
    send_mouse(
        preview,
        area,
        MouseEventKind::Up(MouseButton::Left),
        target.x,
        target.y,
    );
}

fn compose(preview: &mut FilePreview, area: Rect, palette: &Palette) -> FrameData {
    let host = Rect::new(0, 0, area.right() + 1, area.bottom() + 1);
    let mut frame = FrameData::from_ratatui_buffer(&Buffer::empty(host), None);
    preview.compose(&mut frame, area, palette, Ok(()));
    frame
}

fn frame_index(frame: &FrameData, area: Rect, target: Rect) -> usize {
    usize::from(area.y + target.y) * usize::from(frame.width) + usize::from(area.x + target.x)
}

#[test]
fn panel_edit_hover_repaints_and_restores_without_changing_the_draft() {
    for width in [28, 70] {
        for palette in [Palette::catppuccin(), Palette::catppuccin_latte()] {
            let area = Rect::new(9, 4, width, 12);
            let mut preview = FilePreview::note("Global".into(), "original".into());
            preview.set_panel_view(true, true);
            preview.paste("draft ");
            let _ = preview.key(&TerminalKey::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
            let draft = preview.note_text().to_owned();
            let selection = preview.note_selection();
            assert!(preview.dirty() && !selection.is_empty());

            let edit = control(&preview, area, Action::Edit);
            let base_frame = compose(&mut preview, area, &palette);
            let index = frame_index(&base_frame, area, edit);
            let normal = paint(&preview, area, &palette);
            assert_eq!(normal[(edit.x, edit.y)].fg, palette.accent);
            assert_eq!(normal[(edit.x, edit.y)].bg, palette.panel_bg);

            send_mouse(&mut preview, area, MouseEventKind::Moved, edit.x, edit.y);
            assert!(preview.cached.is_none());
            let hovered_frame = compose(&mut preview, area, &palette);
            let hovered = paint(&preview, area, &palette);
            for x in edit.x..edit.right() {
                assert_eq!(hovered[(x, edit.y)].fg, palette.accent_foreground());
                assert_eq!(hovered[(x, edit.y)].bg, palette.accent);
                assert!(hovered[(x, edit.y)].modifier.contains(Modifier::BOLD));
            }
            assert_ne!(base_frame.cells[index].bg, hovered_frame.cells[index].bg);
            assert_eq!(preview.note_text(), draft);
            assert_eq!(preview.note_selection(), selection);
            assert!(reader(&preview).doc.editing && reader(&preview).panel_focused);
            assert!(matches!(reader(&preview).popup, Popup::None));

            let body = reader(&preview).layout(bounds(area)).body;
            send_mouse(&mut preview, area, MouseEventKind::Moved, body.x, body.y);
            let restored_frame = compose(&mut preview, area, &palette);
            let restored = paint(&preview, area, &palette);
            for x in edit.x..edit.right() {
                assert_eq!(restored[(x, edit.y)], normal[(x, edit.y)]);
            }
            assert_eq!(restored_frame.cells[index].bg, base_frame.cells[index].bg);
            assert_eq!(preview.note_text(), draft);
            assert_eq!(preview.note_selection(), selection);

            send_mouse(&mut preview, area, MouseEventKind::Moved, edit.x, edit.y);
            send_mouse(
                &mut preview,
                area,
                MouseEventKind::Moved,
                area.width,
                edit.y,
            );
            let outside = paint(&preview, area, &palette);
            assert_eq!(outside[(edit.x, edit.y)], normal[(edit.x, edit.y)]);

            click(&mut preview, area, edit);
            assert!(matches!(reader(&preview).popup, Popup::Editing));
            let layout = reader(&preview).layout(bounds(area));
            let selected = layout
                .controls
                .iter()
                .find(|control| matches!(control.action, Action::Choice(_)) && control.active)
                .expect("selected editing option")
                .area;
            send_mouse(
                &mut preview,
                area,
                MouseEventKind::Moved,
                selected.x,
                selected.y,
            );
            let menu = paint(&preview, area, &palette);
            assert_eq!(menu[(selected.x, selected.y)].bg, palette.accent);
            let _ = preview.key(&TerminalKey::new(KeyCode::Esc, KeyModifiers::NONE));
            assert!(matches!(reader(&preview).popup, Popup::None));
            assert!(reader(&preview).doc.editing && reader(&preview).panel_focused);
            assert_eq!(preview.note_text(), draft);
            assert_eq!(preview.note_selection(), selection);
            preview.paste("replaced");
            assert_eq!(preview.note_text(), "replaced");
        }
    }
}

#[test]
fn live_preview_language_hover_preserves_the_open_menu_selection() {
    let area = Rect::new(5, 3, 80, 12);
    let palette = Palette::catppuccin();
    let mut preview = FilePreview::note("Global".into(), "# heading".into());
    preview.set_panel_view(true, false);
    preview.toggle_live_preview();
    let language = control(&preview, area, Action::Language);
    let normal = paint(&preview, area, &palette);
    assert_eq!(normal[(language.x, language.y)].fg, palette.accent);
    assert_eq!(normal[(language.x, language.y)].bg, palette.panel_bg);

    send_mouse(
        &mut preview,
        area,
        MouseEventKind::Moved,
        language.x,
        language.y,
    );
    let hovered = paint(&preview, area, &palette);
    assert_eq!(hovered[(language.x, language.y)].bg, palette.accent);
    assert_eq!(
        hovered[(language.x, language.y)].fg,
        palette.accent_foreground()
    );

    click(&mut preview, area, language);
    assert!(matches!(reader(&preview).popup, Popup::Language));
    let layout = reader(&preview).layout(bounds(area));
    let selected = layout
        .controls
        .iter()
        .find(|control| matches!(control.action, Action::Choice(_)) && control.active)
        .expect("selected language")
        .area;
    let other = layout
        .controls
        .iter()
        .find(|control| matches!(control.action, Action::Choice(_)) && !control.active)
        .expect("another language")
        .area;
    send_mouse(&mut preview, area, MouseEventKind::Moved, other.x, other.y);
    let menu = paint(&preview, area, &palette);
    assert_eq!(menu[(language.x, language.y)].bg, palette.accent);
    assert_eq!(menu[(selected.x, selected.y)].bg, palette.accent);
    assert_eq!(menu[(other.x, other.y)].bg, palette.active_row_bg);
    assert!(preview.note_live_preview());
    let _ = preview.key(&TerminalKey::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(reader(&preview).popup, Popup::None));
    assert!(preview.note_live_preview());
    let after = paint(&preview, area, &palette);
    assert_eq!(after[(language.x, language.y)].fg, palette.accent);
    assert_eq!(after[(language.x, language.y)].bg, palette.panel_bg);
}

#[test]
fn passive_search_count_and_independent_reader_keep_their_styles() {
    let area = Rect::new(0, 0, 80, 12);
    let palette = Palette::catppuccin();
    let mut note = FilePreview::note("Global".into(), "find this".into());
    let _ = note.key(&TerminalKey::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
    note.paste("find");
    let count = control(&note, area, Action::Passive);
    let normal = paint(&note, area, &palette);
    send_mouse(&mut note, area, MouseEventKind::Moved, count.x, count.y);
    let hovered = paint(&note, area, &palette);
    assert_eq!(normal[(count.x, count.y)], hovered[(count.x, count.y)]);
    assert!(matches!(reader(&note).popup, Popup::Find));
    assert_eq!(note.note_text(), "find this");

    let bytes = b"file text";
    let baseline = Baseline {
        source: "file".into(),
        version: "1".into(),
        byte_len: bytes.len() as u64,
    };
    let mut file = FilePreview::complete("file.txt".into(), bytes.to_vec(), baseline, None)
        .expect("complete editable file");
    let edit = control(&file, area, Action::Edit);
    click(&mut file, area, edit);
    assert!(reader(&file).doc.editing && !reader(&file).embedded);
    let normal = paint(&file, area, &palette);
    send_mouse(&mut file, area, MouseEventKind::Moved, edit.x, edit.y);
    let hovered = paint(&file, area, &palette);
    assert_eq!(normal[(edit.x, edit.y)], hovered[(edit.x, edit.y)]);
    assert_eq!(hovered[(edit.x, edit.y)].bg, palette.accent);

    let mut embedded = FilePreview::complete(
        "file.txt".into(),
        bytes.to_vec(),
        Baseline {
            source: "file".into(),
            version: "1".into(),
            byte_len: bytes.len() as u64,
        },
        None,
    )
    .expect("complete embedded file");
    embedded.set_panel_view(true, false);
    let read = control(&embedded, area, Action::Edit);
    assert!(!reader(&embedded).doc.editing);
    send_mouse(&mut embedded, area, MouseEventKind::Moved, read.x, read.y);
    let hovered = paint(&embedded, area, &palette);
    assert_eq!(hovered[(read.x, read.y)].bg, palette.active_row_bg);
}
