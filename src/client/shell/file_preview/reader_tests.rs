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
            assert_eq!(sample.symbol(), "⣿");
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
