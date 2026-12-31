//! Run with cargo test --locked --release file_preview::profile:: -- --ignored --nocapture
//! Timings are observations. Assert the work and its results, never machine speed.
use super::*;
use crate::protocol::files::edit::LIMIT;
use crossterm::event::{KeyModifiers, MouseButton};
use std::{hint::black_box, io::Write, time::Instant};

const AREA: Rect = Rect::new(0, 0, 120, 36);
const TITLE: &str = "profile.rs";

fn measure<T>(case: &str, stage: &str, count: usize, work: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let result = black_box(work());
    let ns = start.elapsed().as_nanos();
    println!(
        "reader {case} {stage} count={count} total_ns={ns} mean_ns={}",
        ns / count as u128
    );
    result
}

fn open(case: &str, text: &str) -> FilePreview {
    if text.len() <= LIMIT {
        let bytes = text.as_bytes().to_vec();
        let baseline = Baseline {
            source: "profile".into(),
            version: "1".into(),
            byte_len: bytes.len() as u64,
        };
        return measure(case, "open_complete", 1, || {
            FilePreview::complete(TITLE.into(), bytes, baseline, None).unwrap()
        });
    }

    let root = std::env::temp_dir().canonicalize().unwrap();
    let name = format!("herdr-profile-{}.rs", std::process::id());
    let path = root.join(&name);
    std::fs::File::create_new(&path)
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    let preview = measure(case, "open_local_preview", 1, || {
        let mut preview = FilePreview {
            standalone: false,
            title: TITLE.into(),
            origin: None,
            body: Body::Message(String::new()),
            cached: None,
        };
        preview.show(preview::load_workspace(&root, name.as_ref()));
        preview
    });
    std::fs::remove_file(path).unwrap();
    preview
}

fn profile(case: &str, budget: usize) {
    let row = "let value = 42; // 中文🙂 e\u{301}\t some source text\r\n";
    let block = format!("// Needle\n{}", row.repeat(32));
    let matches = budget / block.len();
    let text = block.repeat(matches);
    let palette = Palette::catppuccin();
    let mut buf = Buffer::empty(AREA);
    let mut preview = open(case, &text);
    let r = preview.reader_mut().expect("text reader");
    assert_eq!(r.doc.current.text, text);
    assert_eq!(r.syntax().unwrap().name, "Rust");
    measure(case, "first_layout_paint", 1, || {
        r.scroll(r.layout(AREA).body, 0);
        r.paint(&mut buf, AREA, &palette, TITLE);
        black_box(&buf);
    });
    let spans = r.colors.len();
    println!(
        "reader {case} bytes={} rows={} spans={spans} area={AREA:?}",
        text.len(),
        r.starts.len()
    );
    // Oversized local previews intentionally skip syntax analysis.
    assert_eq!(spans == 0, budget > LIMIT);
    measure(case, "recolor", 5, || {
        for _ in 0..5 {
            r.recolor();
            black_box(&r.colors);
        }
    });
    assert_eq!(r.colors.len(), spans);
    let cached = r.colors.as_ptr();
    r.find.query = "Needle".into();
    measure(case, "search", 10, || {
        for _ in 0..10 {
            r.find.scan(&r.doc.current.text, 0);
            black_box(&r.find.hits);
        }
    });
    assert_eq!(r.find.error, None);
    assert_eq!(r.find.hits.len(), matches);
    r.popup = Popup::Find;
    let layout = r.layout(AREA);
    let map = layout.map;
    assert!(!map.is_empty());
    measure(case, "scroll_paint_cached", 40, || {
        for i in 0..40 {
            r.scroll(layout.body, if i < 20 { 3 } else { -3 });
            r.paint(&mut buf, AREA, &palette, TITLE);
            black_box(&buf);
            if i == 19 {
                assert!(r.top > 0);
            }
        }
    });
    assert_eq!(r.top, 0);
    assert_eq!(r.colors.as_ptr(), cached);
    assert!((map.y..map.bottom()).any(|y| buf[(map.x, y)].fg == palette.yellow));
    r.popup = Popup::None;
    let layout = r.layout(AREA);
    let map = layout.map;
    assert!(!map.is_empty());
    let left = MouseButton::Left;
    let mut point = |kind, row| {
        let event = MouseEvent {
            kind,
            column: map.x,
            row,
            modifiers: KeyModifiers::empty(),
        };
        assert!(matches!(r.mouse(AREA, event, 1), Intent::Handled));
        r.paint(&mut buf, AREA, &palette, TITLE);
        black_box(&buf);
    };
    measure(
        case,
        "minimap_drag_paint",
        usize::from(map.height) + 1,
        || {
            point(MouseEventKind::Down(left), map.y);
            for y in map.y + 1..map.bottom() {
                point(MouseEventKind::Drag(left), y);
            }
            point(MouseEventKind::Up(left), map.bottom() - 1);
        },
    );
    assert_eq!(r.starts.len() - 1 - r.top, r.height / 2);
    assert_eq!(buf[(map.x, map.bottom() - 1)].bg, palette.surface1);
    assert_eq!(buf[(layout.bar.x, layout.bar.y)].symbol(), "│");
    assert_eq!(r.colors.as_ptr(), cached);
    measure(case, "close_drop", 1, || {
        assert!(matches!(preview.request_close(), Intent::Close));
        drop(preview);
    });
}

#[test]
#[ignore = "isolated release-mode reader timing"]
fn workbench_reader_profile() {
    profile("ordinary", 8 * 1024);
    profile("near_edit_limit", LIMIT);
    profile("near_preview_limit", 2 * 1024 * 1024);
}
