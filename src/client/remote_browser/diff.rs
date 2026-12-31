use super::*;
use std::time::{Duration, Instant};

pub(super) struct Watch {
    query: Query,
    deadline: Instant,
    lines: Vec<String>,
    truncated: bool,
}

// Git porcelain XY uses one column per comparison. Both question
// marks represent a single untracked entry, never a staged change.
fn comparison(xy: &str, column: usize) -> Option<bool> {
    match xy.as_bytes().get(column)? {
        b' ' => None,
        b'?' if column == 0 => None,
        _ => Some(column == 0),
    }
}

impl RemoteBrowser {
    pub(super) fn mark_at(&self, x: u16, y: u16) -> Option<(usize, bool)> {
        let size = self.size?;
        if !self.diff_supported || self.mode != Mode::Files || x >= size.cols {
            return None;
        }
        let column = x.checked_sub(size.cols.checked_sub(2)?)?;
        let body = self.body(size);
        if !body.contains(&y) {
            return None;
        }
        let index = self.top + usize::from(y - body.start);
        let Row::File(item) = self.rows.get(index)? else {
            return None;
        };
        if item.dir {
            return None;
        }
        let xy = self.git_marks.get(&item.path)?;
        // Files displays both question marks, Git lists the file only once.
        let column = if xy == "??" { 1 } else { usize::from(column) };
        Some((index, comparison(xy, column)?))
    }

    pub(super) fn open_mark(&mut self, x: u16, y: u16) -> bool {
        let Some((index, staged)) = self.mark_at(x, y) else {
            return false;
        };
        let Row::File(item) = &self.rows[index] else {
            return false;
        };
        self.selected = index;
        self.replace(Some(Query::Diff {
            path: item.path.clone(),
            staged,
        }));
        true
    }

    pub(in crate::client) fn set_diff_support(&mut self, supported: bool) {
        if !supported && self.diff_supported && (self.watch.is_some() || self.loading_diff) {
            self.replace(None);
        }
        self.diff_supported = supported;
    }

    pub(in crate::client) fn diff_due(&self, now: Instant) -> bool {
        self.visible() && self.watch.as_ref().is_some_and(|w| now >= w.deadline)
    }

    pub(in crate::client) fn diff_refresh(&self, now: Instant) -> Option<Query> {
        self.watch
            .as_ref()
            .filter(|w| now >= w.deadline)
            .map(|w| w.query.clone())
    }

    pub(in crate::client) fn live_diff_status(
        &mut self,
        path: &str,
        staged: bool,
        changes: Vec<(String, String)>,
    ) -> bool {
        if changes.len() != self.git_marks.len()
            || changes
                .iter()
                .any(|(p, xy)| self.git_marks.get(p) != Some(xy))
        {
            self.update_git(changes);
            self.dirty = true;
        }
        self.git_marks
            .get(path)
            .is_some_and(|xy| comparison(xy, usize::from(!staged)) == Some(staged))
    }

    pub(super) fn update_git(&mut self, changes: Vec<(String, String)>) {
        self.git_marks = changes.iter().cloned().collect();
        if self.mode != Mode::Git {
            return;
        }
        let selection = match self.rows.get(self.selected) {
            Some(Row::Change(path, _, staged)) => Some((path.clone(), *staged)),
            _ => None,
        };
        self.rows.clear();
        for (column, title) in ["Staged", "Changes"].into_iter().enumerate() {
            let group = changes
                .iter()
                .filter_map(|(path, xy)| {
                    let staged = comparison(xy, column)?;
                    Some(Row::Change(
                        path.clone(),
                        xy.chars().nth(column)?.to_string(),
                        staged,
                    ))
                })
                .collect::<Vec<_>>();
            self.rows
                .push(Row::Section(format!("{title} ({})", group.len())));
            self.rows.extend(group);
        }
        self.selected = selection
            .and_then(|(path, staged)| {
                self.rows.iter().position(
                    |row| matches!(row, Row::Change(p, _, s) if p == &path && *s == staged),
                )
            })
            .unwrap_or_else(|| self.selected.min(self.rows.len().saturating_sub(1)));
        self.top = self.top.min(self.selected);
    }

    pub(super) fn receive_diff(
        &mut self,
        path: String,
        staged: bool,
        lines: Vec<String>,
        truncated: bool,
        changes: Vec<(String, String)>,
    ) {
        self.loading_diff = false;
        self.update_git(changes);
        if self
            .git_marks
            .get(&path)
            .is_none_or(|xy| comparison(xy, usize::from(!staged)) != Some(staged))
        {
            self.replace(None);
            self.message = Some("Change no longer present".into());
            return;
        }
        // Only present a replacement when the bytes changed. In particular,
        // unchanged polls must not reset the reader's current hunk.
        let deadline = Instant::now() + Duration::from_secs(1);
        if let Some(watch) = &mut self.watch {
            if watch.lines == lines && watch.truncated == truncated {
                watch.deadline = deadline;
                return;
            }
        }
        let group = if staged { "Staged" } else { "Changes" };
        let mut title = format!("{group} · {}", clean(&path));
        if truncated {
            title.insert_str(0, "[truncated] ");
        }
        let mut text = lines.join("\n");
        text.retain(|c| !c.is_control() || matches!(c, '\n' | '\t'));
        self.diff_preview = Some((title, text, self.watch.is_some()));
        self.watch = Some(Watch {
            query: Query::Diff { path, staged },
            deadline,
            lines,
            truncated,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_marks_follow_tree_scroll_and_keep_refresh_in_files() {
        let mut b = RemoteBrowser {
            files: true,
            read: true,
            diff_supported: true,
            size: Some(ClientSurfaceSize { cols: 20, rows: 8 }),
            tools: Some((true, true)),
            root: "repo".into(),
            ..Default::default()
        };
        b.rows = ["other", "dir/both.rs", "new"]
            .into_iter()
            .map(|path| {
                Row::File(Item {
                    path: path.into(),
                    dir: false,
                })
            })
            .collect();
        b.top = 1;
        b.selected = 1;
        let changes = vec![
            ("dir/both.rs".into(), "MM".into()),
            ("new".into(), "??".into()),
        ];
        b.update_git(changes.clone());
        let palette = Palette::catppuccin();
        let mut buf = Buffer::empty(Rect::new(0, 0, 20, 8));
        b.toolbar_hover(18, 2);
        b.draw(&mut buf, &palette, Style::default());
        assert_eq!(buf[(18, 2)].bg, palette.accent);
        assert_ne!(buf[(19, 2)].bg, palette.accent);
        assert!((0..20)
            .map(|x| buf[(x, 1)].symbol())
            .collect::<String>()
            .starts_with("View diff"));
        b.toolbar_hover(5, 2);
        assert!(b.hover.is_none());
        for (x, y, path, staged) in [
            (18, 2, "dir/both.rs", true),
            (19, 2, "dir/both.rs", false),
            (18, 3, "new", false),
            (19, 3, "new", false),
        ] {
            b.click(x, y);
            let query = b.next_query().unwrap();
            assert_eq!(
                query,
                Query::Diff {
                    path: path.into(),
                    staged
                }
            );
            b.receive(
                query,
                Ok(Data::Diff {
                    changes: changes.clone(),
                    lines: vec!["+added".into()],
                    truncated: false,
                }),
            );
            assert!(b.diff_preview.is_some() && b.watch.is_some());
            assert!(b.mode == Mode::Files && b.top == 1 && b.rows.len() == 3);
        }
        b.click(4, 2);
        assert!(matches!(b.next_query(),Some(Query::Read{path}) if path=="dir/both.rs"));
        assert!(b.watch.is_none());
        b.update_git(vec![("dir/both.rs".into(), " M".into())]);
        assert!(b.mark_at(18, 2).is_none());
        b.set_diff_support(false);
        b.click(19, 2);
        assert!(matches!(b.next_query(), Some(Query::Read { .. })));
    }
}
