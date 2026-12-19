//! Parse terminal targets without consulting the filesystem or the client's OS.
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileLink {
    pub(crate) path: String,
    pub(crate) line: Option<usize>,
    pub(crate) column: Option<usize>,
}

fn drive(path: &str) -> bool {
    matches!(path.as_bytes(), [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic())
}

fn number(value: &str) -> Option<usize> {
    if !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok().filter(|&n| n > 0)
}

fn suffix(text: &str) -> Option<(&str, Option<usize>)> {
    match text.rsplit_once(':') {
        Some((base, value)) if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) => {
            Some((base, Some(number(value)?)))
        }
        _ => Some((text, None)),
    }
}

pub(crate) fn parse(input: &str) -> Option<FileLink> {
    if input.len() > 8192 || input.chars().any(char::is_control) {
        return None;
    }
    let uri = input.strip_prefix("file://");
    let text = if let Some(rest) = uri {
        let slash = rest.find('/')?;
        let host = &rest[..slash];
        if !(host.is_empty() || host.eq_ignore_ascii_case("localhost"))
            || rest.contains(['?', '\\'])
        {
            return None;
        }
        &rest[slash..]
    } else {
        input
    };

    // Parse positions before decoding so escaped punctuation stays in filenames.
    let (raw, line, column) = if let Some((base, fragment)) = text.rsplit_once("#L") {
        let (line, col) = match fragment.split_once('C') {
            Some((line, col)) => (line, Some(number(col)?)),
            None => (fragment, None),
        };
        (base, Some(number(line)?), col)
    } else {
        let (base, last) = suffix(text)?;
        let (base, prev) = suffix(base)?;
        (base, prev.or(last), prev.and(last))
    };
    let path = if uri.is_some() {
        if raw.contains('#') {
            return None;
        }
        let decoded = crate::pane::percent_decode_utf8(raw)?;
        if decoded.contains('\\') {
            return None;
        }
        match decoded.strip_prefix('/') {
            Some(windows) if drive(windows) => windows.to_owned(),
            _ => decoded,
        }
    } else {
        raw.to_owned()
    };
    // No network shares, device namespaces, alternate streams or traversal.
    let tail = if drive(&path) {
        &path[3..]
    } else {
        path.strip_prefix('/')?
    };
    if tail.contains(':')
        || path.chars().any(char::is_control)
        || tail
            .split(['/', '\\'])
            .any(|part| matches!(part, "" | "." | ".."))
    {
        return None;
    }
    Some(FileLink { path, line, column })
}

pub(super) fn byte_range(text: &str, clicked: usize) -> Option<Range<usize>> {
    let left = text.get(..clicked)?;
    let right = text.get(clicked..)?;
    // Resolve the entire quoted path before trying individual whitespace tokens.
    if left.contains(['"', '\'', '`']) && right.contains(['"', '\'', '`']) {
        let cells = super::text_cells(text);
        if let Some(span) = super::quoted_path_span_at_column(&cells, left.chars().count()) {
            let range = super::byte_index_for_cell(text, span.start)
                ..super::byte_index_after_cell(text, span.end);
            if parse(text.get(range.clone())?).is_some() {
                return Some(range);
            }
        }
    }
    let delim = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>');
    let token = left.rsplit(delim).next()?;
    let start = clicked - token.len();
    let end = clicked + right.split(delim).next()?.len();
    let word = text.get(start..end)?;
    let word = word.rsplit_once("](").map_or(word, |(_, path)| path);
    let offset = end - word.len();
    let clean = word.trim_start_matches(super::is_leading_token_wrapper);
    let begin = offset + word.len() - clean.len();
    let clean = clean.trim_end_matches(super::is_trailing_token_wrapper);
    let range = begin..begin + clean.len();
    if range.contains(&clicked) && parse(clean).is_some() {
        return Some(range);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoded_and_native_file_links_keep_positions_and_unicode() {
        let file = parse("file://localhost/tmp/a%20%E6%96%87.rs:8:2").unwrap();
        assert_eq!(file.path, "/tmp/a 文.rs");
        assert_eq!((file.line, file.column), (Some(8), Some(2)));
        let win = parse("file:///C:/Code/a.rs#L31C3").unwrap();
        assert_eq!(win.path, "C:/Code/a.rs");
        assert_eq!((win.line, win.column), (Some(31), Some(3)));
        assert_eq!(parse(r"C:\Code\a.rs:31").unwrap().line, Some(31));
        for path in [
            "file://server/a",
            "file:////share/a",
            "file:///a/%2e%2e/b",
            "file:///a%00b",
            "file:///bad%ff",
            "file:///bad%",
            "/tmp/a:0",
            "relative/path",
            "https://host/a",
            r"\\server\share",
            "C:/a:b",
        ] {
            assert!(parse(path).is_none(), "{path}");
        }
    }

    #[test]
    fn activation_and_hover_share_file_boundaries() {
        for (text, expected) in [
            ("出错 (/tmp/文.rs:23:4),", "/tmp/文.rs:23:4"),
            ("[src](file:///tmp/main.rs#L7)", "file:///tmp/main.rs#L7"),
            ("see '/tmp/with spaces.rs'", "/tmp/with spaces.rs"),
        ] {
            let clicked = text.find(".rs").unwrap();
            let range = super::super::link_byte_range(text, clicked).unwrap();
            assert_eq!(&text[range], expected);
            let target = crate::ghostty::LinkTarget::Text {
                text: text.into(),
                clicked_byte: clicked,
            };
            assert_eq!(
                super::super::url_from_link_target(target).as_deref(),
                Some(expected)
            );
            assert!(byte_range(text, 0).is_none());
        }
    }
}
