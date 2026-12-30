//! Match a decoded Markdown heading fragment against one-based preview lines.
use std::collections::{HashMap, HashSet};

fn content_after_indent(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    let mut spaces = 0;
    while spaces < bytes.len() && spaces < 4 && bytes[spaces] == b' ' {
        spaces += 1;
    }
    if spaces == 4 {
        return None;
    }
    Some(&line[spaces..])
}

fn fence_marker(rest: &str) -> Option<(char, usize)> {
    let marker = rest.chars().next()?;
    if marker != '`' && marker != '~' {
        return None;
    }
    let len = rest.chars().take_while(|&c| c == marker).count();
    (len >= 3).then_some((marker, len))
}

fn atx_heading(line: &str) -> Option<&str> {
    let rest = content_after_indent(line)?;
    let hashes = rest.bytes().take_while(|&b| b == b'#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let after = &rest[hashes..];
    if !after.is_empty() && !after.starts_with([' ', '\t']) {
        return None;
    }
    let mut text = after.trim();
    let without_closing = text.trim_end_matches('#');
    if without_closing.len() != text.len()
        && (without_closing.is_empty() || without_closing.ends_with([' ', '\t']))
    {
        text = without_closing.trim_end();
    }
    Some(text)
}

fn slug(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars().flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else if ch.is_whitespace() {
            out.push('-');
        }
    }
    out
}

pub(super) fn find_line(text: &str, anchor: &str) -> Option<usize> {
    let anchor = anchor.strip_prefix('#').unwrap_or(anchor);
    let mut fence: Option<(char, usize)> = None;
    let mut used: HashSet<String> = HashSet::new();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for (index, line) in text.split('\n').enumerate() {
        if let Some((fence_char, fence_len)) = fence {
            if let Some(rest) = content_after_indent(line) {
                if let Some((marker, len)) = fence_marker(rest) {
                    if marker == fence_char
                        && len >= fence_len
                        && rest[len..].chars().all(|c| c == ' ' || c == '\t')
                    {
                        fence = None;
                    }
                }
            }
            continue;
        }
        if let Some(rest) = content_after_indent(line) {
            if let Some((marker, len)) = fence_marker(rest) {
                if marker == '~' || !rest[len..].contains('`') {
                    fence = Some((marker, len));
                    continue;
                }
            }
        }
        let Some(heading) = atx_heading(line) else {
            continue;
        };
        let base = slug(heading);
        let candidate = if !used.contains(&base) {
            base.clone()
        } else {
            let mut next = counts.get(&base).copied().unwrap_or(0);
            loop {
                next += 1;
                let candidate = format!("{base}-{next}");
                if !used.contains(&candidate) {
                    counts.insert(base.clone(), next);
                    break candidate;
                }
            }
        };
        used.insert(candidate.clone());
        if candidate == anchor {
            return Some(index + 1);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::find_line;

    const FORK_RELEASE: &str = include_str!("../../../../docs/fork-release.md");

    #[test]
    fn matches_real_native_builds_heading() {
        assert_eq!(find_line(FORK_RELEASE, "native-builds"), Some(17));
    }

    #[test]
    fn matches_real_build_identity_heading() {
        assert_eq!(
            find_line(FORK_RELEASE, "build-identity-and-distribution"),
            Some(23)
        );
    }

    #[test]
    fn matches_real_offline_package_heading() {
        assert_eq!(find_line(FORK_RELEASE, "offline-full-package"), Some(46));
    }

    #[test]
    fn matches_chinese_heading_and_skips_fences() {
        let markdown =
            "# 中文标题\n```md\n# 围栏内标题\n```\n~~~\n## 也是围栏\n~~~\n## 后文 标题\n";
        assert_eq!(find_line(markdown, "中文标题"), Some(1));
        assert_eq!(find_line(markdown, "围栏内标题"), None);
        assert_eq!(find_line(markdown, "也是围栏"), None);
        assert_eq!(find_line(markdown, "后文-标题"), Some(8));
    }

    #[test]
    fn numbers_duplicate_headings_in_document_order() {
        let markdown = "# Repeat\n## Repeat\n### Repeat\n";
        assert_eq!(find_line(markdown, "repeat"), Some(1));
        assert_eq!(find_line(markdown, "repeat-1"), Some(2));
        assert_eq!(find_line(markdown, "repeat-2"), Some(3));
    }

    #[test]
    fn rejects_non_headings_and_keeps_closing_hashes_out() {
        let markdown = "#tag\n####### Seven\n   ## Spaced ##\n";
        assert_eq!(find_line(markdown, "tag"), None);
        assert_eq!(find_line(markdown, "seven"), None);
        assert_eq!(find_line(markdown, "spaced"), Some(3));
    }
}
