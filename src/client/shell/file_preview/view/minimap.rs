//! A bounded projection of the reader's visual rows into Braille cells.
use super::*;
use ratatui::style::Color;

const DOTS: [[u8; 2]; 4] = [[1, 8], [2, 16], [4, 32], [64, 128]];
// The Markdown renderer searches preceding lines and table blocks. Never run
// that unbounded search for each sampled row of a large document.
const MARKDOWN_BYTES: usize = 32 * 1024;
const MARKDOWN_LINES: usize = 256;
const LOCAL_LINE_BYTES: usize = 8 * 1024;
const LOCAL_TABLE_LINES: usize = 64;

#[derive(Clone, Copy)]
struct Cell {
    dots: u8,
    colors: [Color; 8],
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            dots: 0,
            colors: [Color::Reset; 8],
        }
    }
}

impl Cell {
    fn mark(&mut self, x: usize, y: usize, color: Color, normal: Color) {
        let bit = DOTS[y][x];
        let slot = y * 2 + x;
        if self.dots & bit == 0 || (self.colors[slot] == normal && color != normal) {
            self.colors[slot] = color;
        }
        self.dots |= bit;
    }

    fn color(&self, normal: Color) -> Color {
        // A terminal cell has only one foreground. Prefer the most common
        // syntax color when several dots share a cell, otherwise use text.
        let mut best = normal;
        let mut count = 0;
        for (i, color) in self.colors.iter().copied().enumerate() {
            if self.dots & DOTS[i / 2][i % 2] == 0 || color == normal {
                continue;
            }
            let votes = self
                .colors
                .iter()
                .enumerate()
                .filter(|(j, other)| self.dots & DOTS[*j / 2][*j % 2] != 0 && **other == color)
                .count();
            if votes > count {
                best = color;
                count = votes;
            }
        }
        best
    }
}

pub(super) struct Sampler {
    row: Buffer,
    cells: Vec<Cell>,
}

impl Sampler {
    pub(super) fn new(width: u16, map_width: u16) -> Self {
        let width = if map_width == 0 { 0 } else { width };
        Self {
            row: Buffer::empty(Rect::new(0, 0, width, 1)),
            cells: vec![Cell::default(); usize::from(map_width)],
        }
    }

    fn sample(&mut self, reader: &Reader, start: usize, dot_y: usize, p: &Palette) {
        let width = usize::from(reader.width);
        let dots = self.cells.len() * 2;
        if width == 0 || dots == 0 {
            return;
        }
        self.row.reset();
        let base = Style::default().fg(p.text).bg(p.panel_bg);
        let area = self.row.area;
        self.row.set_style(area, base);
        paint_sample(reader, start, &mut self.row, base);

        let mut column = 0;
        while column < width {
            let cell = &self.row[(column as u16, 0)];
            let symbol = cell.symbol();
            let span = symbol.width().max(1).min(width - column);
            if !symbol.chars().all(char::is_whitespace) {
                let first = column * dots / width;
                let end = ((column + span) * dots).div_ceil(width).min(dots);
                let color = if reader.popup.search() && cell.bg == Color::Yellow {
                    p.yellow
                } else {
                    cell.fg
                };
                for dot_x in first..end {
                    self.cells[dot_x / 2].mark(dot_x % 2, dot_y, color, p.text);
                }
            }
            column += span;
        }
    }

    pub(super) fn paint_row(
        &mut self,
        reader: &Reader,
        buf: &mut Buffer,
        area: Rect,
        rows: Range<usize>,
        in_view: bool,
        p: &Palette,
    ) {
        self.cells.fill(Cell::default());
        let count = rows.len().min(4);
        for dot_y in 0..count {
            // Include both ends of a long bucket without revisiting a row.
            let offset = if count == 1 {
                0
            } else {
                dot_y * (rows.len() - 1) / (count - 1)
            };
            self.sample(reader, reader.starts[rows.start + offset], dot_y, p);
        }
        for (x, cell) in self.cells.iter().enumerate() {
            let symbol = if cell.dots == 0 {
                ' '
            } else {
                char::from_u32(0x2800 + u32::from(cell.dots)).unwrap_or(' ')
            };
            let mut style = Style::default().fg(cell.color(p.text));
            if in_view {
                style = style.bg(p.surface1);
            }
            buf[(area.x + x as u16, area.y)]
                .set_char(symbol)
                .set_style(style);
        }
    }
}

fn paint_sample(reader: &Reader, start: usize, row: &mut Buffer, base: Style) {
    let text = &reader.doc.current.text;
    if !reader.live_preview || reader.popup.search() || !reader.doc.current.selection().is_empty() {
        reader.draw_source_row(start, row, 0, 0, base);
        return;
    }
    if text.len() <= MARKDOWN_BYTES && reader.doc.lines.len() <= MARKDOWN_LINES {
        reader.draw_row(start, row, 0, 0, base);
        return;
    }

    // Render large documents from bounded local context instead of repeatedly
    // scanning the entire prefix in Markdown's fence and table parser.
    let line = reader.doc.line(start);
    let current = reader.doc.line(reader.doc.current.cursor);
    if !reader.markdown_active()
        || reader.doc.lines[line] != start
        || (reader.doc.editable() && line == current)
    {
        reader.draw_source_row(start, row, 0, 0, base);
        return;
    }
    let end = reader.doc.end(line);
    let raw = &text[start..end];
    let color = reader
        .colors
        .partition_point(|(range, _)| range.end <= start);
    let fenced = reader.colors.get(color).is_some_and(|(range, color)| {
        *color == Color::DarkGray
            && range.start == start
            && range.end == end
            && !raw.is_empty()
            && raw != ">"
    });
    let spans_complete = reader.colors.len() < 32 * 1024
        || reader
            .colors
            .last()
            .is_some_and(|(range, _)| range.start > start);
    if raw.len() <= LOCAL_LINE_BYTES && spans_complete {
        let display = if fenced {
            fenced_line(reader, line, raw)
        } else if raw.contains('|') {
            table_line(reader, line)
        } else {
            markdown::display_line(raw, &[0], 0, usize::from(reader.width))
        };
        if let Some(display) =
            display.filter(|display| display.width() <= usize::from(reader.width))
        {
            display.paint(row, 0, 0, usize::from(reader.width), base);
            return;
        }
    }
    reader.draw_source_row(start, row, 0, 0, base);
}

fn local_line(reader: &Reader, line: usize) -> Option<&str> {
    let start = *reader.doc.lines.get(line)?;
    let end = reader.doc.end(line);
    if end - start > LOCAL_LINE_BYTES {
        return None;
    }
    Some(&reader.doc.current.text[start..end])
}

fn fenced_line(reader: &Reader, line: usize, raw: &str) -> Option<markdown::DisplayLine> {
    // An opening or closing marker needs its preceding fence state. Keep its
    // source style when the bounded context cannot prove that state.
    let trimmed = raw.trim_start();
    if raw.contains('\t')
        || raw.contains("![")
        || trimmed.starts_with("```")
        || trimmed.starts_with("~~~")
    {
        return None;
    }
    let mut bytes = 0;
    for previous in (line.saturating_sub(MARKDOWN_LINES)..line).rev() {
        let text = local_line(reader, previous)?;
        bytes += text.len();
        if bytes > MARKDOWN_BYTES {
            return None;
        }
        let marker = text.trim_start();
        if marker.starts_with("```") || marker.starts_with("~~~") {
            let ticks = marker.chars().take_while(|&c| c == '`' || c == '~').count();
            let lang = marker[ticks..].split_whitespace().next().unwrap_or("");
            if lang.eq_ignore_ascii_case("mermaid") {
                return None;
            }
            return Some(markdown::DisplayLine {
                text: raw.to_owned(),
                base: Some(markdown::Kind::CodeBlock),
                spans: Vec::new(),
            });
        }
    }
    None
}

fn table_line(reader: &Reader, line: usize) -> Option<markdown::DisplayLine> {
    let candidate =
        |index| local_line(reader, index).map(|raw| !raw.trim().is_empty() && raw.contains('|'));
    let mut first = line;
    let mut last = line;
    while first > 0 && candidate(first - 1)? {
        first -= 1;
        if last - first >= LOCAL_TABLE_LINES
            || reader.doc.next_line(last) - reader.doc.lines[first] > MARKDOWN_BYTES
        {
            return None;
        }
    }
    while last + 1 < reader.doc.lines.len() && candidate(last + 1)? {
        last += 1;
        if last - first >= LOCAL_TABLE_LINES
            || reader.doc.next_line(last) - reader.doc.lines[first] > MARKDOWN_BYTES
        {
            return None;
        }
    }
    let start = reader.doc.lines[first];
    let end = reader.doc.next_line(last);
    if end - start > MARKDOWN_BYTES {
        return None;
    }
    let offsets: Vec<usize> = reader.doc.lines[first..=last]
        .iter()
        .map(|&position| position - start)
        .collect();
    markdown::display_line(
        &reader.doc.current.text[start..end],
        &offsets,
        line - first,
        usize::from(reader.width),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reader(path: &str, text: &str, width: u16) -> Reader {
        let mut reader = Reader::source(path, text.to_owned(), 0);
        reader.scroll(Rect::new(0, 0, width, 8), 0);
        reader
    }

    #[test]
    fn preserves_indent_tabs_wide_columns_and_text_after_column_32() {
        let palette = Palette::catppuccin();
        let r = reader("x", " \t界X", 16);
        let mut map = Sampler::new(16, 8);
        map.sample(&r, r.starts[0], 0, &palette);
        assert_eq!(map.cells[0].dots, 0);
        assert_eq!(map.cells[1].dots, 0);
        assert_eq!(map.cells[2].dots, 1 | 8);
        assert_eq!(map.cells[3].dots, 1);

        let r = reader("x", &format!("{}X", " ".repeat(40)), 64);
        let mut map = Sampler::new(64, 8);
        map.sample(&r, r.starts[0], 0, &palette);
        assert!(map.cells[..5].iter().all(|cell| cell.dots == 0));
        assert_eq!(map.cells[5].dots, 1);
    }

    #[test]
    fn samples_visual_wraps_and_distributes_bucket_rows_into_four_dots() {
        let palette = Palette::catppuccin();
        let r = reader("x", "        ABC", 8);
        assert_eq!(r.starts.len(), 2);
        let mut map = Sampler::new(8, 4);
        map.sample(&r, r.starts[1], 0, &palette);
        assert_eq!(map.cells[0].dots, 1 | 8);
        assert_eq!(map.cells[1].dots, 1);

        let r = reader("x", "A\n B\n  C\n   D\n    E\n     F\n      G", 8);
        let mut map = Sampler::new(8, 4);
        let area = Rect::new(0, 0, 4, 1);
        let mut buffer = Buffer::empty(area);
        map.paint_row(&r, &mut buffer, area, 0..7, false, &palette);
        assert_eq!(buffer[(0, 0)].symbol(), "⠁");
        assert_eq!(buffer[(1, 0)].symbol(), "⠂");
        assert_eq!(buffer[(2, 0)].symbol(), "⠄");
        assert_eq!(buffer[(3, 0)].symbol(), "⡀");
    }

    #[test]
    fn uses_rendered_markdown_and_its_foreground_color() {
        let palette = Palette::catppuccin();
        let mut r = reader("x.md", "# abc\n- [ ] next", 16);
        r.live_preview = true;
        let mut map = Sampler::new(16, 8);
        map.sample(&r, r.starts[0], 0, &palette);
        assert_eq!(map.cells[0].dots, 1 | 8);
        assert_eq!(map.cells[1].dots, 1);
        assert_eq!(map.cells[0].color(palette.text), Color::Cyan);
    }

    #[test]
    fn uses_source_highlight_colors_and_keeps_search_and_viewport_marks() {
        let palette = Palette::catppuccin();
        let mut r = reader("x", "a b", 16);
        r.colors = vec![(0..1, Color::Red), (2..3, Color::Green)];
        let mut map = Sampler::new(16, 8);
        map.sample(&r, r.starts[0], 0, &palette);
        assert_eq!(map.cells[0].color(palette.text), Color::Red);
        assert_eq!(map.cells[1].color(palette.text), Color::Green);

        let mut r = Reader::source("x", "line\n".repeat(40), 0);
        r.popup = Popup::Find;
        r.find.hits.push(0..4);
        let area = Rect::new(0, 0, 96, 12);
        let layout = r.layout(area);
        r.scroll(layout.body, 0);
        let mut buffer = Buffer::empty(area);
        r.paint(&mut buffer, area, &palette, "x");
        assert_eq!(buffer[(layout.bar.x, layout.bar.y)].fg, palette.yellow);
        assert_eq!(buffer[(layout.map.x, layout.map.y)].bg, palette.surface1);
    }

    #[test]
    fn large_markdown_headings_keep_their_rendered_shape() {
        let palette = Palette::catppuccin();
        let text = format!("{}# abc", "paragraph\n".repeat(MARKDOWN_LINES + 1));
        let mut r = reader("x.md", &text, 16);
        r.live_preview = true;
        let start = *r.starts.last().expect("last row");
        let mut map = Sampler::new(16, 8);
        map.sample(&r, start, 0, &palette);
        assert_eq!(map.cells[0].dots, 1 | 8);
        assert_eq!(map.cells[1].dots, 1);
        assert_eq!(map.cells[0].color(palette.text), Color::Cyan);
    }

    #[test]
    fn bounded_markdown_context_matches_body_for_tables_and_fenced_content() {
        let prefix = MARKDOWN_LINES + 1;
        let text = format!(
            "{}```rust\nlet x = 1;\n```\n| a | b |\n|---|---|\n| wide | x |\n",
            "paragraph\n".repeat(prefix)
        );
        let palette = Palette::catppuccin();
        let mut r = reader("x.md", &text, 24);
        r.live_preview = true;
        let base = Style::default().fg(palette.text).bg(palette.panel_bg);
        for line in [prefix + 1, prefix + 3, prefix + 4, prefix + 5] {
            let start = r.doc.lines[line];
            let mut expected = Buffer::empty(Rect::new(0, 0, r.width, 1));
            let mut actual = Buffer::empty(Rect::new(0, 0, r.width, 1));
            r.draw_row(start, &mut expected, 0, 0, base);
            paint_sample(&r, start, &mut actual, base);
            for x in 0..r.width {
                assert_eq!(actual[(x, 0)].symbol(), expected[(x, 0)].symbol());
                assert_eq!(actual[(x, 0)].fg, expected[(x, 0)].fg);
            }
        }
    }

    #[test]
    fn oversized_markdown_table_uses_bounded_source_fallback() {
        let prefix = MARKDOWN_LINES + 1;
        let text = format!(
            "{}| a | b |\n|---|---|\n{}",
            "paragraph\n".repeat(prefix),
            "| x | y |\n".repeat(LOCAL_TABLE_LINES)
        );
        let mut r = reader("x.md", &text, 24);
        r.live_preview = true;
        assert!(table_line(&r, prefix).is_none());
        let start = r.doc.lines[prefix];
        let palette = Palette::catppuccin();
        let base = Style::default().fg(palette.text).bg(palette.panel_bg);
        let mut expected = Buffer::empty(Rect::new(0, 0, r.width, 1));
        let mut actual = Buffer::empty(Rect::new(0, 0, r.width, 1));
        r.draw_source_row(start, &mut expected, 0, 0, base);
        paint_sample(&r, start, &mut actual, base);
        for x in 0..r.width {
            assert_eq!(actual[(x, 0)].symbol(), expected[(x, 0)].symbol());
            assert_eq!(actual[(x, 0)].fg, expected[(x, 0)].fg);
        }
    }

    #[test]
    fn narrow_note_header_retains_its_title_and_dirty_marker() {
        let mut preview = FilePreview::note("Global".into(), "body".into());
        preview.paste("X");
        let area = Rect::new(0, 0, 20, 6);
        let r = preview.reader_mut().expect("note reader");
        let layout = r.layout(area);
        r.scroll(layout.body, 0);
        let mut buffer = Buffer::empty(area);
        r.paint(&mut buffer, area, &Palette::catppuccin(), "Global");
        let title = (0..area.width)
            .map(|x| buffer[(x, area.y)].symbol())
            .collect::<String>();
        assert!(title.contains("● Global"));
        assert!(title.contains("Save"));
        assert!((0..area.width).any(|x| matches!(layout.hit(x, area.y), Some((Action::Find, _)))));

        let acknowledged = r.doc.current.text.clone();
        preview.note_saved_baseline("older save");
        assert!(preview.dirty());
        preview.note_saved_baseline(&acknowledged);
        let r = preview.reader_mut().expect("note reader");
        let mut buffer = Buffer::empty(area);
        r.paint(&mut buffer, area, &Palette::catppuccin(), "Global");
        let title = (0..area.width)
            .map(|x| buffer[(x, area.y)].symbol())
            .collect::<String>();
        assert!(title.contains("Global"));
        assert!(!title.contains('●'));
    }
}
