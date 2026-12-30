//! Shared Markdown source styling and Live Preview layout for the native reader.
use super::*;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Heading(u8),
    Strong,
    Emphasis,
    Code,
    Link,
    Quote,
    CodeBlock,
    Muted,
}

pub(super) struct DisplayLine {
    pub text: String,
    pub base: Option<Kind>,
    pub spans: Vec<(Range<usize>, Kind)>,
}

impl DisplayLine {
    pub fn width(&self) -> usize {
        self.text.width()
    }

    pub fn paint(&self, buf: &mut Buffer, x: u16, y: u16, max: usize, base: Style) {
        if max == 0 || self.text.is_empty() {
            return;
        }
        let mut events = Vec::new();
        let mut pos = 0usize;
        for (range, kind) in &self.spans {
            let start = range.start.min(self.text.len());
            let end = range.end.min(self.text.len());
            if start < pos
                || end <= start
                || !self.text.is_char_boundary(start)
                || !self.text.is_char_boundary(end)
            {
                continue;
            }
            if start > pos {
                events.push((pos, start, self.base));
            }
            events.push((start, end, Some(*kind)));
            pos = end;
        }
        if pos < self.text.len() {
            events.push((pos, self.text.len(), self.base));
        }
        let mut col = 0usize;
        for (start, end, kind) in events {
            let style = styled(base, kind);
            for grapheme in self.text[start..end].graphemes(true) {
                if col >= max {
                    return;
                }
                let width = grapheme.width().max(1);
                if col + width > max {
                    return;
                }
                buf.set_stringn(x.saturating_add(col as u16), y, grapheme, max - col, style);
                col += width;
            }
        }
    }
}

fn styled(base: Style, kind: Option<Kind>) -> Style {
    match kind {
        None => base,
        Some(Kind::Heading(_)) => base
            .fg(ratatui::style::Color::Cyan)
            .add_modifier(Modifier::BOLD),
        Some(Kind::Strong) => base.add_modifier(Modifier::BOLD),
        Some(Kind::Emphasis) => base.add_modifier(Modifier::ITALIC),
        Some(Kind::Code) => base.fg(ratatui::style::Color::Green),
        Some(Kind::Link) => base
            .fg(ratatui::style::Color::LightBlue)
            .add_modifier(Modifier::UNDERLINED),
        Some(Kind::Quote) => base
            .fg(ratatui::style::Color::DarkGray)
            .add_modifier(Modifier::ITALIC),
        Some(Kind::CodeBlock) => base.fg(ratatui::style::Color::Gray),
        Some(Kind::Muted) => base.fg(ratatui::style::Color::DarkGray),
    }
}

fn line_text<'a>(text: &'a str, lines: &[usize], line: usize) -> &'a str {
    let start = lines.get(line).copied().unwrap_or(text.len());
    let end = lines.get(line + 1).copied().unwrap_or(text.len());
    if start > end || end > text.len() {
        return "";
    }
    text[start..end].trim_end_matches(['\r', '\n'])
}

#[derive(Clone)]
struct TaskParts<'a> {
    indent: &'a str,
    marker: &'a str,
    ordered: bool,
    checked: bool,
    rest: &'a str,
    checkbox_byte: usize,
    source_columns: Range<usize>,
    display_col: usize,
}

pub(super) struct CheckboxTarget {
    pub checked: bool,
    pub range: Range<usize>,
    pub source_columns: Range<usize>,
    pub display_col: usize,
}

#[derive(Clone, Copy)]
struct ListParts<'a> {
    indent: &'a str,
    marker: &'a str,
    ordered: bool,
    whitespace: &'a str,
    rest: &'a str,
    rest_byte: usize,
}

fn list_parts(raw: &str) -> Option<ListParts<'_>> {
    let indent_len = raw.bytes().take_while(|&b| b == b' ').count();
    let indent = &raw[..indent_len];
    let after = &raw[indent_len..];
    let bytes = after.as_bytes();
    let (marker_len, ordered) = match bytes.first().copied()? {
        b'-' | b'*' | b'+' => (1usize, false),
        b if b.is_ascii_digit() => {
            let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
            if digits == 0 || digits > 9 {
                return None;
            }
            let delimiter = *bytes.get(digits)?;
            if delimiter != b'.' && delimiter != b')' {
                return None;
            }
            (digits + 1, true)
        }
        _ => return None,
    };
    let whitespace = after[marker_len..]
        .bytes()
        .take_while(|&b| b == b' ' || b == b'\t')
        .count();
    if whitespace == 0 {
        return None;
    }
    let marker = &after[..marker_len];
    let rest_byte = indent_len + marker_len + whitespace;
    Some(ListParts {
        indent,
        marker,
        ordered,
        whitespace: &after[marker_len..marker_len + whitespace],
        rest: &raw[rest_byte..],
        rest_byte,
    })
}

fn task_parts(raw: &str) -> Option<TaskParts<'_>> {
    let parts = list_parts(raw)?;
    let bytes = parts.rest.as_bytes();
    if bytes.len() < 3 || bytes[0] != b'[' || bytes[2] != b']' {
        return None;
    }
    let checked = match bytes[1] {
        b' ' => false,
        b'x' | b'X' => true,
        _ => return None,
    };
    let mut rest = &parts.rest[3..];
    if rest.starts_with(' ') {
        rest = &rest[1..];
    }
    let checkbox_byte = parts.rest_byte;
    let source_start = parts.indent.width() + parts.marker.width() + parts.whitespace.width();
    let display_marker_width = if parts.ordered {
        parts.marker.width() + 1
    } else {
        2
    };
    Some(TaskParts {
        indent: parts.indent,
        marker: parts.marker,
        ordered: parts.ordered,
        checked,
        rest,
        checkbox_byte,
        source_columns: source_start..source_start + 3,
        display_col: parts.indent.width() + display_marker_width,
    })
}

pub(super) fn checkbox_target(text: &str, lines: &[usize], line: usize) -> Option<CheckboxTarget> {
    if line >= lines.len() || in_code_fence(text, lines, line) {
        return None;
    }
    let start = lines[line];
    let raw = line_text(text, lines, line);
    let task = task_parts(raw)?;
    let base = start + task.checkbox_byte;
    if base + 3 > text.len() {
        return None;
    }
    Some(CheckboxTarget {
        checked: task.checked,
        range: base..base + 3,
        source_columns: task.source_columns,
        display_col: task.display_col,
    })
}

#[derive(Clone)]
enum FenceState {
    None,
    Code(String),
}

fn fence_at(text: &str, lines: &[usize], line: usize) -> FenceState {
    let mut current: Option<String> = None;
    for index in 0..=line.min(lines.len().saturating_sub(1)) {
        let raw = line_text(text, lines, index);
        let trimmed = raw.trim_start();
        if let Some(lang) = current.clone() {
            if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
                if index == line {
                    return FenceState::Code(lang);
                }
                current = None;
            } else if index == line {
                return FenceState::Code(lang);
            }
        } else if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let ticks = trimmed
                .chars()
                .take_while(|&c| c == '`' || c == '~')
                .count();
            let lang = trimmed[ticks..]
                .split_whitespace()
                .next()
                .map_or_else(String::new, str::to_lowercase);
            if index == line {
                return FenceState::Code(lang);
            }
            current = Some(lang);
        }
    }
    FenceState::None
}

pub(super) fn in_code_fence(text: &str, lines: &[usize], line: usize) -> bool {
    matches!(fence_at(text, lines, line), FenceState::Code(_))
}

fn table_cells(raw: &str) -> Option<Vec<String>> {
    let trimmed = raw.trim();
    if !trimmed.contains('|') {
        return None;
    }
    let trimmed = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix('|').unwrap_or(trimmed);
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut escaped = false;
    let mut code = false;
    for ch in trimmed.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' => {
                escaped = true;
                current.push(ch);
            }
            '`' => {
                code = !code;
                current.push(ch);
            }
            '|' if !code => {
                cells.push(current.trim().to_owned());
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    if escaped || code {
        return None;
    }
    cells.push(current.trim().to_owned());
    (cells.len() >= 2).then_some(cells)
}

fn separator_cells(cells: &[String]) -> bool {
    !cells.is_empty()
        && cells.iter().all(|cell| {
            !cell.is_empty()
                && cell.chars().any(|c| c == '-')
                && cell.chars().all(|c| matches!(c, '-' | ':' | ' '))
        })
}

fn table_block(
    text: &str,
    lines: &[usize],
    line: usize,
) -> Option<(usize, usize, Vec<Vec<String>>)> {
    if lines.is_empty() || line >= lines.len() {
        return None;
    }
    let is_row = |i: usize| -> bool {
        let raw = line_text(text, lines, i);
        !raw.trim().is_empty() && table_cells(raw).is_some()
    };
    if !is_row(line) {
        return None;
    }
    let mut start = line;
    while start > 0 && is_row(start - 1) {
        start -= 1;
    }
    let mut end = line;
    while end + 1 < lines.len() && is_row(end + 1) {
        end += 1;
    }
    if end <= start {
        return None;
    }
    let mut rows = Vec::new();
    for index in start..=end {
        rows.push(table_cells(line_text(text, lines, index))?);
    }
    if rows.len() < 2 || !separator_cells(&rows[1]) {
        return None;
    }
    let columns = rows[0].len();
    if columns < 2 || rows.iter().any(|row| row.len() != columns) {
        return None;
    }
    Some((start, end, rows))
}

fn table_display(
    text: &str,
    lines: &[usize],
    line: usize,
    max_width: usize,
) -> Option<DisplayLine> {
    let (start, _end, rows) = table_block(text, lines, line)?;
    let columns = rows[0].len();
    let mut widths = vec![1usize; columns];
    for (row_index, row) in rows.iter().enumerate() {
        if row_index == 1 {
            continue;
        }
        for (column, cell) in row.iter().enumerate() {
            widths[column] = widths[column].max(cell.width());
        }
    }
    let row_index = line - start;
    let inner = widths.iter().sum::<usize>() + 3 * (columns - 1);
    if inner + 4 > max_width {
        return None;
    }
    let mut output = String::from("| ");
    if row_index == 1 {
        for (column, width) in widths.iter().enumerate() {
            if column > 0 {
                output.push_str(" | ");
            }
            output.push_str(&"─".repeat(*width));
        }
        output.push_str(" |");
        return Some(DisplayLine {
            text: output,
            base: Some(Kind::Muted),
            spans: Vec::new(),
        });
    }
    for (column, cell) in rows[row_index].iter().enumerate() {
        if column > 0 {
            output.push_str(" | ");
        }
        output.push_str(cell);
        let padding = widths[column].saturating_sub(cell.width());
        output.push_str(&" ".repeat(padding));
    }
    output.push_str(" |");
    Some(DisplayLine {
        text: output,
        base: (row_index == 0).then_some(Kind::Strong),
        spans: Vec::new(),
    })
}

pub(super) fn display_line(
    text: &str,
    lines: &[usize],
    line: usize,
    max_width: usize,
) -> Option<DisplayLine> {
    if line >= lines.len() {
        return None;
    }
    let raw = line_text(text, lines, line);
    if raw.contains('\t') || raw.contains("![") {
        return None;
    }
    if let FenceState::Code(lang) = fence_at(text, lines, line) {
        if lang == "mermaid" {
            return None;
        }
        return Some(DisplayLine {
            text: raw.to_owned(),
            base: Some(Kind::CodeBlock),
            spans: Vec::new(),
        });
    }
    if let Some(display) = table_display(text, lines, line, max_width) {
        return Some(display);
    }

    let leading = raw.bytes().take_while(|&b| b == b' ').count();
    if leading <= 3 && raw[leading..].starts_with('#') {
        let hashes = raw[leading..].bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) {
            let after = &raw[leading + hashes..];
            if after.starts_with(' ') {
                let content = after.trim_start_matches(' ');
                if !content.is_empty() {
                    let mut output = raw[..leading].to_owned();
                    let mut spans = Vec::new();
                    inline_into(content, &mut output, &mut spans, None);
                    return Some(DisplayLine {
                        text: output,
                        base: Some(Kind::Heading(hashes as u8)),
                        spans,
                    });
                }
            }
        }
    }

    let rest = &raw[leading..];
    if rest.starts_with('>') {
        let mut prefix = String::new();
        let mut remaining = rest;
        while remaining.starts_with('>') {
            remaining = &remaining[1..];
            if remaining.starts_with(' ') {
                remaining = &remaining[1..];
            }
            prefix.push_str("│ ");
        }
        let mut output = raw[..leading].to_owned();
        output.push_str(&prefix);
        let mut spans = Vec::new();
        inline_into(remaining, &mut output, &mut spans, None);
        return Some(DisplayLine {
            text: output,
            base: Some(Kind::Quote),
            spans,
        });
    }

    if let Some(task) = task_parts(raw) {
        let mut output = String::new();
        output.push_str(task.indent);
        if task.ordered {
            output.push_str(task.marker);
            output.push(' ');
        } else {
            output.push_str("• ");
        }
        output.push(if task.checked { '☑' } else { '☐' });
        output.push(' ');
        let mut spans = Vec::new();
        inline_into(task.rest, &mut output, &mut spans, None);
        return Some(DisplayLine {
            text: output,
            base: None,
            spans,
        });
    }

    if let Some(list) = list_parts(raw) {
        let mut output = String::new();
        output.push_str(list.indent);
        if list.ordered {
            output.push_str(list.marker);
            output.push(' ');
        } else {
            output.push_str("• ");
        }
        let mut spans = Vec::new();
        inline_into(list.rest, &mut output, &mut spans, None);
        if output != raw || !spans.is_empty() {
            return Some(DisplayLine {
                text: output,
                base: None,
                spans,
            });
        }
    }

    let mut output = String::new();
    let mut spans = Vec::new();
    inline_into(raw, &mut output, &mut spans, None);
    if output == raw && spans.is_empty() {
        return None;
    }
    Some(DisplayLine {
        text: output,
        base: None,
        spans,
    })
}

fn push_span(spans: &mut Vec<(Range<usize>, Kind)>, range: Range<usize>, kind: Kind) {
    if range.end <= range.start {
        return;
    }
    spans.push((range, kind));
}

fn emit_plain(
    output: &mut String,
    spans: &mut Vec<(Range<usize>, Kind)>,
    value: &str,
    kind: Option<Kind>,
) {
    if value.is_empty() {
        return;
    }
    let start = output.len();
    output.push_str(value);
    if let Some(kind) = kind {
        push_span(spans, start..output.len(), kind);
    }
}

fn find_double(input: &str, delimiter: &str) -> Option<usize> {
    input.find(delimiter)
}

fn find_single(input: &str, delimiter: char) -> Option<usize> {
    for (index, ch) in input.char_indices() {
        if ch == delimiter {
            if delimiter == '_' {
                let after = input[index + ch.len_utf8()..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_alphanumeric());
                if after {
                    continue;
                }
            }
            return Some(index);
        }
    }
    None
}

fn inline_into(
    input: &str,
    output: &mut String,
    spans: &mut Vec<(Range<usize>, Kind)>,
    kind: Option<Kind>,
) {
    let mut index = 0usize;
    while index < input.len() {
        let Some(ch) = input[index..].chars().next() else {
            break;
        };
        if ch == '\\' {
            let next_start = index + 1;
            if let Some(escaped) = input[next_start..].chars().next() {
                emit_plain(
                    output,
                    spans,
                    &input[index..next_start + escaped.len_utf8()],
                    kind,
                );
                index = next_start + escaped.len_utf8();
            } else {
                emit_plain(output, spans, "\\", kind);
                index += 1;
            }
            continue;
        }
        if ch == '`' {
            if let Some(close) = input[index + 1..].find('`') {
                let inner = &input[index + 1..index + 1 + close];
                emit_plain(output, spans, inner, Some(Kind::Code));
                index += close + 2;
            } else {
                emit_plain(output, spans, "`", kind);
                index += 1;
            }
            continue;
        }
        if ch == '*' || ch == '_' {
            let double =
                matches!(input[index..].get(..2), Some(pair) if pair.chars().all(|c| c == ch));
            let delimiter = if double {
                if ch == '*' {
                    "**"
                } else {
                    "__"
                }
            } else {
                if ch == '*' {
                    "*"
                } else {
                    "_"
                }
            };
            let word_guard = ch == '_'
                && index > 0
                && input[..index]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_alphanumeric());
            let close = if double {
                find_double(&input[index + 2..], delimiter).map(|i| index + 2 + i)
            } else if word_guard {
                None
            } else {
                find_single(&input[index + 1..], ch).map(|i| index + 1 + i)
            };
            if let Some(close) = close.filter(|&close| close > index + delimiter.len()) {
                let inner = &input[index + delimiter.len()..close];
                let inner_kind = Some(if double { Kind::Strong } else { Kind::Emphasis });
                inline_into(inner, output, spans, inner_kind);
                index = close + delimiter.len();
                continue;
            }
            emit_plain(output, spans, delimiter, kind);
            index += delimiter.len();
            continue;
        }
        if ch == '[' {
            if let Some(close_bracket) = input[index + 1..].find(']') {
                let close_bracket = index + 1 + close_bracket;
                let after = close_bracket + 1;
                if input[after..].starts_with('(') {
                    if let Some(close_paren) = input[after + 1..].find(')') {
                        let label = &input[index + 1..close_bracket];
                        let inner_kind = kind.or(Some(Kind::Link));
                        inline_into(label, output, spans, inner_kind);
                        index = after + 1 + close_paren + 1;
                        continue;
                    }
                }
            }
            emit_plain(output, spans, "[", kind);
            index += 1;
            continue;
        }
        let run_start = index;
        index += ch.len_utf8();
        while index < input.len() {
            let Some(next) = input[index..].chars().next() else {
                break;
            };
            if matches!(next, '\\' | '`' | '*' | '_' | '[') {
                break;
            }
            index += next.len_utf8();
        }
        emit_plain(output, spans, &input[run_start..index], kind);
    }
}

pub(super) enum ListEdit {
    PreserveAbove,
    Continue(String),
    Outdent(String),
    Exit,
}

struct EditableList<'a> {
    indent: &'a str,
    item: &'a str,
    parts: ListParts<'a>,
}

fn editable_list(raw: &str) -> Option<EditableList<'_>> {
    let indent_len = raw.bytes().take_while(|&b| b == b' ' || b == b'\t').count();
    let indent = &raw[..indent_len];
    let item = &raw[indent_len..];
    let parts = list_parts(item)?;
    Some(EditableList {
        indent,
        item,
        parts,
    })
}

fn list_marker_end(list: &EditableList<'_>, task: bool) -> usize {
    let end = list.indent.len() + list.parts.rest_byte;
    if task
        && list
            .parts
            .rest
            .as_bytes()
            .get(3)
            .is_some_and(|b| matches!(*b, b' ' | b'\t'))
    {
        end + 4
    } else if task {
        end + 3
    } else {
        end
    }
}

pub(super) fn list_candidate(raw: &str, cursor: usize) -> bool {
    editable_list(raw).is_some_and(|list| {
        (task_parts(list.item).is_some() && cursor < list_marker_end(&list, true))
            || cursor >= list.indent.len() + list.parts.rest_byte
    })
}

pub(super) fn empty_list_marker_at_cursor(raw: &str, cursor: usize) -> bool {
    let Some(list) = editable_list(raw) else {
        return false;
    };
    if cursor < list.indent.len() + list.parts.rest_byte {
        return false;
    }
    let task = task_parts(list.item);
    let content = task.as_ref().map_or(list.parts.rest, |task| task.rest);
    content.trim_matches([' ', '\t']).is_empty() && cursor == list_marker_end(&list, task.is_some())
}

pub(super) fn list_edit(raw: &str, cursor: usize, newline: &str) -> Option<ListEdit> {
    let list = editable_list(raw)?;
    let task = task_parts(list.item);
    let is_task = task.is_some();
    if is_task && cursor < list_marker_end(&list, true) {
        return Some(ListEdit::PreserveAbove);
    }
    if cursor < list.indent.len() + list.parts.rest_byte {
        return None;
    }
    let content = task.as_ref().map_or(list.parts.rest, |task| task.rest);
    if content.trim_matches([' ', '\t']).is_empty() {
        if cursor != list_marker_end(&list, is_task) {
            return None;
        }
        if list.indent.is_empty() {
            return Some(ListEdit::Exit);
        }
        let dedent = if list.indent.starts_with('\t') {
            1
        } else {
            list.indent.len().min(2)
        };
        return Some(ListEdit::Outdent(raw[dedent..].to_owned()));
    }

    let next_marker = if list.parts.ordered {
        let digits = list
            .parts
            .marker
            .strip_suffix('.')
            .or_else(|| list.parts.marker.strip_suffix(')'))?;
        let delimiter = list.parts.marker.chars().next_back()?;
        let number = digits.parse::<u64>().ok()?.saturating_add(1);
        format!("{number}{delimiter}")
    } else {
        list.parts.marker.to_owned()
    };
    let separator = if is_task {
        format!("{next_marker} [ ] ")
    } else {
        format!("{next_marker}{}", list.parts.whitespace)
    };
    Some(ListEdit::Continue(format!(
        "{newline}{}{separator}",
        list.indent
    )))
}

pub(super) fn source_spans(text: &str) -> Vec<(Range<usize>, ratatui::style::Color)> {
    use ratatui::style::Color;
    const MAX_SPANS: usize = 32 * 1024;
    let mut lines = vec![0usize];
    let bytes = text.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        let newline = *byte == b'\n' || (*byte == b'\r' && bytes.get(index + 1) != Some(&b'\n'));
        if newline {
            lines.push(index + 1);
        }
    }
    let mut spans = Vec::new();
    for line in 0..lines.len() {
        if spans.len() >= MAX_SPANS {
            break;
        }
        let start = lines[line];
        let raw = line_text(text, &lines, line);
        if matches!(fence_at(text, &lines, line), FenceState::Code(_)) {
            if !raw.is_empty() {
                spans.push((start..start + raw.len(), Color::DarkGray));
            }
            continue;
        }
        let trimmed = raw.trim_start();
        let indent = raw.len() - trimmed.len();
        if let Some(task) = task_parts(raw) {
            let marker = &raw[..task.checkbox_byte];
            if !marker.is_empty() {
                spans.push((start..start + marker.len(), Color::Magenta));
            }
            let checkbox = task.checkbox_byte..task.checkbox_byte + 3;
            spans.push((start + checkbox.start..start + checkbox.end, Color::Cyan));
        } else if let Some(list) = list_parts(raw) {
            let marker_end = indent + list.marker.len();
            spans.push((start..start + marker_end, Color::Magenta));
        }
        if trimmed.starts_with('#') {
            let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
            spans.push((start + indent..start + indent + hashes, Color::Cyan));
        } else if trimmed.starts_with('>') {
            spans.push((start + indent..start + indent + 1, Color::DarkGray));
        }
        for (offset, ch) in raw.char_indices() {
            if spans.len() >= MAX_SPANS {
                break;
            }
            let absolute = start + offset;
            if ch == '`' {
                if let Some(close) = raw[offset + 1..].find('`') {
                    let end = absolute + 1 + close + 1;
                    spans.push((absolute..end.min(start + raw.len()), Color::Green));
                    break;
                }
            }
            if ch == '[' {
                if let Some(close) = raw[offset + 1..].find("](") {
                    let end = raw[offset + 1 + close + 2..]
                        .find(')')
                        .map(|paren| absolute + 1 + close + 2 + paren + 1);
                    if let Some(end) = end {
                        spans.push((absolute..end.min(start + raw.len()), Color::Blue));
                        break;
                    }
                }
            }
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_preview_renders_blocks_and_keeps_images_and_mermaid_as_source() {
        let text = "# Heading\n- [ ] task\n**bold** and `code`\n| a | b |\n|---|---|\n![img](x)\n```mermaid\ngraph\n```\n";
        let lines = Document::preview(text.into(), 0).lines;
        assert_eq!(display_line(text, &lines, 0, 80).unwrap().text, "Heading");
        assert_eq!(display_line(text, &lines, 1, 80).unwrap().text, "• ☐ task");
        assert_eq!(display_line(text, &lines, 3, 80).unwrap().text, "| a | b |");
        assert!(display_line(text, &lines, 5, 80).is_none());
        assert!(display_line(text, &lines, 6, 80).is_none());
        let target = checkbox_target(text, &lines, 1).unwrap();
        assert_eq!(&text[target.range.clone()], "[ ]");
        let line_end = lines.get(2).copied().unwrap_or(text.len());
        assert!(target.range.start >= lines[1] && target.range.end <= line_end);
        assert_eq!(target.display_col, 2);
    }
}
