use super::*;
use crate::input::TerminalKey;
use crossterm::event::{KeyModifiers, MouseButton};

const AREA: Rect = Rect::new(0, 0, 96, 12);
const DOWN: MouseEventKind = MouseEventKind::Down(MouseButton::Left);
const UP: MouseEventKind = MouseEventKind::Up(MouseButton::Left);
const DRAG: MouseEventKind = MouseEventKind::Drag(MouseButton::Left);

fn base(version: &str, bytes: &[u8]) -> Baseline {
    Baseline {
        source: "endpoint/root/object".into(),
        version: version.into(),
        byte_len: bytes.len() as u64,
    }
}

fn reader(p: &FilePreview) -> &Reader {
    let Body::Text(r) = &p.body else {
        panic!("expected reader")
    };
    r
}

fn event(kind: MouseEventKind, x: u16, y: u16) -> MouseEvent {
    MouseEvent {
        kind,
        column: x,
        row: y,
        modifiers: KeyModifiers::empty(),
    }
}

fn click(p: &mut FilePreview, x: u16, y: u16) {
    let _ = p.mouse(AREA, event(DOWN, x, y), 3);
    let _ = p.mouse(AREA, event(UP, x, y), 3);
}

fn ctrl(p: &mut FilePreview, ch: char) -> Intent {
    p.key(&TerminalKey::new(KeyCode::Char(ch), KeyModifiers::CONTROL))
}

fn key(p: &mut FilePreview, code: KeyCode) {
    let _ = p.key(&TerminalKey::new(code, KeyModifiers::empty()));
}

fn editing(text: &str) -> FilePreview {
    let bytes = text.as_bytes();
    let mut p =
        FilePreview::complete("demo".into(), bytes.to_vec(), base("1", bytes), None).unwrap();
    assert!(!reader(&p).doc.editable());
    click(&mut p, 2, AREA.bottom() - 1);
    assert!(reader(&p).doc.editable());
    p
}

#[test]
fn versioned_bytes_preserve_endianness_bom_and_mixed_newlines() {
    let text = "界👩‍💻\r\ne\u{301}\n\t\r";
    for encoding in Encoding::ALL {
        let bytes = encoding.encode(text);
        let explicit = matches!(encoding, Encoding::Le | Encoding::Be).then_some(encoding);
        let mut p =
            FilePreview::complete("a".into(), bytes.clone(), base("1", &bytes), explicit).unwrap();
        assert_eq!(reader(&p).doc.current.text, text);
        assert_eq!(reader(&p).doc.lines.len(), 4);
        click(&mut p, 2, AREA.bottom() - 1);
        key(&mut p, KeyCode::End);
        key(&mut p, KeyCode::Enter);
        let Intent::Save(req) = ctrl(&mut p, 's') else {
            panic!("expected save")
        };
        assert_eq!(
            req.bytes,
            encoding.encode(&text.replacen("\r\n", "\r\n\r\n", 1))
        );
    }
    assert!(Encoding::LeBom.decode(&[255, 254, 0, 216]).is_err());
    assert!(Encoding::BeBom.decode(&[254, 255, 0]).is_err());
    assert!(Encoding::Utf8.decode(b"\xff").is_err());
    assert!(Encoding::Utf8.decode(b"\x1b[31m").is_err());
    assert!(FilePreview::complete("x".into(), vec![], base("1", b"x"), None).is_err());
    assert!(FilePreview::complete("x".into(), vec![], base("", b""), None).is_err());
}

#[test]
fn old_text_and_diff_never_gain_write_authority() {
    for mut r in [
        Reader::source("[truncated] x", "test".into(), 0),
        Reader::source("x", "test".into(), 0),
        Reader::patch(
            "@@ -4,2 +6,2 @@\n-abc\n+def\n context\n".into(),
            &Palette::catppuccin(),
            0,
        ),
    ] {
        let _ = r.mouse(AREA, event(DOWN, 2, AREA.bottom() - 1), 3);
        r.paste("bad");
        assert!(!r.doc.editable() && !r.doc.dirty && r.doc.save().is_none());
        if r.diff.is_some() {
            assert_eq!(
                r.numbers[1..],
                [(Some(4), None), (None, Some(6)), (Some(5), Some(7))]
            );
        }
    }
}

#[test]
fn capture_copies_source_ranges_across_soft_wrap_and_reverse_gutter_drag() {
    let text = format!("a界e\u{301}\t{}\r\nsecond\nthird", "x".repeat(94));
    let mut r = Reader::source("x", text.clone(), 0);
    let layout = r.layout(AREA);
    let x = layout.body.x;
    let _ = r.mouse(AREA, event(DOWN, x + 1, 1), 1);
    let _ = r.mouse(AREA, event(DRAG, x + 2, 3), 1);
    let Intent::Copy {
        text: value,
        cut: false,
    } = r.mouse(AREA, event(UP, x + 2, 3), 1)
    else {
        panic!("missing selection")
    };
    assert_eq!(value, format!("界e\u{301}\t{}\r\nse", "x".repeat(94)));
    let _ = r.mouse(AREA, event(DOWN, 1, 3), 1);
    let _ = r.mouse(AREA, event(DRAG, x, 2), 1);
    let Intent::Copy { text: value, .. } = r.mouse(AREA, event(UP, x, 2), 1) else {
        panic!("missing lines")
    };
    assert_eq!(value, text.strip_suffix("third").unwrap());
    for _ in 0..2 {
        let _ = r.mouse(AREA, event(DOWN, x + 2, 3), 1);
        let _ = r.mouse(AREA, event(UP, x + 2, 3), 1);
    }
    assert_eq!(&text[r.doc.current.selection()], "second");
}

#[test]
fn grapheme_motion_failed_cut_and_history_preserve_raw_text() {
    let mut p = editing("👩‍💻e\u{301}\r\nabc");
    key(&mut p, KeyCode::Right);
    key(&mut p, KeyCode::Delete);
    assert_eq!(reader(&p).doc.current.text, "👩‍💻\r\nabc");
    key(&mut p, KeyCode::Delete);
    assert_eq!(reader(&p).doc.current.text, "👩‍💻abc");
    let _ = ctrl(&mut p, 'a');
    let Intent::Copy { text, cut } = ctrl(&mut p, 'x') else {
        panic!("cut")
    };
    p.copied(&text, cut, false);
    assert_eq!(reader(&p).doc.current.text, text);
    p.copied(&text, cut, true);
    assert_eq!(reader(&p).doc.current.text, "");
    p.paste("abc");
    let _ = ctrl(&mut p, 'z');
    assert_eq!(reader(&p).doc.current.text, "");
    let _ = ctrl(&mut p, 'y');
    assert_eq!(reader(&p).doc.current.text, "abc");
}

#[test]
fn close_waits_for_the_matching_receipt_and_failure_preserves_buffer() {
    let mut p = editing("old");
    key(&mut p, KeyCode::Char('X'));
    assert!(matches!(p.request_close(), Intent::Handled));
    key(&mut p, KeyCode::Esc);
    assert!(p.dirty());
    let Intent::Save(first) = ctrl(&mut p, 's') else {
        panic!("save")
    };
    p.paste("blocked");
    assert!(matches!(
        p.saved(&first, Err("Conflict".into())),
        Intent::Handled
    ));
    assert_eq!(reader(&p).doc.current.text, "Xold");
    assert!(p.dirty());
    let _ = p.request_close();
    let Intent::Save(second) = ctrl(&mut p, 's') else {
        panic!("retry")
    };
    let version = base("2", &second.bytes);
    assert!(matches!(
        p.saved(&first, Ok(version.clone())),
        Intent::Handled
    ));
    assert!(p.dirty());
    assert!(matches!(p.saved(&second, Ok(version)), Intent::Close));
    assert!(!p.take_panel_file_tab_close());
    assert!(!p.dirty());
    let _ = ctrl(&mut p, 'z');
    assert!(p.dirty());
    let _ = p.request_close();
    let discard = TerminalKey::new(KeyCode::Char('d'), KeyModifiers::empty());
    assert!(matches!(p.key(&discard), Intent::Close));
    assert_eq!(reader(&p).doc.current.text, "Xold");
}

#[test]
fn find_replace_is_atomic_and_regex_limits_do_not_partially_replace() {
    let mut p = editing("test testing TEST");
    let _ = ctrl(&mut p, 'h');
    p.paste("test");
    let layout = reader(&p).layout(AREA);
    let x = (0..AREA.width)
        .find(|&x| matches!(layout.hit(x, 1), Some((Action::Whole, _))))
        .unwrap();
    click(&mut p, x, 1);
    assert_eq!(reader(&p).find.hits.len(), 2);
    key(&mut p, KeyCode::Tab);
    p.paste("OK");
    let _ = p.key(&TerminalKey::new(KeyCode::Enter, KeyModifiers::CONTROL));
    assert_eq!(reader(&p).doc.current.text, "OK testing OK");
    key(&mut p, KeyCode::Esc);
    let _ = ctrl(&mut p, 'z');
    assert!(!p.dirty());
    let mut find = Find {
        regex: true,
        ..Find::default()
    };
    for pattern in ["(", "^", "x"] {
        find.query = pattern.into();
        let text = "x".repeat(5000);
        find.scan(&text, 0);
        assert!(find.error.is_some() && find.all(&text).is_none());
    }
}

#[test]
fn language_override_preserves_a_dirty_selection_and_minimap_tracks_resize() {
    let mut p = editing("#!/usr/bin/env python3\ndef run():\n    pass\n");
    assert_eq!(reader(&p).syntax().unwrap().name, "Python");
    p.paste(&"let name = 1;\n".repeat(120));
    let _ = ctrl(&mut p, 'a');
    let selection = reader(&p).doc.current.selection();
    for (name, expected) in [("Plain", None), ("Rust", Some("Rust"))] {
        click(&mut p, AREA.right() - 3, AREA.bottom() - 1);
        p.paste(name);
        key(&mut p, KeyCode::Enter);
        assert_eq!(reader(&p).syntax().map(|s| s.name), expected);
        assert_eq!(reader(&p).doc.current.selection(), selection);
        assert!(p.dirty());
    }
    let layout = reader(&p).layout(AREA);
    click(&mut p, layout.map.x, layout.map.y);
    assert_eq!(reader(&p).top, 0);
    let _ = p.mouse(AREA, event(DOWN, layout.bar.x, 1), 1);
    assert!(p.captured());
    let _ = p.mouse(AREA, event(DRAG, layout.bar.x, AREA.bottom() - 2), 1);
    assert!(reader(&p).top > 100);
    p.cancel_capture();
    assert!(!p.captured());
    assert!(reader(&p).layout(Rect::new(0, 0, 28, 6)).map.is_empty());
}

#[test]
fn centered_title_respects_display_columns_buttons_and_save_feedback() {
    let mut preview = editing("text");
    let r = preview.reader_mut().unwrap();
    let palette = Palette::catppuccin();
    let title = "项目/demo.rs";
    for area in [AREA, Rect::new(0, 0, 36, 8)] {
        let layout = r.layout(area);
        r.scroll(layout.body, 0);
        let mut buf = Buffer::empty(area);
        let long = format!("{}{}", "目录/".repeat(30), title);
        let wide = area == AREA;
        r.doc.message = if wide { "Saved".into() } else { String::new() };
        r.paint(&mut buf, area, &palette, if wide { title } else { &long });
        let at = |s: &str| {
            (0..area.width)
                .find(|&x| buf[(x, 0)].symbol() == s)
                .unwrap()
        };
        let open = at("[");
        let close = at("]");
        if wide {
            assert_eq!(open, (area.width - title.width() as u16 - 4) / 2);
            assert_eq!(buf[(open - 1, 0)].symbol(), "─");
            assert_eq!(buf[(close + 1, 0)].symbol(), "─");
            let footer = (0..area.width)
                .map(|x| buf[(x, area.bottom() - 1)].symbol())
                .collect::<String>();
            assert!(footer.contains("Editing ▾   Saved"));
        } else {
            assert_eq!(buf[(open + 2, 0)].symbol(), "…");
            assert_eq!(buf[(close - 2, 0)].symbol(), "s");
        }
        assert!(close < at("F"));
        assert!(matches!(layout.hit(at("F"), 0), Some((Action::Find, _))));
        assert!(matches!(layout.hit(at("×"), 0), Some((Action::Close, _))));
    }
}

#[test]
fn selection_tints_blank_rows_and_preserves_exact_text_highlight() {
    let mut r = Reader::source("demo", "abcd\n\nxy\nz".into(), 0);
    let body = r.layout(AREA).body;
    r.scroll(body, 0);
    r.doc.current.position(2, false);
    r.doc.current.position(7, true);
    for palette in [
        Palette::catppuccin(),
        Palette::catppuccin_latte(),
        Palette::terminal(),
    ] {
        let mut buf = Buffer::empty(AREA);
        r.paint(&mut buf, AREA, &palette, "demo");
        let edge = body.right() - 1;
        assert_ne!(buf[(edge, 1)].bg, palette.panel_bg);
        assert_eq!(buf[(edge, 1)].bg, buf[(edge, 2)].bg);
        assert_eq!(buf[(edge, 3)].bg, palette.surface1);
        assert!(!buf[(body.x, 1)].modifier.contains(Modifier::REVERSED));
        assert!(buf[(body.x + 2, 1)].modifier.contains(Modifier::REVERSED));
    }
}

#[test]
fn short_document_map_stops_at_eof_and_gutter_continues_without_copy_targets() {
    let mut r = Reader::source("demo", "first\nlast".into(), 0);
    let layout = r.layout(AREA);
    r.scroll(layout.body, 0);
    let palette = Palette::catppuccin();
    let mut buf = Buffer::empty(AREA);
    r.paint(&mut buf, AREA, &palette, "demo");
    for y in layout.body.y..layout.body.bottom() {
        assert_eq!(buf[(layout.gutter.right() - 1, y)].symbol(), "│");
        assert_eq!(buf[(layout.bar.x, y)].symbol(), "│");
        let sample = &buf[(layout.map.x, y)];
        assert_ne!(sample.bg, palette.surface1);
        if y < layout.body.y + 2 {
            assert_ne!(sample.symbol(), " ");
        } else {
            assert_eq!(sample.symbol(), " ");
            assert_eq!(buf[(layout.gutter.x, y)].symbol(), " ");
        }
    }
    let last = layout.body.bottom() - 1;
    let _ = r.mouse(AREA, event(DOWN, layout.gutter.x, last), 1);
    assert!(r.drag.is_none());
    let _ = r.mouse(AREA, event(DOWN, layout.body.x, layout.body.y), 1);
    let _ = r.mouse(AREA, event(DRAG, layout.body.x, last), 1);
    let Intent::Copy { text, .. } = r.mouse(AREA, event(UP, layout.body.x, last), 1) else {
        panic!("expected original text")
    };
    assert_eq!(text, "first\nlast");
}

#[test]
fn wheel_map_and_scrollbar_reach_the_same_centered_last_row() {
    let mut r = Reader::source("demo", format!("{}last", "line\n".repeat(40)), 0);
    let layout = r.layout(AREA);
    let bottom = layout.bar.bottom() - 1;
    let wheel = event(MouseEventKind::ScrollDown, layout.body.x, layout.body.y);
    let _ = r.mouse(AREA, wheel, 100);
    let end = r.top;
    let mut buf = Buffer::empty(AREA);
    r.paint(&mut buf, AREA, &Palette::catppuccin(), "demo");
    let middle = layout.body.y + layout.body.height / 2;
    assert_eq!(buf[(layout.body.x, middle)].symbol(), "l");
    assert_eq!(buf[(layout.body.x, middle + 1)].symbol(), " ");
    assert_eq!(buf[(layout.bar.x, bottom)].symbol(), "█");
    let _ = r.mouse(AREA, event(DOWN, layout.bar.x, bottom), 1);
    assert_eq!(r.top, end);
    let _ = r.mouse(AREA, event(DRAG, layout.bar.x, layout.bar.y), 1);
    assert_eq!(r.top, 0);
    let _ = r.mouse(AREA, event(DRAG, layout.bar.x, bottom), 1);
    assert_eq!(r.top, end);
    let _ = r.mouse(AREA, event(UP, layout.bar.x, bottom), 1);
    let _ = r.mouse(AREA, event(DOWN, layout.map.x, layout.map.y), 1);
    assert_eq!(r.top, 0);
    let _ = r.mouse(AREA, event(DRAG, layout.map.x, bottom), 1);
    assert_eq!(r.top, end);
    r.scroll(Rect::new(0, 0, layout.body.width, 100), 0);
    assert_eq!(r.top, 0);
}

#[test]
fn wrapped_rows_share_the_logical_gutter_and_search_stays_visible_after_resize() {
    let mut r = Reader::source("x.rs", format!("{}\n\nlast\n", "文".repeat(48)), 0);
    let palette = Palette::catppuccin();
    let layout = r.layout(AREA);
    r.scroll(layout.body, 0);
    let mut buf = Buffer::empty(AREA);
    r.paint(&mut buf, AREA, &palette, "x.rs");
    assert_eq!(buf[(layout.gutter.x, 1)].symbol(), "1");
    assert_eq!(buf[(layout.gutter.x, 2)].symbol(), " ");
    assert_eq!(buf[(layout.gutter.right() - 1, 2)].symbol(), "│");
    assert_eq!(buf[(layout.gutter.x, 3)].symbol(), "2");
    assert_eq!(buf[(layout.gutter.x, 5)].symbol(), "4");
    let _ = r.key(&TerminalKey::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
    r.paste("last");
    let small = Rect::new(0, 0, 22, 6);
    let layout = r.layout(small);
    r.scroll(layout.body, 0);
    let row = r.row(r.doc.current.cursor);
    assert!((r.top..r.top + r.height).contains(&row));
    let mut buf = Buffer::empty(small);
    r.paint(&mut buf, small, &palette, "x.rs");
    let y = layout.body.y + (row - r.top) as u16;
    assert_eq!(buf[(layout.body.x, y)].symbol(), "l");
    assert!(buf[(layout.body.x, y)]
        .modifier
        .contains(Modifier::UNDERLINED));
}

#[test]
fn conversion_is_undoable_and_redecode_cannot_replace_edits() {
    let mut p = editing("abc");
    p.locate(1, 2);
    p.paste("界");
    let Body::Text(r) = &mut p.body else {
        panic!("text")
    };
    assert!(r.doc.encoding(Encoding::Utf8, false).is_err());
    assert_eq!(r.doc.current.text, "a界bc");
    assert!(r.doc.encoding(Encoding::BeBom, true).is_ok());
    assert_eq!(r.doc.save().unwrap().bytes, Encoding::BeBom.encode("a界bc"));
    let mut doc = Document::complete(b"abc".to_vec(), base("original", b"abc"), None).unwrap();
    doc.editing = true;
    doc.encoding(Encoding::Utf8Bom, true).unwrap();
    assert!(doc.dirty);
    assert!(doc.history(false));
    assert!(!doc.dirty);
    assert_eq!(doc.current.encoding, Encoding::Utf8);
}

#[test]
fn goto_and_block_indent_use_source_columns_and_keep_the_final_line_outside_the_range() {
    let mut p = editing("文e\u{301}a\r\nb\r\nlast");
    let _ = ctrl(&mut p, 'g');
    p.paste("1:3");
    key(&mut p, KeyCode::Enter);
    assert_eq!(reader(&p).doc.current.cursor, "文e\u{301}".len());
    key(&mut p, KeyCode::Home);
    for _ in 0..2 {
        let _ = p.key(&TerminalKey::new(KeyCode::Down, KeyModifiers::SHIFT));
    }
    key(&mut p, KeyCode::Tab);
    assert_eq!(reader(&p).doc.current.text, "\t文e\u{301}a\r\n\tb\r\nlast");
    key(&mut p, KeyCode::BackTab);
    assert!(!p.dirty());
}

#[test]
fn note_stays_editable_without_file_save_authority_and_replaces_in_place() {
    let mut p = FilePreview::note("Global".into(), "# Title\n- [ ] task\n".into());
    assert_eq!(p.note_text(), "# Title\n- [ ] task\n");
    assert!(!p.dirty());
    p.paste("X");
    assert!(p.note_text().starts_with("X#"));
    let Intent::Save(request) = ctrl(&mut p, 's') else {
        panic!("note save signal")
    };
    assert_eq!(request.baseline.source, "note");
    p.note_replace("# 新\n- [ ] 项目\n".into());
    assert_eq!(p.note_text(), "# 新\n- [ ] 项目\n");
    assert!(!p.dirty());
    let selection = p.note_selection();
    assert!(selection.end <= p.note_text().len());
    assert!(p.note_text().is_char_boundary(selection.start));
    assert!(p.note_text().is_char_boundary(selection.end));
}

#[test]
fn panel_note_is_unframed_keeps_padding_and_owns_live_preview_in_editing_menu() {
    let text = format!("# Title\n{}\n", ["body"; 20].join("\n"));
    let mut note = FilePreview::note("Global".into(), text);
    let palette = Palette::catppuccin();
    assert!(!note.note_line_numbers());
    assert!(!note.note_live_preview());
    let panel_reader = reader(&note);
    let layout = panel_reader.layout(AREA);
    assert!(layout.gutter.is_empty());
    assert_eq!(layout.body.x, AREA.x + 1);
    assert_eq!(layout.body.y, AREA.y + 1);
    let find_x = (0..AREA.width)
        .find(|&x| matches!(layout.hit(x, AREA.y), Some((Action::Find, _))))
        .expect("find remains available");
    let mode_x = (0..AREA.width)
        .find(|&x| matches!(layout.hit(x, AREA.bottom() - 1), Some((Action::Edit, _))))
        .expect("editing mode remains available");
    assert!(matches!(
        layout.hit(find_x, AREA.y),
        Some((Action::Find, _))
    ));
    assert!((0..AREA.width).any(|x| matches!(layout.hit(x, AREA.y), Some((Action::Close, _)))));
    for action in [Action::Save, Action::Undo, Action::Redo] {
        assert!((0..AREA.width)
            .any(|x| { matches!(layout.hit(x, AREA.y), Some((found, _)) if found == action) }));
    }
    let mut painted = Buffer::empty(AREA);
    panel_reader.paint(&mut painted, AREA, &palette, "Global");
    let current_line_bg = if palette.surface0 == palette.panel_bg {
        palette.active_row_bg
    } else {
        palette.surface0
    };
    assert_eq!(painted[(layout.body.x, layout.body.y)].bg, current_line_bg);
    assert!((layout.body.y..layout.body.bottom()).all(|y| {
        (layout.body.x..layout.body.right()).all(|x| painted[(x, y)].symbol() != "│")
    }));
    assert_eq!(painted[(find_x, AREA.y)].bg, palette.surface0);
    assert_eq!(painted[(mode_x, AREA.bottom() - 1)].bg, palette.panel_bg);
    let title: String = (0..AREA.width)
        .map(|x| painted[(x, AREA.y)].symbol())
        .collect();
    assert!(title.contains("Global"));
    assert!(!title.contains(['[', ']']));

    let frame = note.render(AREA, &palette, Ok(()), false);
    assert_eq!(frame.cells[0].symbol, " ");

    let mut host = FrameData::from_ratatui_buffer(&Buffer::empty(AREA), None);
    note.compose(&mut host, AREA, &palette, Ok(()));
    assert!(note.cached.is_some());
    let body = reader(&note).layout(AREA).body;
    let _ = note.mouse(AREA, event(MouseEventKind::ScrollDown, body.x, body.y), 1);
    assert!(reader(&note).top > 0);
    let body = reader(&note).layout(AREA).body;
    let _ = note.mouse(AREA, event(DOWN, body.x, body.y), 1);
    let _ = note.mouse(AREA, event(DRAG, body.x + 3, body.y), 1);
    let _ = note.mouse(AREA, event(UP, body.x + 3, body.y), 1);
    let selection = note.note_selection();
    assert!(!selection.is_empty());
    let (cursor, anchor, scroll_anchor) = {
        let reader = reader(&note);
        (
            reader.doc.current.cursor,
            reader.doc.current.anchor,
            reader.starts[reader.top],
        )
    };
    note.compose(&mut host, AREA, &palette, Ok(()));
    assert!(note.cached.is_some());
    let independent = FilePreview::note("Workspace".into(), "separate".into());
    note.toggle_note_line_numbers();
    assert!(note.note_line_numbers());
    assert!(!independent.note_line_numbers());
    assert!(note.cached.is_none());
    let numbered = reader(&note).layout(AREA);
    assert!(!numbered.gutter.is_empty());
    assert!(numbered.body.x > layout.body.x);
    let _ = note.mouse(
        AREA,
        event(MouseEventKind::Moved, numbered.body.x, numbered.body.y),
        1,
    );
    let preview_reader = reader(&note);
    assert_eq!(preview_reader.doc.current.cursor, cursor);
    assert_eq!(preview_reader.doc.current.anchor, anchor);
    assert_eq!(preview_reader.doc.current.selection(), selection);
    assert_eq!(preview_reader.starts[preview_reader.top], scroll_anchor);
    note.toggle_note_line_numbers();
    assert!(!note.note_line_numbers());
    let unnumbered = reader(&note).layout(AREA);
    assert!(unnumbered.gutter.is_empty());
    assert_eq!(unnumbered.body.x, AREA.x + 1);

    let language_layout = reader(&note).layout(AREA);
    let language_x = (0..AREA.width)
        .find(|&x| {
            matches!(
                language_layout.hit(x, AREA.bottom() - 1),
                Some((Action::Language, _))
            )
        })
        .expect("language remains available");
    click(&mut note, language_x, AREA.bottom() - 1);
    let mut language_menu = Buffer::empty(AREA);
    reader(&note).paint(&mut language_menu, AREA, &palette, "Global");
    let mut language_menu_text = String::new();
    for y in 0..AREA.height {
        for x in 0..AREA.width {
            language_menu_text.push_str(language_menu[(x, y)].symbol());
        }
    }
    assert!(!language_menu_text.contains("Live Preview"));
    key(&mut note, KeyCode::Esc);

    let mode_layout = reader(&note).layout(AREA);
    let mode_x = (0..AREA.width)
        .find(|&x| {
            matches!(
                mode_layout.hit(x, AREA.bottom() - 1),
                Some((Action::Edit, _))
            )
        })
        .expect("editing mode remains available");
    click(&mut note, mode_x, AREA.bottom() - 1);
    assert!(matches!(reader(&note).popup, Popup::Editing));
    key(&mut note, KeyCode::Down);
    key(&mut note, KeyCode::Enter);
    assert!(note.note_live_preview());
    note.toggle_live_preview();
    assert!(!note.note_live_preview());
}

#[test]
fn embedded_file_keeps_close_and_standalone_reader_keeps_its_frame() {
    let bytes = b"file text";
    let mut embedded =
        FilePreview::complete("demo.md".into(), bytes.to_vec(), base("1", bytes), None).unwrap();
    embedded.reader_mut().unwrap().embedded = true;
    let palette = Palette::catppuccin();
    let layout = reader(&embedded).layout(AREA);
    assert!((0..AREA.width).any(|x| matches!(layout.hit(x, AREA.y), Some((Action::Close, _)))));
    assert!((0..AREA.width).any(|x| matches!(layout.hit(x, AREA.y), Some((Action::Find, _)))));
    assert_eq!(
        embedded.render(AREA, &palette, Ok(()), false).cells[0].symbol,
        " "
    );

    let standalone =
        FilePreview::complete("demo.md".into(), bytes.to_vec(), base("1", bytes), None).unwrap();
    assert_eq!(
        standalone.render(AREA, &palette, Ok(()), false).cells[0].symbol,
        "┌"
    );
    let layout = reader(&standalone).layout(AREA);
    assert!((0..AREA.width).any(|x| matches!(layout.hit(x, AREA.y), Some((Action::Close, _)))));

    let mut independent = editing("text");
    let layout = reader(&independent).layout(AREA);
    let language_x = (0..AREA.width)
        .find(|&x| {
            matches!(
                layout.hit(x, AREA.bottom() - 1),
                Some((Action::Language, _))
            )
        })
        .expect("standalone language menu remains available");
    click(&mut independent, language_x, AREA.bottom() - 1);
    let mut menu = Buffer::empty(AREA);
    reader(&independent).paint(&mut menu, AREA, &palette, "text");
    let mut menu_text = String::new();
    for y in 0..AREA.height {
        for x in 0..AREA.width {
            menu_text.push_str(menu[(x, y)].symbol());
        }
    }
    assert!(menu_text.contains("Live Preview"));
}

#[test]
fn markdown_note_continues_lists_and_toggles_checkboxes_only_when_editable() {
    let mut p = FilePreview::note("Global".into(), "- [x] done".into());
    key(&mut p, KeyCode::End);
    key(&mut p, KeyCode::Enter);
    assert_eq!(p.note_text(), "- [x] done\n- [ ] ");
    let mut note = FilePreview::note("Global".into(), "- [ ] todo\nplain".into());
    note.toggle_live_preview();
    let body = reader(&note).layout(AREA).body;
    let _ = note.mouse(AREA, event(MouseEventKind::Moved, body.x, body.y), 1);
    key(&mut note, KeyCode::Down);
    let _ = note.mouse(AREA, event(DOWN, body.x + 2, body.y), 1);
    let _ = note.mouse(AREA, event(UP, body.x + 2, body.y), 1);
    assert_eq!(note.note_text(), "- [x] todo\nplain");

    let bytes = "- [ ] todo\nplain".as_bytes();
    let mut file =
        FilePreview::complete("demo.md".into(), bytes.to_vec(), base("1", bytes), None).unwrap();
    let body = reader(&file).layout(AREA).body;
    let _ = file.mouse(AREA, event(DOWN, body.x + 3, body.y), 1);
    let _ = file.mouse(AREA, event(UP, body.x + 3, body.y), 1);
    assert_eq!(reader(&file).doc.current.text, "- [ ] todo\nplain");
}

#[test]
fn full_screen_split_button_emits_panel_intent() {
    let mut p = editing("text");
    let area = Rect::new(0, 0, 96, 12);
    let layout = reader(&p).layout(area);
    let y = area.y;
    let x = (0..area.width)
        .find(|&x| matches!(layout.hit(x, y), Some((Action::Panel, _))))
        .expect("panel button");
    assert!(matches!(p.mouse(area, event(DOWN, x, y), 1), Intent::Panel));
}

fn fallback_reader(
    open_error: Option<&str>,
    read: Result<crate::protocol::files::Data, String>,
) -> FilePreview {
    use crate::client::shell::{tests::snapshot, ClientShellConfig};
    let (title, text, line) = crate::client::remote_browser::preview_reply(open_error, read);
    let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    shell.set_snapshot(Box::new(snapshot()));
    shell.dock_available = true;
    shell.dock_visible = true;
    shell.dock_focused = true;
    shell.dock_instance_id = Some("native".into());
    shell.dock_layout_size = Some((106, 30));
    shell.show_remote_text(title, text, line);
    shell.file_preview.take().unwrap()
}

fn visible_body(r: &Reader, area: Rect) -> String {
    let mut buf = Buffer::empty(area);
    r.paint(&mut buf, area, &Palette::catppuccin(), &r.path);
    let body = r.layout(area).body;
    (body.y..body.bottom())
        .flat_map(|y| (body.x..body.right()).map(move |x| (x, y)))
        .map(|pos| buf[pos].symbol())
        .collect()
}

#[test]
fn read_only_click_preserves_the_system_error_and_scrolls_in_a_narrow_reader() {
    let area = Rect::new(0, 0, 24, 4);
    let reason = "Open file for reading and writing: Permission denied (os error 13)";
    let mut p = fallback_reader(
        Some(reason),
        Ok(crate::protocol::files::Data::Text {
            lines: vec!["original".into()],
            truncated: false,
        }),
    );
    let r = p.reader_mut().unwrap();
    r.doc.message = "Copied".into();
    let _ = r.mouse(area, event(DOWN, 2, area.bottom() - 1), 1);
    let _ = r.mouse(area, event(UP, 2, area.bottom() - 1), 1);
    assert_eq!(r.doc.message, reason);
    assert!(visible_body(r, area).contains("Open file"));
    for _ in 0..8 {
        let _ = r.mouse(area, event(MouseEventKind::ScrollDown, 4, 1), 3);
    }
    assert!(visible_body(r, area).contains("13)"));
    let _ = r.key(&TerminalKey::new(KeyCode::Esc, KeyModifiers::empty()));
    assert_eq!(r.doc.current.text, "original");
    assert!(!r.doc.editable() && !r.doc.dirty);
    assert!(matches!(r.popup, Popup::None));
}

#[test]
fn truncated_legacy_and_failed_reads_reach_the_details_button() {
    use crate::protocol::files::Data;
    let text = |truncated| {
        Ok(Data::Text {
            lines: vec!["preview".into()],
            truncated,
        })
    };
    for (reason, read, expected) in [
        (Some("Edit exceeds 64 KiB"), text(true), "Truncated preview"),
        (None, text(false), "Server does not support editing"),
        (
            Some("Open failed"),
            Err("Permission denied".into()),
            "Read file: Permission denied",
        ),
    ] {
        let mut p = fallback_reader(reason, read);
        let layout = reader(&p).layout(AREA);
        let y = AREA.bottom() - 1;
        let x = (0..AREA.width)
            .find(|&x| matches!(layout.hit(x, y), Some((Action::Details, _))))
            .unwrap();
        click(&mut p, x, y);
        let r = reader(&p);
        assert!(matches!(r.popup, Popup::Notice(0)));
        let painted = visible_body(r, AREA);
        assert!(painted.contains(expected), "{painted}");
        if let Some(reason) = reason {
            assert!(painted.contains(reason));
        }
        assert!(!r.doc.writable());
    }
}

#[test]
fn inspecting_a_failed_save_preserves_draft_and_cannot_resubmit() {
    let mut p = editing("base");
    p.paste("draft");
    let Intent::Save(request) = ctrl(&mut p, 's') else {
        panic!("expected save")
    };
    assert!(matches!(ctrl(&mut p, 's'), Intent::Handled));
    assert!(reader(&p).doc.saving());
    let reason = "Write file: No space left on device. Compare before retrying";
    let _ = p.saved(&request, Err(reason.into()));
    key(&mut p, KeyCode::F(1));
    assert!(matches!(reader(&p).popup, Popup::Notice(0)));
    assert!(matches!(ctrl(&mut p, 's'), Intent::Handled));
    assert!(reader(&p).doc.message.contains(reason));
    assert_eq!(reader(&p).doc.current.text, "draftbase");
    assert!(p.dirty() && !reader(&p).doc.saving());
}

#[test]
fn unknown_save_is_visible_without_input_and_details_do_not_retry() {
    let mut p = editing("base");
    p.paste("draft");
    let Intent::Save(request) = ctrl(&mut p, 's') else {
        panic!("expected save")
    };
    let reason = "Save result unknown. Reopen and compare before retrying";
    assert!(matches!(
        p.saved(&request, Err(reason.into())),
        Intent::Handled
    ));
    let area = Rect::new(0, 0, 28, 9);
    let layout = reader(&p).layout(area);
    p.reader_mut().unwrap().scroll(layout.body, 0);
    let visible = visible_body(reader(&p), area);
    assert!(visible.contains("unknown"));
    assert!(visible.contains("retrying"));
    let y = area.bottom() - 1;
    let x = (0..area.width)
        .find(|&x| matches!(layout.hit(x, y), Some((Action::Details, _))))
        .unwrap();
    let _ = p.mouse(area, event(DOWN, x, y), 1);
    assert!(matches!(reader(&p).popup, Popup::Notice(0)));
    assert!(matches!(ctrl(&mut p, 's'), Intent::Handled));
    key(&mut p, KeyCode::Esc);
    assert_eq!(reader(&p).doc.current.text, "draftbase");
    assert!(p.dirty() && !reader(&p).doc.saving());
}

#[test]
fn truncated_title_survives_long_feedback_and_keeps_details_clickable() {
    for width in [14, 18, 24, 52] {
        let area = Rect::new(0, 0, width, 12);
        let mut p = fallback_reader(
            Some("Edit exceeds 64 KiB"),
            Ok(crate::protocol::files::Data::Text {
                lines: vec!["remote-only content".into()],
                truncated: true,
            }),
        );
        let title = p.title.clone();
        let r = p.reader_mut().unwrap();
        let layout = r.layout(area);
        r.scroll(layout.body, 0);
        let mut buf = Buffer::empty(area);
        r.paint(&mut buf, area, &Palette::catppuccin(), &title);
        let header: String = (0..width).map(|x| buf[(x, 0)].symbol()).collect();
        assert!(header.contains("[truncated]"), "{width}: {header}");
        let y = area.bottom() - 1;
        let x = (0..width)
            .find(|&x| matches!(layout.hit(x, y), Some((Action::Details, _))))
            .unwrap();
        let _ = p.mouse(area, event(DOWN, x, y), 1);
        let _ = p.mouse(area, event(UP, x, y), 1);
        assert!(matches!(reader(&p).popup, Popup::Notice(0)));
        assert!(reader(&p).doc.message.contains("64 KiB"));
    }
}

fn editable_markdown(text: &str, live_preview: bool) -> FilePreview {
    let bytes = text.as_bytes();
    let mut preview =
        FilePreview::complete("demo.md".into(), bytes.to_vec(), base("1", bytes), None).unwrap();
    click(&mut preview, 2, AREA.bottom() - 1);
    if live_preview {
        preview.toggle_live_preview();
    }
    preview
}

#[test]
fn markdown_enter_continues_lists_and_exits_empty_items_in_both_modes() {
    for live_preview in [false, true] {
        let mut task = editable_markdown("- [x] done", live_preview);
        key(&mut task, KeyCode::End);
        key(&mut task, KeyCode::Enter);
        assert_eq!(reader(&task).doc.current.text, "- [x] done\n- [ ] ");
        key(&mut task, KeyCode::Enter);
        assert_eq!(reader(&task).doc.current.text, "- [x] done\n");
        let _ = ctrl(&mut task, 'z');
        assert_eq!(reader(&task).doc.current.text, "- [x] done\n- [ ] ");

        let mut unordered = editable_markdown("* item", live_preview);
        key(&mut unordered, KeyCode::End);
        key(&mut unordered, KeyCode::Enter);
        assert_eq!(reader(&unordered).doc.current.text, "* item\n* ");

        let mut ordered = editable_markdown("9) item", live_preview);
        key(&mut ordered, KeyCode::End);
        key(&mut ordered, KeyCode::Enter);
        assert_eq!(reader(&ordered).doc.current.text, "9) item\n10) ");
    }
}

#[test]
fn empty_nested_markdown_items_outdent_once_and_backspace_removes_the_marker() {
    for live_preview in [false, true] {
        let mut nested = editable_markdown("  - child", live_preview);
        key(&mut nested, KeyCode::End);
        key(&mut nested, KeyCode::Enter);
        assert_eq!(reader(&nested).doc.current.text, "  - child\n  - ");
        key(&mut nested, KeyCode::Enter);
        assert_eq!(reader(&nested).doc.current.text, "  - child\n- ");
        key(&mut nested, KeyCode::Enter);
        assert_eq!(reader(&nested).doc.current.text, "  - child\n");

        let mut tab_nested = editable_markdown("\t- child", live_preview);
        key(&mut tab_nested, KeyCode::End);
        key(&mut tab_nested, KeyCode::Enter);
        assert_eq!(reader(&tab_nested).doc.current.text, "\t- child\n\t- ");
        key(&mut tab_nested, KeyCode::Enter);
        assert_eq!(reader(&tab_nested).doc.current.text, "\t- child\n- ");

        let mut backspace = editable_markdown("  - [ ] ", live_preview);
        key(&mut backspace, KeyCode::End);
        key(&mut backspace, KeyCode::Backspace);
        assert!(reader(&backspace).doc.current.text.is_empty());
        let _ = ctrl(&mut backspace, 'z');
        assert_eq!(reader(&backspace).doc.current.text, "  - [ ] ");

        let mut regular = editable_markdown("- item", live_preview);
        key(&mut regular, KeyCode::End);
        key(&mut regular, KeyCode::Backspace);
        assert_eq!(reader(&regular).doc.current.text, "- ite");
    }
}

#[test]
fn markdown_list_edits_keep_crlf_and_do_not_continue_inside_fences_or_plain_text() {
    for live_preview in [false, true] {
        let mut crlf = editable_markdown("- item\r\nnext", live_preview);
        key(&mut crlf, KeyCode::End);
        key(&mut crlf, KeyCode::Enter);
        assert_eq!(reader(&crlf).doc.current.text, "- item\r\n- \r\nnext");
        key(&mut crlf, KeyCode::Enter);
        assert_eq!(reader(&crlf).doc.current.text, "- item\r\n\r\nnext");
        assert_eq!(reader(&crlf).doc.current.text.matches('\n').count(), 2);

        let mut fenced = editable_markdown("```md\n- code\n```", live_preview);
        let code_end = "```md\n- code".len();
        fenced
            .reader_mut()
            .unwrap()
            .doc
            .current
            .position(code_end, false);
        key(&mut fenced, KeyCode::Enter);
        assert_eq!(reader(&fenced).doc.current.text, "```md\n- code\n\n```");
    }

    let mut plain = editing("- item");
    key(&mut plain, KeyCode::End);
    key(&mut plain, KeyCode::Enter);
    assert_eq!(reader(&plain).doc.current.text, "- item\n");
}

#[test]
fn enter_inside_a_task_marker_keeps_the_checkbox_intact() {
    for live_preview in [false, true] {
        for cursor in [1, 2, 3, 4, 5] {
            let mut preview = editable_markdown("- [x] done", live_preview);
            preview
                .reader_mut()
                .unwrap()
                .doc
                .current
                .position(cursor, false);
            key(&mut preview, KeyCode::Enter);
            assert_eq!(reader(&preview).doc.current.text, "\n- [x] done");
        }

        let mut after_marker = editable_markdown("- [x] done", live_preview);
        after_marker
            .reader_mut()
            .unwrap()
            .doc
            .current
            .position("- [x] ".len(), false);
        key(&mut after_marker, KeyCode::Enter);
        assert_eq!(reader(&after_marker).doc.current.text, "- [x] \n- [ ] done");
    }
}

#[test]
fn split_panel_preview_updates_focus_without_losing_selection() {
    let mut note = FilePreview::note("Global".into(), "abc\ndef".into());
    {
        let reader = note.reader_mut().expect("note reader");
        reader.doc.editing = true;
        reader.doc.current.position(1, false);
    }
    let palette = Palette::catppuccin();
    note.set_panel_view(true, true);
    let layout = reader(&note).layout(AREA);
    note.reader_mut()
        .expect("note reader")
        .scroll(layout.body, 0);
    let mut focused = Buffer::empty(AREA);
    reader(&note).paint(&mut focused, AREA, &palette, "Global");
    let cursor_x = layout.body.x + 1;
    assert_ne!(focused[(layout.body.x, layout.body.y)].bg, palette.panel_bg);
    assert!(focused[(cursor_x, layout.body.y)]
        .modifier
        .contains(Modifier::REVERSED));
    let title_x = (0..AREA.width)
        .find(|&x| focused[(x, AREA.y)].symbol() == "G")
        .expect("title is visible");
    assert!(focused[(title_x, AREA.y)].modifier.contains(Modifier::BOLD));

    note.set_panel_view(false, true);
    let layout = reader(&note).layout(AREA);
    note.reader_mut()
        .expect("note reader")
        .scroll(layout.body, 0);
    let mut quiet = Buffer::empty(AREA);
    reader(&note).paint(&mut quiet, AREA, &palette, "Global");
    assert_eq!(quiet[(layout.body.x, layout.body.y)].bg, palette.panel_bg);
    assert!(!quiet[(cursor_x, layout.body.y)]
        .modifier
        .contains(Modifier::REVERSED));
    let title_x = (0..AREA.width)
        .find(|&x| quiet[(x, AREA.y)].symbol() == "G")
        .expect("title is visible");
    assert!(!quiet[(title_x, AREA.y)].modifier.contains(Modifier::BOLD));

    {
        let panel_reader = note.reader_mut().expect("note reader");
        panel_reader.doc.current.position(0, false);
        panel_reader.doc.current.position(1, true);
    }
    let selection = note.note_selection();
    let layout = reader(&note).layout(AREA);
    note.reader_mut()
        .expect("note reader")
        .scroll(layout.body, 0);
    let mut selected = Buffer::empty(AREA);
    reader(&note).paint(&mut selected, AREA, &palette, "Global");
    assert_eq!(note.note_selection(), selection);
    assert_ne!(
        selected[(layout.body.x, layout.body.y)].bg,
        palette.panel_bg
    );
    assert!(selected[(layout.body.x, layout.body.y)]
        .modifier
        .contains(Modifier::REVERSED));
    assert!(!selected[(layout.body.x + 1, layout.body.y)]
        .modifier
        .contains(Modifier::REVERSED));
}

#[test]
fn panel_note_close_uses_reader_close_intent_in_single_and_split_views() {
    let mut note = FilePreview::note("Global".into(), "text".into());
    let palette = Palette::catppuccin();
    note.set_panel_view(true, false);
    let mut host = FrameData::from_ratatui_buffer(&Buffer::empty(AREA), None);
    note.compose(&mut host, AREA, &palette, Ok(()));
    assert!(note.cached.is_some());
    note.set_panel_view(true, false);
    assert!(note.cached.is_some());

    note.paste("draft ");
    let layout = reader(&note).layout(AREA);
    let body = layout.body;
    let _ = note.mouse(AREA, event(DOWN, body.x, body.y), 1);
    let _ = note.mouse(AREA, event(DRAG, body.x + 2, body.y), 1);
    let _ = note.mouse(AREA, event(UP, body.x + 2, body.y), 1);
    let selection = note.note_selection();
    assert!(!selection.is_empty());
    let draft = note.note_text().to_owned();
    note.reader_mut().expect("note reader").doc.message = "Save failed: retry".into();
    let close = (0..AREA.width)
        .find_map(|x| match layout.hit(x, AREA.y) {
            Some((Action::Close, area)) => Some(area),
            _ => None,
        })
        .expect("single view close control");
    assert!((0..close.x).any(|x| matches!(layout.hit(x, AREA.y), Some((Action::Find, _)))));
    let mut normal = Buffer::empty(AREA);
    reader(&note).paint(&mut normal, AREA, &palette, "Global");
    let close_x = (close.x..close.right())
        .find(|&x| normal[(x, close.y)].symbol() == "×")
        .expect("visible close glyph");
    let _ = note.mouse(AREA, event(MouseEventKind::Moved, close_x, close.y), 1);
    let mut hovered = Buffer::empty(AREA);
    reader(&note).paint(&mut hovered, AREA, &palette, "Global");
    assert_ne!(
        normal[(close_x, close.y)].bg,
        hovered[(close_x, close.y)].bg
    );
    assert_eq!(hovered[(close_x, close.y)].bg, palette.accent);
    assert!(matches!(
        note.mouse(AREA, event(DOWN, close_x, close.y), 1),
        Intent::Close
    ));
    assert_eq!(note.note_text(), draft);
    assert_eq!(note.note_selection(), selection);
    assert_eq!(reader(&note).doc.message, "Save failed: retry");

    let _ = ctrl(&mut note, 'f');
    assert!(matches!(reader(&note).popup, Popup::Find));
    assert!(matches!(
        note.mouse(AREA, event(DOWN, close_x, close.y), 1),
        Intent::Close
    ));
    assert!(matches!(reader(&note).popup, Popup::Find));
    key(&mut note, KeyCode::Esc);

    note.compose(&mut host, AREA, &palette, Ok(()));
    assert!(note.cached.is_some());
    note.set_panel_view(false, true);
    assert!(note.cached.is_none());
    let layout = reader(&note).layout(AREA);
    let close = (0..AREA.width)
        .find_map(|x| match layout.hit(x, AREA.y) {
            Some((Action::Close, area)) => Some((x, area.y)),
            _ => None,
        })
        .expect("split view close control");
    assert!(matches!(
        note.mouse(AREA, event(DOWN, close.0, close.1), 1),
        Intent::Close
    ));
}

#[test]
fn embedded_split_file_close_ignores_dirty_and_saving_state() {
    for saving in [false, true] {
        let mut file = editing("text");
        file.paste("draft");
        if saving {
            assert!(matches!(ctrl(&mut file, 's'), Intent::Save(_)));
            assert!(reader(&file).doc.saving());
        }
        file.set_panel_view(false, true);
        let layout = reader(&file).layout(AREA);
        let close_x = (0..AREA.width)
            .find(|&x| matches!(layout.hit(x, AREA.y), Some((Action::Close, _))))
            .expect("split view close control");
        assert!(matches!(
            file.mouse(AREA, event(DOWN, close_x, AREA.y), 1),
            Intent::Close
        ));
        assert!(!file.take_panel_file_tab_close());
    }

    let mut single = editing("text");
    single.paste("draft");
    single.set_panel_view(true, false);
    let layout = reader(&single).layout(AREA);
    let close_x = (0..AREA.width)
        .find(|&x| matches!(layout.hit(x, AREA.y), Some((Action::Close, _))))
        .expect("single file close control");
    assert!(matches!(
        single.mouse(AREA, event(DOWN, close_x, AREA.y), 1),
        Intent::Handled
    ));
    assert!(matches!(reader(&single).popup, Popup::Confirm));

    let mut standalone = editing("text");
    standalone.paste("draft");
    assert!(matches!(standalone.request_close(), Intent::Handled));
    assert!(matches!(reader(&standalone).popup, Popup::Confirm));
}

#[test]
fn explicit_panel_file_tab_discard_and_save_remain_tab_closes() {
    let mut discard = editing("text");
    discard.paste("draft");
    discard.set_panel_view(false, true);
    assert!(matches!(
        discard.request_panel_file_tab_close(),
        Intent::Handled
    ));
    let confirm_discard = TerminalKey::new(KeyCode::Char('d'), KeyModifiers::empty());
    assert!(matches!(discard.key(&confirm_discard), Intent::Close));
    assert!(discard.take_panel_file_tab_close());

    let mut save = editing("text");
    save.paste("draft");
    save.set_panel_view(false, true);
    assert!(matches!(
        save.request_panel_file_tab_close(),
        Intent::Handled
    ));
    let Intent::Save(request) = ctrl(&mut save, 's') else {
        panic!("save confirmation")
    };
    let version = base("saved", &request.bytes);
    assert!(matches!(save.saved(&request, Ok(version)), Intent::Close));
    assert!(save.take_panel_file_tab_close());
}

#[test]
fn panel_note_reserves_scope_draft_and_gap_before_toolbar() {
    let mut note = FilePreview::note("repo".into(), "text".into());
    note.set_panel_view(true, true);
    note.paste("draft");
    let palette = Palette::catppuccin();
    for (scope, name, width, label, overflow) in [
        ("Workspace", "repo", 36, "Workspace · repo", false),
        ("Workspace", "repo", 35, "Workspace · repo", true),
        ("Workspace", "repo", 28, "Workspace · repo", true),
        ("Workspace", "repo", 20, "W·repo", true),
        ("Tab", "1", 20, "Tab · 1", true),
        ("Tab", "1", 28, "Tab · 1", false),
    ] {
        note.set_panel_note_title(name, Some(scope), palette.accent);
        let area = Rect::new(0, 0, width, 12);
        let mut buf = Buffer::empty(area);
        let r = reader(&note);
        r.paint(&mut buf, area, &palette, &note.title);
        let header: String = (0..width).map(|x| buf[(x, 0)].symbol()).collect();
        assert!(header.contains(&format!("● {label} ")), "{width}: {header}");
        let layout = r.layout(area);
        assert!(matches!(layout.hit(width - 2, 0), Some((Action::Close, _))));
        if overflow {
            assert_eq!(buf[(width - 3, 0)].symbol(), "⋯");
            assert!(matches!(layout.hit(width - 3, 0), Some((Action::More, _))));
            assert!(layout.hit(width - 4, 0).is_none());
        } else {
            for action in [Action::Undo, Action::Redo, Action::Save, Action::Find] {
                assert!((0..width).any(|x| layout.hit(x, 0).is_some_and(|(a, _)| a == action)));
            }
        }
    }
}

#[test]
fn narrow_toolbar_keeps_save_and_find_separated_and_overflows_when_needed() {
    let single_area = Rect::new(0, 0, 20, 12);
    let mut single = FilePreview::note("Global".into(), "text".into());
    single.paste("draft");
    let layout = reader(&single).layout(single_area);
    for action in [Action::Save, Action::Find, Action::Close] {
        assert!((0..single_area.width).any(|x| layout
            .hit(x, single_area.y)
            .is_some_and(|(a, _)| a == action)));
    }
    assert!(matches!(
        layout.hit(single_area.right() - 2, single_area.y),
        Some((Action::Close, _))
    ));

    let narrow = Rect::new(0, 0, 28, 12);
    let mut note = FilePreview::note("Global".into(), "text".into());
    note.reader_mut().expect("note reader").doc.editing = true;
    note.set_panel_view(true, true);
    let layout = reader(&note).layout(narrow);
    let save = (0..narrow.width)
        .find_map(|x| match layout.hit(x, narrow.y) {
            Some((Action::Save, area)) => Some(area),
            _ => None,
        })
        .expect("inline Save");
    let find = (0..narrow.width)
        .find_map(|x| match layout.hit(x, narrow.y) {
            Some((Action::Find, area)) => Some(area),
            _ => None,
        })
        .expect("inline Find");
    let close = (0..narrow.width)
        .find_map(|x| match layout.hit(x, narrow.y) {
            Some((Action::Close, area)) => Some(area),
            _ => None,
        })
        .expect("split view close");
    assert_eq!(save.right(), find.x);
    assert_eq!(find.right(), close.x);
    let mut painted = Buffer::empty(narrow);
    reader(&note).paint(&mut painted, narrow, &Palette::catppuccin(), "Global");
    assert_eq!(painted[(save.right() - 1, narrow.y)].symbol(), " ");
    assert_eq!(painted[(find.right() - 1, narrow.y)].symbol(), " ");

    let mut file = editing("text");
    file.paste("draft");
    let compact = Rect::new(0, 0, 20, 12);
    let standalone_layout = reader(&file).layout(compact);
    assert!((0..compact.width)
        .all(|x| !matches!(standalone_layout.hit(x, compact.y), Some((Action::More, _)))));
    file.set_panel_view(false, true);
    let layout = reader(&file).layout(compact);
    let more = (0..compact.width)
        .find(|&x| matches!(layout.hit(x, compact.y), Some((Action::More, _))))
        .expect("overflow menu control");
    assert!((0..compact.width).all(|x| {
        !matches!(
            layout.hit(x, compact.y),
            Some((Action::Save | Action::Find | Action::Undo | Action::Redo, _))
        )
    }));
    assert!(matches!(
        file.mouse(compact, event(DOWN, more, compact.y), 1),
        Intent::Handled
    ));
    assert!(matches!(reader(&file).popup, Popup::More));
    let _ = file.key(&TerminalKey::new(KeyCode::Down, KeyModifiers::empty()));
    let Intent::Save(request) = file.key(&TerminalKey::new(KeyCode::Enter, KeyModifiers::empty()))
    else {
        panic!("overflow Save action should use the existing save intent")
    };
    assert!(String::from_utf8(request.bytes).unwrap().contains("draft"));
}

#[test]
fn reader_hides_scroll_track_when_all_rows_fit() {
    let note = FilePreview::note("Global".into(), "short".into());
    let layout = reader(&note).layout(AREA);
    assert!(!layout.bar.is_empty());
    let mut painted = Buffer::empty(AREA);
    reader(&note).paint(&mut painted, AREA, &Palette::catppuccin(), "Global");
    assert!((layout.bar.y..layout.bar.bottom())
        .all(|y| { !matches!(painted[(layout.bar.x, y)].symbol(), "│" | "█") }));

    let bytes = b"short";
    let standalone =
        FilePreview::complete("demo".into(), bytes.to_vec(), base("1", bytes), None).unwrap();
    let layout = reader(&standalone).layout(AREA);
    let mut painted = Buffer::empty(AREA);
    reader(&standalone).paint(&mut painted, AREA, &Palette::catppuccin(), "demo");
    assert!((layout.bar.y..layout.bar.bottom()).any(|y| painted[(layout.bar.x, y)].symbol() == "│"));
}

#[test]
fn path_drop_uses_scrolled_wrapped_body_coordinates_and_rejects_controls() {
    let mut note = FilePreview::note(
        "Global".into(),
        "a界\tbcdefghijZ\nlast e\u{301}x\nthird\nfourth\nfifth".into(),
    );
    let area = Rect::new(10, 20, 16, 5);
    let layout = {
        let r = note.reader_mut().unwrap();
        r.note_line_numbers = true;
        let layout = r.layout(Rect::new(0, 0, area.width, area.height));
        r.scroll(layout.body, 0);
        layout
    };
    let body_point = |column: u16, row: u16| {
        (
            area.x + layout.body.x + column,
            area.y + layout.body.y + row,
        )
    };
    assert_eq!(layout.body.width, 11);
    assert_eq!(note.path_drop_offset(area, body_point(0, 0)), Some(0));
    assert_eq!(note.path_drop_offset(area, body_point(1, 0)), Some(1));
    assert_eq!(note.path_drop_offset(area, body_point(2, 0)), Some(1));
    assert_eq!(note.path_drop_offset(area, body_point(3, 0)), Some(4));
    assert_eq!(note.path_drop_offset(area, body_point(4, 0)), Some(5));
    assert_eq!(note.path_drop_offset(area, body_point(1, 1)), Some(13));
    assert_eq!(note.path_drop_offset(area, body_point(4, 1)), Some(15));
    assert_eq!(note.path_drop_offset(area, body_point(5, 2)), Some(21));
    assert_eq!(note.path_drop_offset(area, body_point(6, 2)), Some(24));
    assert_eq!(note.path_drop_offset(area, (area.x, area.y)), None);
    assert_eq!(
        note.path_drop_offset(area, (area.x + layout.gutter.x, area.y + layout.gutter.y)),
        None
    );
    let resized = Rect::new(area.x, area.y, area.width + 3, area.height);
    assert_eq!(note.path_drop_offset(resized, body_point(0, 0)), None);

    note.reader_mut().unwrap().scroll(layout.body, 2);
    assert_eq!(note.path_drop_offset(area, body_point(5, 0)), Some(21));
    note.reader_mut().unwrap().popup = Popup::Find;
    assert_eq!(note.path_drop_offset(area, body_point(0, 0)), None);
    assert!(!note.insert_paths_at(0, "x"));
    let r = note.reader_mut().unwrap();
    r.popup = Popup::None;
    r.doc.editing = false;
    assert_eq!(note.path_drop_offset(area, body_point(0, 0)), None);
    assert!(!note.insert_paths_at(0, "x"));

    let mut short = FilePreview::note("Global".into(), "x".into());
    let layout = {
        let r = short.reader_mut().unwrap();
        let layout = r.layout(Rect::new(0, 0, area.width, area.height));
        r.scroll(layout.body, 0);
        layout
    };
    assert_eq!(
        short.path_drop_offset(area, (area.x + layout.body.x, area.y + layout.body.y + 2)),
        Some(1)
    );
}

#[test]
fn path_drop_inserts_one_undoable_edit_without_replacing_selection() {
    let mut note = FilePreview::note("Global".into(), "alpha 界 beta".into());
    {
        let r = note.reader_mut().unwrap();
        r.doc.current.anchor = 0;
        r.doc.current.cursor = 5;
        r.measure();
    }
    let offset = "alpha 界 ".len();
    let paths = "'/one path' '/two'";
    assert!(note.insert_paths_at(offset, paths));
    assert_eq!(note.note_text(), "alpha 界 '/one path' '/two'beta");
    assert!(note.dirty());
    let _ = ctrl(&mut note, 'z');
    assert_eq!(note.note_text(), "alpha 界 beta");
    assert_eq!(note.note_selection(), 0..5);
    assert!(!note.dirty());
    let _ = note.key(&TerminalKey::new(
        KeyCode::Char('z'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    ));
    assert_eq!(note.note_text(), "alpha 界 '/one path' '/two'beta");

    let mut file = editing("a界e\u{301}");
    assert!(!file.insert_paths_at(2, "x"));
    assert!(!file.insert_paths_at("a界e".len(), "x"));
    assert!(!file.insert_paths_at(0, "\u{1b}"));
    assert_eq!(reader(&file).doc.current.text, "a界e\u{301}");
    assert!(file.insert_paths_at("a界".len(), "/remote/path"));
    assert_eq!(reader(&file).doc.current.text, "a界/remote/pathe\u{301}");
    assert!(file.dirty());
    assert!(file.reader_mut().unwrap().doc.save().is_some());
    assert!(!file.insert_paths_at(0, "x"));
}

#[test]
fn path_drop_rejects_transformed_markdown_and_accepts_visible_source() {
    let mut note = FilePreview::note(
        "Global".into(),
        "first\n# heading\nplain\n**bold**\n```\ncode\n```".into(),
    );
    note.toggle_live_preview();
    let area = Rect::new(8, 5, 30, 12);
    let body = {
        let r = note.reader_mut().unwrap();
        let layout = r.layout(Rect::new(0, 0, area.width, area.height));
        r.scroll(layout.body, 0);
        layout.body
    };
    let point = |column: u16, row: u16| (area.x + body.x + column, area.y + body.y + row);
    assert_eq!(note.path_drop_offset(area, point(1, 0)), Some(1));
    assert_eq!(note.path_drop_offset(area, point(1, 1)), None);
    assert_eq!(
        note.path_drop_offset(area, point(1, 2)),
        Some("first\n# heading\np".len())
    );
    assert_eq!(note.path_drop_offset(area, point(1, 3)), None);
    assert_eq!(
        note.path_drop_offset(area, point(1, 5)),
        Some("first\n# heading\nplain\n**bold**\n```\nc".len())
    );
    note.toggle_live_preview();
    assert_eq!(
        note.path_drop_offset(area, point(1, 1)),
        Some("first\n#".len())
    );
}
