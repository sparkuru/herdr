//! Restricted search for hosts without ripgrep. Fixed exclusions deliberately
//! do not interpret ignore files or consult paths outside the selected root.
use super::{fs, valid, validate_query, Budget, Data, MAX_BYTES, MAX_MATCHES};
use regex::RegexBuilder;
use std::io::{self, Read};
use std::path::Path;

const MAX_FILE: usize = 1024 * 1024;
const MAX_DEPTH: usize = 16;

struct Limits {
    entries: usize,
    directories: usize,
    bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            entries: 4096,
            directories: 128,
            bytes: 16 * MAX_FILE,
        }
    }
}

pub(super) fn search(root: &Path, query: &str, budget: &Budget<'_>) -> io::Result<Data> {
    scan(root, query, budget, Limits::default())
}

fn scan(root: &Path, query: &str, budget: &Budget<'_>, mut limits: Limits) -> io::Result<Data> {
    budget.check()?;
    validate_query(query)?;
    if query.chars().count() > 256 {
        return Err(io::Error::other(
            "Literal search accepts up to 256 characters",
        ));
    }
    let needle = RegexBuilder::new(&regex::escape(query))
        .case_insensitive(true)
        .build()
        .map_err(io::Error::other)?;
    let mut directories = vec![(String::new(), 0)];
    limits.directories -= 1;
    let mut matches = Vec::new();
    let mut output_bytes = 0;
    let mut truncated = false;
    let mut bytes = Vec::new();
    'walk: while let Some((path, depth)) = directories.pop() {
        budget.check()?;
        let children = match fs::list(root, Path::new(&path)) {
            Ok(children) => children,
            Err(err) if path.is_empty() => return Err(err),
            Err(_) => {
                truncated = true;
                continue;
            }
        };
        for entry in children {
            budget.check()?;
            if limits.entries == 0 || limits.bytes == 0 {
                truncated = true;
                break 'walk;
            }
            limits.entries -= 1;
            let Ok(entry) = entry else {
                truncated = true;
                continue;
            };
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name.starts_with('.')
                || matches!(
                    name.as_str(),
                    "node_modules" | "target" | "dist" | "build" | "vendor" | "__pycache__"
                )
            {
                continue;
            }
            let relative = if path.is_empty() {
                name
            } else {
                format!("{path}/{name}")
            };
            if !valid(&relative) {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                truncated = true;
                continue;
            };
            if kind.is_dir() {
                if depth == MAX_DEPTH || limits.directories == 0 {
                    truncated = true;
                } else {
                    limits.directories -= 1;
                    directories.push((relative, depth + 1));
                }
                continue;
            }
            if !kind.is_file() {
                continue;
            }
            if read_file(root, &relative, budget, &mut limits.bytes, &mut bytes).is_err() {
                budget.check()?;
                truncated = true;
                continue;
            }
            // Validate the whole file before emitting even its first line.
            let Ok(text) = std::str::from_utf8(&bytes) else {
                continue;
            };
            if text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
            {
                continue;
            }
            for (index, line) in text.lines().enumerate() {
                budget.check()?;
                let Some(found) = needle.find(line) else {
                    continue;
                };
                let start = line[..found.start()]
                    .char_indices()
                    .rev()
                    .nth(63)
                    .map_or(0, |(index, _)| index);
                let snippet: String = line[start..]
                    .chars()
                    .take(320)
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .collect();
                output_bytes += relative.len() + snippet.len();
                if matches.len() == MAX_MATCHES || output_bytes > MAX_BYTES {
                    truncated = true;
                    break 'walk;
                }
                matches.push((relative.clone(), index + 1, snippet));
            }
        }
    }
    budget.check()?;
    Ok(Data::Search { matches, truncated })
}

fn read_file(
    root: &Path,
    relative: &str,
    budget: &Budget<'_>,
    remaining: &mut usize,
    bytes: &mut Vec<u8>,
) -> io::Result<()> {
    let mut file = fs::read(root, Path::new(relative))?;
    let size = file.metadata()?.len();
    if size > MAX_FILE.min(*remaining) as u64 {
        return Err(io::Error::other("File exceeds search budget"));
    }
    bytes.clear();
    let mut chunk = [0; 8192];
    while bytes.len() < size as usize {
        budget.check()?;
        let count = chunk.len().min(size as usize - bytes.len());
        let n = file.read(&mut chunk[..count])?;
        if n == 0 {
            break;
        }
        *remaining -= n;
        bytes.extend_from_slice(&chunk[..n]);
    }
    if bytes.len() as u64 != size || file.metadata()?.len() != size {
        return Err(io::Error::other("File changed during search"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::Fixture;
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    fn budget(cancelled: &AtomicBool) -> Budget<'_> {
        Budget {
            cancelled,
            deadline: Instant::now() + Duration::from_secs(4),
        }
    }

    #[test]
    fn workspace_files_literal_only_emits_complete_text_and_stays_in_root() {
        let tmp = Fixture::new("literal");
        let outside = Fixture::new("external");
        fs::write(outside.0.join("other"), "a+b").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(&outside.0, tmp.0.join("linked")).unwrap();
            symlink(outside.0.join("other"), tmp.0.join("file-link")).unwrap();
        }
        fs::create_dir(tmp.0.join("target")).unwrap();
        fs::write(tmp.0.join("target/generated"), "a+b").unwrap();
        fs::write(tmp.0.join(".hidden"), "a+b").unwrap();
        fs::write(tmp.0.join("binary"), b"a+b\n\x00").unwrap();
        fs::write(tmp.0.join("invalid"), b"a+b\n\xff").unwrap();
        fs::write(tmp.0.join("control"), "a+b\n\x1b[31m").unwrap();
        fs::create_dir(tmp.0.join("sub")).unwrap();
        fs::write(tmp.0.join(".gitignore"), "sub/").unwrap();
        fs::write(tmp.0.join("sub/文 件"), "aaab\r\nA+B\r\n尾 a+b").unwrap();
        assert_eq!(
            search(&tmp.0, "a+b", &budget(&AtomicBool::new(false))).unwrap(),
            Data::Search {
                matches: vec![
                    ("sub/文 件".into(), 2, "A+B".into()),
                    ("sub/文 件".into(), 3, "尾 a+b".into()),
                ],
                truncated: false,
            }
        );
    }

    #[test]
    fn workspace_files_literal_bounds_traversal_and_bytes() {
        let tmp = Fixture::new("bounds");
        fs::create_dir(tmp.0.join("sub")).unwrap();
        fs::write(tmp.0.join("sub/large"), "match").unwrap();
        let cancelled = AtomicBool::new(false);
        let budget = budget(&cancelled);
        for limits in [
            Limits {
                entries: 1,
                ..Limits::default()
            },
            Limits {
                directories: 1,
                ..Limits::default()
            },
            Limits {
                bytes: 4,
                ..Limits::default()
            },
        ] {
            assert_eq!(
                scan(&tmp.0, "match", &budget, limits).unwrap(),
                Data::Search {
                    matches: vec![],
                    truncated: true
                }
            );
        }
        fs::write(tmp.0.join("sub/large"), "match\n".repeat(MAX_MATCHES + 1)).unwrap();
        let Data::Search { matches, truncated } = search(&tmp.0, "match", &budget).unwrap() else {
            panic!()
        };
        assert!(truncated);
        assert_eq!(matches.len(), MAX_MATCHES);
        assert_eq!(matches.last().unwrap().1, MAX_MATCHES);
        cancelled.store(true, Ordering::Relaxed);
        assert!(search(&tmp.0, "match", &budget)
            .unwrap_err()
            .to_string()
            .contains("cancelled"));
    }

    #[test]
    fn workspace_files_literal_refuses_oversize_files_and_centers_long_matches() {
        let tmp = Fixture::new("long");
        fs::write(
            tmp.0.join("oversize"),
            format!("find{}", "x".repeat(MAX_FILE)),
        )
        .unwrap();
        fs::write(tmp.0.join("normal"), format!("{}find", "文".repeat(500))).unwrap();
        let cancelled = AtomicBool::new(false);
        let budget = budget(&cancelled);
        let Data::Search { matches, truncated } = search(&tmp.0, "find", &budget).unwrap() else {
            panic!()
        };
        assert!(truncated);
        assert_eq!(matches.len(), 1);
        assert!(matches[0].2.ends_with("find"));
        assert!(search(&tmp.0, &"文".repeat(257), &budget).is_err());
        assert!(search(&tmp.0, "a\nb", &budget).is_err());
        assert!(search(&tmp.0, "", &budget).is_err());
    }
}
