//! Parse terminal targets without consulting the filesystem or the client's OS.
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileLink {
    pub(crate) path: String,
    pub(crate) line: Option<usize>,
    pub(crate) column: Option<usize>,
    pub(crate) heading: Option<String>,
}

fn drive(path: &str) -> bool {
    matches!(path.as_bytes(), [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic())
}

fn is_domain_suffix(label: &str) -> bool {
    [
        "com", "org", "net", "edu", "gov", "io", "dev", "ai", "co", "app",
    ]
    .iter()
    .any(|suffix| label.eq_ignore_ascii_case(suffix))
}

fn host_label_valid(label: &str) -> bool {
    !label.is_empty()
        && label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn is_ipv4(name: &str) -> bool {
    let mut count = 0;
    for part in name.split('.') {
        if part.is_empty() || part.len() > 3 || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return false;
        }
        count += 1;
    }
    count == 4
}

fn is_host_shape(name: &str) -> bool {
    if name.eq_ignore_ascii_case("localhost") || is_ipv4(name) {
        return true;
    }
    let mut labels = name.split('.');
    let Some(first) = labels.next() else {
        return false;
    };
    if !host_label_valid(first) {
        return false;
    }
    let mut last = first;
    let mut count = 1;
    for label in labels {
        if !host_label_valid(label) {
            return false;
        }
        last = label;
        count += 1;
    }
    count >= 2 && last.len() >= 2 && last.bytes().all(|byte| byte.is_ascii_alphabetic())
}

fn is_domain_name(name: &str) -> bool {
    if name.eq_ignore_ascii_case("localhost") || is_ipv4(name) {
        return true;
    }
    let Some((_, last)) = name.rsplit_once('.') else {
        return false;
    };
    is_domain_suffix(last) && is_host_shape(name)
}

fn has_allowed_extension(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && !ext.is_empty()
        && ext.len() <= 16
        && ext.bytes().all(|byte| byte.is_ascii_alphanumeric())
        && ext.bytes().any(|byte| byte.is_ascii_alphabetic())
}

fn has_markdown_extension(path: &str) -> bool {
    let Some((stem, ext)) = path.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty() && (ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

fn is_common_bare_filename(name: &str) -> bool {
    matches!(
        name,
        "LICENSE"
            | "LICENCE"
            | "COPYING"
            | "NOTICE"
            | "README"
            | "CHANGELOG"
            | "Makefile"
            | "Dockerfile"
            | "justfile"
            | "Justfile"
            | "BUILD"
            | "WORKSPACE"
    ) || ((name.starts_with("LICENSE-") || name.starts_with("LICENSE_")) && name.len() > 8)
}

fn is_dotfile(name: &str) -> bool {
    name.len() > 1
        && name.starts_with('.')
        && !name.starts_with("..")
        && !name.ends_with('.')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

fn has_dangerous_relative_chars(path: &str) -> bool {
    path.chars().any(|ch| {
        ch.is_control()
            || (ch.is_whitespace() && ch != ' ')
            || matches!(
                ch,
                '\\' | ':'
                    | '?'
                    | '#'
                    | '%'
                    | '<'
                    | '>'
                    | '|'
                    | '*'
                    | '"'
                    | '\''
                    | '`'
                    | ';'
                    | '&'
                    | '$'
                    | '!'
                    | '{'
                    | '}'
                    | '@'
                    | '='
                    | '^'
                    | '~'
            )
    })
}

pub(crate) fn is_relative(path: &str) -> bool {
    if path.is_empty()
        || path.len() > 8192
        || path.trim() != path
        || has_dangerous_relative_chars(path)
        || path.starts_with('/')
        || path.starts_with('\\')
        || drive(path)
    {
        return false;
    }
    let parts: Vec<&str> = path.split('/').collect();
    if parts.iter().any(|part| part.is_empty()) {
        return false;
    }
    let explicit = matches!(parts.first().copied(), Some(".") | Some(".."));
    if explicit {
        let mut index = if matches!(parts.first().copied(), Some(".")) {
            1
        } else {
            0
        };
        while index < parts.len() && parts[index] == ".." {
            index += 1;
        }
        if index == 0
            || index == parts.len()
            || parts[index..]
                .iter()
                .any(|part| matches!(*part, "." | ".."))
        {
            return false;
        }
    } else if parts.iter().any(|part| matches!(*part, "." | "..")) {
        return false;
    }
    let Some(filename) = parts.last().copied() else {
        return false;
    };
    if filename.contains("..") || filename.ends_with('.') {
        return false;
    }
    if !explicit {
        if parts.len() > 1 && parts.first().is_some_and(|first| is_host_shape(first)) {
            return false;
        }
        if is_domain_name(filename) {
            return false;
        }
        if !(has_allowed_extension(filename)
            || is_common_bare_filename(filename)
            || is_dotfile(filename))
        {
            return false;
        }
    }
    true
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

fn line_fragment(fragment: &str) -> Option<(usize, Option<usize>)> {
    let rest = fragment.strip_prefix('L')?;
    match rest.split_once('C') {
        Some((line, column)) => Some((number(line)?, Some(number(column)?))),
        None => Some((number(rest)?, None)),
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

    // Parse positions and headings before decoding so escaped punctuation stays in filenames.
    let mut raw = text;
    let mut line: Option<usize> = None;
    let mut column: Option<usize> = None;
    let mut heading: Option<String> = None;
    if let Some((base, fragment)) = text.rsplit_once('#') {
        if let Some((line_number, column_number)) = line_fragment(fragment) {
            raw = base;
            line = Some(line_number);
            column = column_number;
        } else if has_markdown_extension(base) && !fragment.is_empty() {
            let decoded = crate::pane::percent_decode_utf8(fragment)?;
            if decoded.chars().any(char::is_control) {
                return None;
            }
            raw = base;
            heading = Some(decoded);
        }
    }
    if line.is_none() {
        let (base, last) = suffix(raw)?;
        let (base, prev) = suffix(base)?;
        raw = base;
        line = prev.or(last);
        column = prev.and(last);
    }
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
    if uri.is_none() && is_relative(&path) {
        return Some(FileLink {
            path,
            line,
            column,
            heading,
        });
    }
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
    Some(FileLink {
        path,
        line,
        column,
        heading,
    })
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
    let delim = |c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\''
                    | '`'
                    | '<'
                    | '>'
                    | '“'
                    | '”'
                    | '‘'
                    | '’'
                    | '（'
                    | '）'
                    | '［'
                    | '］'
                    | '【'
                    | '】'
                    | '「'
                    | '」'
                    | '『'
                    | '』'
                    | '《'
                    | '》'
                    | '，'
                    | '。'
                    | '、'
                    | '；'
                    | '：'
                    | '！'
                    | '？'
            )
    };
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
    fn markdown_headings_follow_positions_and_keep_escaped_hashes() {
        let relative = parse("./docs/fork-release.md#native-builds").unwrap();
        assert_eq!(
            (
                relative.path.as_str(),
                relative.line,
                relative.column,
                relative.heading.as_deref(),
            ),
            ("./docs/fork-release.md", None, None, Some("native-builds"))
        );
        let absolute = parse("/tmp/a.markdown#%E4%B8%AD%E6%96%87").unwrap();
        assert_eq!(
            (absolute.path.as_str(), absolute.heading.as_deref()),
            ("/tmp/a.markdown", Some("中文"))
        );
        let uri = parse("file:///tmp/%E6%A0%87.md#%E4%B8%AD%E6%96%87").unwrap();
        assert_eq!(
            (uri.path.as_str(), uri.heading.as_deref()),
            ("/tmp/标.md", Some("中文"))
        );
        let position = parse("file:///tmp/a.md#L31C3").unwrap();
        assert_eq!(
            (position.line, position.column, position.heading.as_deref()),
            (Some(31), Some(3), None)
        );
        let escaped = parse("file:///tmp/a%23b.md").unwrap();
        assert_eq!(
            (escaped.path.as_str(), escaped.heading.as_deref()),
            ("/tmp/a#b.md", None)
        );
        let filename = parse("/tmp/a#b.md").unwrap();
        assert_eq!(
            (filename.path.as_str(), filename.heading.as_deref()),
            ("/tmp/a#b.md", None)
        );
        for path in [
            "./a.md#bad%ff",
            "file:///tmp/a.md#%00",
            "https://example.com/a.md#slug",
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

    #[test]
    fn relative_links_preserve_original_text_and_positions() {
        for path in [
            "./LICENSE",
            "./docs/fork-release.md",
            "./herdr-README.md",
            "../Cargo.toml",
            "../../src/main.rs",
            "docs/fork-release.md",
            "src/app/actions/file_link.rs",
            "main.rs",
            "src/main.rs",
            "README.md",
            "Makefile",
            "Dockerfile",
            "justfile",
            "LICENSE",
            "LICENSE-MIT",
            "docs/LICENSE",
            ".gitignore",
            "./my notes.md",
        ] {
            let link = parse(path).unwrap_or_else(|| panic!("expected relative link: {path}"));
            assert_eq!(link.path, path);
            assert_eq!((link.line, link.column), (None, None), "{path}");
            assert!(is_relative(path), "{path}");
        }
        let line = parse("./docs/fork-release.md:12").unwrap();
        assert_eq!(
            (line.path.as_str(), line.line, line.column),
            ("./docs/fork-release.md", Some(12), None)
        );
        let range = parse("../Cargo.toml:8:2").unwrap();
        assert_eq!(
            (range.path.as_str(), range.line, range.column),
            ("../Cargo.toml", Some(8), Some(2))
        );
        let fragment = parse("src/app/actions/file_link.rs#L31C3").unwrap();
        assert_eq!(
            (fragment.path.as_str(), fragment.line, fragment.column),
            ("src/app/actions/file_link.rs", Some(31), Some(3))
        );
    }

    #[test]
    fn relative_links_reject_domains_unsafe_paths_and_uri_confusion() {
        for path in [
            "example.com",
            "docs.example.com",
            "example.com/docs/fork-release.md",
            "docs.rs/serde/latest",
            "localhost",
            "127.0.0.1",
            "http://example.com/a.rs",
            "https://example.com/a.rs",
            "file:foo.rs",
            "javascript:alert(1)",
            "mailto:user@example.com",
            "//server/share/a.md",
            r"\\server\share\a.md",
            "./a\\b.md",
            "./a:b",
            "./a?b.md",
            "./a#heading",
            "./a%2e%2e.md",
            "./a;rm.md",
            "./a|b.md",
            "./a$(id).md",
            "./a>out.md",
            "./a<b.md",
            "./a'b.md",
            "./a\"b.md",
            "./a`b`.md",
            "./a b\n.md",
            "./a\u{0}b.md",
            "./a/../b.md",
            "../foo/../b.md",
            "./a//b.md",
            "./",
            "../",
            ".",
            "..",
            "foo/bar",
            "notes",
        ] {
            assert!(parse(path).is_none(), "{path}");
            assert!(!is_relative(path), "{path}");
        }
        for path in ["/tmp/a.rs", "C:/a.rs", r"C:\a.rs", "file:///tmp/a.rs"] {
            assert!(!is_relative(path), "{path}");
        }
    }

    #[test]
    fn activation_and_hover_trim_relative_path_punctuation() {
        for (text, expected) in [
            ("出错 (./docs/fork-release.md),", "./docs/fork-release.md"),
            ("（./LICENSE）。", "./LICENSE"),
            ("参见（./herdr-README.md），下一行", "./herdr-README.md"),
            ("[docs](./docs/fork-release.md)", "./docs/fork-release.md"),
            ("<./LICENSE>", "./LICENSE"),
            ("'../Cargo.toml'", "../Cargo.toml"),
            ("open README.md.", "README.md"),
            ("check (Makefile);", "Makefile"),
            (
                "src/app/actions/file_link.rs:31:3,",
                "src/app/actions/file_link.rs:31:3",
            ),
        ] {
            let needle = expected.split(':').next().unwrap();
            let clicked = text.find(needle).unwrap() + 1;
            let range = super::super::link_byte_range(text, clicked).unwrap();
            assert_eq!(&text[range], expected, "{text}");
            let target = crate::ghostty::LinkTarget::Text {
                text: text.into(),
                clicked_byte: clicked,
            };
            assert_eq!(
                super::super::url_from_link_target(target).as_deref(),
                Some(expected),
                "{text}"
            );
            let found = text.find(expected).unwrap();
            let expected_range = found..found + expected.len();
            for (index, _) in text.char_indices() {
                if expected_range.contains(&index) {
                    continue;
                }
                assert!(byte_range(text, index).is_none(), "{text} at byte {index}");
            }
            assert_eq!(
                byte_range(text, expected_range.start),
                Some(expected_range.clone()),
                "{text}"
            );
        }
    }
}
