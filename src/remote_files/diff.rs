//! Read-only Git previews run under the same deadline as their status snapshot.
use super::{changes, command, text, valid, Budget, Data, MAX_BYTES};
use std::io;
use std::path::Path;

pub(super) fn preview(
    root: &Path,
    path: &str,
    staged: bool,
    budget: &Budget<'_>,
) -> io::Result<Data> {
    if !valid(path) {
        return Err(io::Error::other("Invalid diff path"));
    }
    let status = changes(root, budget, Some(path))?;
    let mark = status
        .rows
        .iter()
        .find_map(|(name, xy)| (name == path).then(|| xy.as_bytes()[usize::from(!staged)]));
    let (mut lines, mut truncated) = match mark {
        None | Some(b' ') => (Vec::new(), false),
        Some(b'?') if staged => (Vec::new(), false),
        Some(b'?') => untracked(root, path)?,
        Some(mark) => {
            let mut args = vec![
                "--literal-pathspecs",
                "-c",
                "core.fsmonitor=false",
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--ignore-submodules=all",
                "--relative",
                "--patch",
                "--unified=3",
                "--output-indicator-new=+",
                "--output-indicator-old=-",
                "--output-indicator-context= ",
            ];
            if staged {
                args.push("--cached");
            }
            args.extend(["--", path]);
            if mark == b'R' {
                if let Some(source) = status.source.as_deref() {
                    args.push(source);
                }
            }
            let (mut bytes, overflow) = command(root, "git", &args, budget)?;
            let truncated = overflow || bytes.len() > MAX_BYTES;
            bytes.truncate(MAX_BYTES);
            let text = String::from_utf8_lossy(&bytes);
            let mut rows = text.lines();
            let lines = rows
                .by_ref()
                .take(4096)
                .map(|line| line.replace(|c: char| c.is_control() && c != '\t', " "))
                .collect();
            (lines, truncated || rows.next().is_some())
        }
    };
    // Account for added headers, diff markers and lossy UTF-8 expansion.
    let mut remaining = MAX_BYTES;
    let mut keep = 0;
    for line in lines.iter_mut().take(4096) {
        if keep > 0 {
            if remaining == 0 {
                break;
            }
            remaining -= 1;
        }
        keep += 1;
        if line.len() > remaining {
            line.truncate(line.floor_char_boundary(remaining));
            truncated = true;
            break;
        }
        remaining -= line.len();
    }
    truncated |= keep < lines.len();
    lines.truncate(keep);
    Ok(Data::Diff {
        changes: status.rows,
        lines,
        truncated,
    })
}

// Use the regular no-follow loader instead of git diff --no-index, which
// accepts arbitrary filesystem paths and has platform-specific null devices.
fn untracked(root: &Path, path: &str) -> io::Result<(Vec<String>, bool)> {
    let Data::Text { lines, truncated } = text(root, path)? else {
        return Err(io::Error::other("Could not read untracked file"));
    };
    let mut patch = vec![format!("New file: {path}")];
    if !lines.is_empty() {
        patch.push(format!("@@ -0,0 +1,{} @@", lines.len()));
        patch.extend(lines.into_iter().map(|line| format!("+{line}")));
    }
    Ok((patch, truncated))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote_files::{execute, tests::Fixture, tool_available, Query};
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    #[test]
    fn workspace_diff_distinguishes_index_worktree_and_literal_paths() {
        if !tool_available("git") {
            return;
        }
        let tmp = Fixture::new("diff");
        let cancel = AtomicBool::new(false);
        let git = |args: &[&str]| {
            command(
                &tmp.0,
                "git",
                args,
                &Budget {
                    cancelled: &cancel,
                    deadline: Instant::now() + Duration::from_secs(4),
                },
            )
            .unwrap();
        };
        let diff = |path: &str, staged| {
            let query = Query::Diff {
                path: path.into(),
                staged,
            };
            let Data::Diff { lines, .. } = execute(&tmp.0, query, &cancel).unwrap() else {
                panic!();
            };
            lines.join("\n")
        };
        git(&["init", "-q"]);
        let file = "[a].txt";
        std::fs::write(tmp.0.join(file), "index\n").unwrap();
        assert!(diff(file, false).contains("+index"));
        std::fs::write(tmp.0.join("a.txt"), "unrelated\n").unwrap();
        std::fs::write(tmp.0.join("many"), "文\n".repeat(4096)).unwrap();
        let patch = diff("many", false);
        assert_eq!(patch.lines().count(), 4096);
        std::fs::write(tmp.0.join("many"), "文".repeat(MAX_BYTES / 3)).unwrap();
        assert!(diff("many", false).len() <= MAX_BYTES);
        git(&["add", "."]);
        std::fs::write(tmp.0.join(file), "worktree\n").unwrap();
        let staged = diff(file, true);
        assert!(staged.contains("+index"));
        assert!(!staged.contains("worktree") && !staged.contains("unrelated"));
        assert!(diff(file, false).contains("-index\n+worktree"));
        std::fs::remove_file(tmp.0.join(file)).unwrap();
        assert!(diff(file, false).contains("-index"));
        assert!(diff("gone", false).is_empty());
        std::fs::write(tmp.0.join(file), b"a\0b").unwrap();
        assert!(diff(file, false).contains("Binary files"));
        std::fs::write(tmp.0.join(file), vec![b'x'; MAX_BYTES + 100]).unwrap();
        let query = Query::Diff {
            path: file.into(),
            staged: false,
        };
        assert!(matches!(
            execute(&tmp.0, query, &cancel),
            Ok(Data::Diff {
                truncated: true,
                ..
            })
        ));
        let escape = Query::Diff {
            path: "../outside".into(),
            staged: false,
        };
        assert!(execute(&tmp.0, escape, &cancel).is_err());
    }
}
