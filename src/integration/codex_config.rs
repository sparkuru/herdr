//! Lossless, preflighted edits and private backups for Codex configuration.

use std::fs;
use std::io::{self, Write};
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use toml_edit::{ImDocument, Item};

static NEXT_BACKUP: AtomicU64 = AtomicU64::new(0);

fn invalid_config() -> io::Error {
    // Parser diagnostics can contain secrets from the user's configuration.
    io::Error::other("cannot safely update codex config.toml: invalid or unsupported features")
}

fn parse(content: &str) -> io::Result<ImDocument<&str>> {
    ImDocument::parse(content).map_err(|_| invalid_config())
}

pub(super) fn hooks_enabled(content: &str) -> bool {
    let Ok(document) = parse(content) else {
        return false;
    };
    document
        .as_table()
        .get("features")
        .and_then(Item::as_table_like)
        .is_some_and(|features| {
            features.get("hooks").and_then(Item::as_bool) == Some(true)
                && features.get("codex_hooks").is_none()
        })
}

/// The configured default profile can explicitly override the global flag.
pub(super) fn default_profile_hooks_enabled(content: &str) -> bool {
    if !hooks_enabled(content) {
        return false;
    }
    let Ok(document) = parse(content) else {
        return false;
    };
    let root = document.as_table();
    let Some(selected) = root.get("profile") else {
        return true;
    };
    let Some(name) = selected.as_str() else {
        return false;
    };
    let Some(profile) = root
        .get("profiles")
        .and_then(Item::as_table_like)
        .and_then(|profiles| profiles.get(name))
        .and_then(Item::as_table_like)
    else {
        return false;
    };
    let Some(features) = profile.get("features") else {
        return true;
    };
    let Some(features) = features.as_table_like() else {
        return false;
    };
    match features.get("hooks") {
        Some(value) => value.as_bool() == Some(true),
        None => true,
    }
}

struct Edit {
    range: Range<usize>,
    text: String,
}

fn span(item: &Item) -> io::Result<Range<usize>> {
    item.span().ok_or_else(invalid_config)
}

fn line_ending(content: &str) -> &'static str {
    if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

// Insert after the whole source line, including an optional trailing comment.
fn insert_after_line(content: &str, offset: usize, text: &str) -> Edit {
    let ending = line_ending(content);
    if let Some(relative_end) = content[offset..].find('\n') {
        let position = offset + relative_end + 1;
        Edit {
            range: position..position,
            text: format!("{text}{ending}"),
        }
    } else {
        Edit {
            range: content.len()..content.len(),
            text: format!("{ending}{text}"),
        }
    }
}

fn append_features(content: &str) -> Edit {
    let ending = line_ending(content);
    let separator = if content.is_empty() || content.ends_with('\n') {
        ""
    } else {
        ending
    };
    Edit {
        range: content.len()..content.len(),
        text: format!("{separator}[features]{ending}hooks = true{ending}"),
    }
}

// Removing a retired flag must not discard its trailing comment.
fn remove_legacy_line(content: &str, key: Range<usize>, value: Range<usize>) -> Edit {
    let start = content[..key.start].rfind('\n').map_or(0, |i| i + 1);
    let end = content[value.end..]
        .find('\n')
        .map_or(content.len(), |i| value.end + i + 1);
    let tail = &content[value.end..end];
    let bom = if start == 0 && content.starts_with('\u{feff}') {
        "\u{feff}"
    } else {
        ""
    };
    let indent = content[start + bom.len()..key.start]
        .chars()
        .take_while(|ch| matches!(ch, ' ' | '\t'))
        .collect::<String>();
    let text = match tail.find('#') {
        Some(comment) => format!("{bom}{indent}{}", &tail[comment..]),
        None => bom.to_string(),
    };
    Edit {
        range: start..end,
        text,
    }
}

fn remove_inline_legacy(
    content: &str,
    key: Range<usize>,
    value: Range<usize>,
    inline: Range<usize>,
) -> io::Result<Edit> {
    let bytes = content.as_bytes();
    let mut after = value.end;
    while after < inline.end && matches!(bytes[after], b' ' | b'\t') {
        after += 1;
    }
    let range = if bytes.get(after) == Some(&b',') {
        key.start..after + 1
    } else {
        let mut before = key.start;
        while before > inline.start && matches!(bytes[before - 1], b' ' | b'\t') {
            before -= 1;
        }
        if before > inline.start && bytes[before - 1] == b',' {
            before - 1..value.end
        } else if bytes.get(after) == Some(&b'}')
            && bytes.get(before.wrapping_sub(1)) == Some(&b'{')
        {
            key.start..value.end
        } else {
            return Err(invalid_config());
        }
    };
    Ok(Edit {
        range,
        text: String::new(),
    })
}

/// Parse the complete document and edit only the top-level feature flag spans.
/// `DocumentMut` serialization can reorder dotted keys and normalize line endings,
/// so the parser's source spans are used to retain unrelated bytes verbatim.
pub(super) fn with_hooks(content: &str) -> io::Result<String> {
    let document = parse(content)?;
    let Some(item) = document.as_table().get("features") else {
        let edit = append_features(content);
        let mut updated = content.to_string();
        updated.replace_range(edit.range, &edit.text);
        return hooks_enabled(&updated)
            .then_some(updated)
            .ok_or_else(invalid_config);
    };
    let features = item.as_table_like().ok_or_else(invalid_config)?;
    let hooks = features.get("hooks");
    let legacy = features.get("codex_hooks");
    if hooks.is_some_and(|value| value.as_bool().is_none())
        || legacy.is_some_and(|value| value.as_bool().is_none())
    {
        return Err(invalid_config());
    }

    let mut edits = Vec::new();
    if let Some(legacy) = legacy {
        let key = features
            .key("codex_hooks")
            .and_then(|key| key.span())
            .ok_or_else(invalid_config)?;
        let old_value = span(legacy)?;
        if hooks.is_none() {
            let name = match content.as_bytes().get(key.start) {
                Some(b'"') => "\"hooks\"",
                Some(b'\'') => "'hooks'",
                _ => "hooks",
            };
            edits.push(Edit {
                range: key,
                text: name.to_string(),
            });
            if legacy.as_bool() != Some(true) {
                edits.push(Edit {
                    range: old_value,
                    text: "true".to_string(),
                });
            }
        } else if item.as_inline_table().is_some() {
            edits.push(remove_inline_legacy(content, key, old_value, span(item)?)?);
        } else {
            edits.push(remove_legacy_line(content, key, old_value));
        }
    }

    if let Some(hooks) = hooks {
        if hooks.as_bool() != Some(true) {
            edits.push(Edit {
                range: span(hooks)?,
                text: "true".to_string(),
            });
        }
    } else if legacy.is_none() {
        if item.as_inline_table().is_some() {
            let inline = span(item)?;
            let close = inline.end.checked_sub(1).ok_or_else(invalid_config)?;
            if content.as_bytes().get(close) != Some(&b'}') {
                return Err(invalid_config());
            }
            edits.push(Edit {
                range: close..close,
                text: if features.is_empty() {
                    "hooks = true"
                } else {
                    ", hooks = true"
                }
                .to_string(),
            });
        } else if let Some(table) = item.as_table() {
            if table.is_dotted() {
                let first = features
                    .get_values()
                    .into_iter()
                    .next()
                    .ok_or_else(invalid_config)?
                    .1;
                let first_span = first.span().ok_or_else(invalid_config)?;
                edits.push(insert_after_line(
                    content,
                    first_span.end,
                    "features.hooks = true",
                ));
            } else if table.is_implicit() {
                edits.push(append_features(content));
            } else {
                let header = table.span().ok_or_else(invalid_config)?;
                edits.push(insert_after_line(content, header.start, "hooks = true"));
            }
        } else {
            return Err(invalid_config());
        }
    }

    edits.sort_by_key(|edit| std::cmp::Reverse(edit.range.start));
    let mut updated = content.to_string();
    for edit in edits {
        updated.replace_range(edit.range, &edit.text);
    }
    hooks_enabled(&updated)
        .then_some(updated)
        .ok_or_else(invalid_config)
}

/// Retain an exclusive, owner-private copy of the exact original bytes.
pub(super) fn backup(path: &Path, original: &[u8]) -> io::Result<()> {
    let parent = path.parent().ok_or_else(invalid_config)?;
    let name = path
        .file_name()
        .ok_or_else(invalid_config)?
        .to_string_lossy();
    for _ in 0..128 {
        let sequence = NEXT_BACKUP.fetch_add(1, Ordering::Relaxed);
        let backup = parent.join(format!(
            ".herdr-codex-{name}-{}-{sequence}.bak",
            std::process::id()
        ));
        let mut file = match crate::platform::create_config_temporary(&backup, true) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let result = file.write_all(original).and_then(|()| file.sync_all());
        drop(file);
        if let Err(error) = result {
            let _ = fs::remove_file(&backup);
            return Err(error);
        }
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "cannot allocate a private Codex config backup",
    ))
}
