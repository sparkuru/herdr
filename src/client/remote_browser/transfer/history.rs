use super::*;
use std::time::{Duration, Instant};

const MAX_BATCH: usize = 16;
const MAX_BYTES: u64 = 256 * 1024 * 1024;
const MAX_HISTORY: usize = 64;

pub(super) struct Review {
    directory: Option<String>,
    paths: Vec<String>,
}

pub(super) struct Entry {
    action: TransferAction,
    result: String,
    retry: bool,
    saved: bool,
    staged: Option<(u64, String, Instant)>,
}

// Parse terminal path lists, never evaluate shell text. Only explicit
// confirmation can authorize reading any of these paths from the client.
fn dropped_paths(text: &str) -> Option<Vec<String>> {
    if text.len() > 64 * 1024 {
        return None;
    }
    let mut paths = Vec::new();
    let mut path = String::new();
    let mut quote = None;
    let mut escaped = false;
    for c in text.chars().chain([' ']) {
        if escaped {
            path.push(c);
            escaped = false;
        } else if c == '\\' && quote != Some('\'') {
            escaped = true;
        } else if let Some(open) = quote {
            if open == c {
                quote = None;
            } else {
                path.push(c);
            }
        } else if matches!(c, '\'' | '"') {
            quote = Some(c);
        } else if c.is_ascii_whitespace() {
            if path.is_empty() {
                continue;
            }
            if paths.len() == MAX_BATCH
                || path.len() > 4096
                || path.chars().any(char::is_control)
                || !std::path::Path::new(&path).is_absolute()
                || std::path::Path::new(&path).file_name().is_none()
            {
                return None;
            }
            paths.push(std::mem::take(&mut path));
        } else {
            path.push(c);
        }
    }
    (!paths.is_empty() && quote.is_none() && !escaped && path.is_empty()).then_some(paths)
}

impl Transfers {
    pub(in crate::client::remote_browser) fn panel_open(&self) -> bool {
        self.panel || self.review.is_some()
    }

    pub(in crate::client::remote_browser) fn take_focus(&mut self) -> bool {
        std::mem::take(&mut self.focus)
    }

    pub(in crate::client::remote_browser) fn invalidate(&mut self) {
        self.dismiss();
        self.armed = false;
        self.current = None;
        self.queue.clear();
        self.batch_limit = None;
        self.history.clear();
        self.staged.clear();
        self.staged_action = None;
        self.selected = 0;
    }

    fn approve(&mut self, review: Review) {
        self.queue = review
            .paths
            .into_iter()
            .map(|local| {
                if let Some(directory) = &review.directory {
                    TransferAction::Upload {
                        directory: directory.clone(),
                        local,
                    }
                } else {
                    TransferAction::Stage { local }
                }
            })
            .collect();
        self.batch_limit = Some(MAX_BYTES);
        self.staged.clear();
        self.panel = true;
    }
}

impl RemoteBrowser {
    pub(in crate::client) fn offer_pane_drop(&mut self, text: &str) -> bool {
        if !std::mem::take(&mut self.transfers.armed)
            || !self.transfers.stage
            || !self.visible()
            || self.local
            || self.mode != Mode::Files
        {
            return false;
        }
        self.propose_drop(text, None);
        self.transfers.focus = true;
        true
    }

    pub(in crate::client::remote_browser) fn offer_folder_drop(&mut self, text: &str) {
        if self.mode != Mode::Files || !self.transfers.upload || self.local || self.path_menu {
            return;
        }
        let Some(Row::File(item)) = self
            .rows
            .get(self.selected)
            .filter(|r| matches!(r, Row::File(item) if item.dir))
        else {
            self.path_notice("Select a destination folder");
            return;
        };
        self.propose_drop(text, Some(item.path.clone()));
    }

    fn propose_drop(&mut self, text: &str, directory: Option<String>) {
        if self.transfers.current.is_some()
            || !self.transfers.queue.is_empty()
            || self.transfers.action.is_some()
        {
            self.path_notice("Transfer busy");
            return;
        }
        let Some(paths) = dropped_paths(text) else {
            self.path_notice("Expected 1–16 absolute paths");
            return;
        };
        self.replace(None);
        self.transfers.review = Some(Review { directory, paths });
        self.transfers.selected = 0;
        self.dirty = true;
    }

    pub(in crate::client) fn approved_batch(&self) -> bool {
        self.transfers.batch_limit.is_some()
    }

    pub(in crate::client) fn stop_batch(&mut self) {
        let t = &mut self.transfers;
        t.queue.clear();
        t.batch_limit = None;
        t.staged.clear();
        t.staged_action = None;
        t.armed = false;
    }

    pub(in crate::client) fn stage_supported(&self) -> bool {
        self.transfers.stage
    }

    pub(in crate::client) fn set_stage_support(&mut self, stage: bool) {
        if self.transfers.stage != stage {
            self.transfers.stage = stage;
            self.transfers.armed = false;
            self.dirty = true;
        }
    }

    pub(in crate::client) fn begin_transfer(&mut self, action: TransferAction) {
        self.transfers.current = Some(action);
        self.message = None;
        self.set_transfer_status(Some("Preparing transfer".into()));
    }

    pub(in crate::client) fn reserve_upload(&mut self, size: u64) -> bool {
        if let Some(budget) = &mut self.transfers.batch_limit {
            let Some(remaining) = budget.checked_sub(size) else {
                return false;
            };
            *budget = remaining;
        }
        true
    }

    pub(in crate::client) fn end_transfer(
        &mut self,
        result: String,
        saved: bool,
        retry: bool,
        staged: Option<(u64, String)>,
    ) -> bool {
        self.set_transfer_status(None);
        let t = &mut self.transfers;
        if let Some(action) = t.current.take() {
            let staged = staged.map(|(id, path)| {
                t.staged.push(id);
                (id, path, Instant::now())
            });
            t.history.push_front(Entry {
                action,
                result: clean(&result),
                retry,
                saved,
                staged,
            });
            t.history.truncate(MAX_HISTORY);
            t.selected = 0;
        }
        let more = !t.queue.is_empty();
        if !more {
            t.batch_limit = None;
            if !t.staged.is_empty() {
                t.staged_action = Some((true, std::mem::take(&mut t.staged)));
            }
        }
        self.path_notice(&result);
        more
    }

    pub(in crate::client) fn take_staged_action(&mut self) -> Option<(bool, Vec<u64>)> {
        self.transfers.staged_action.take()
    }

    pub(in crate::client::remote_browser) fn transfer_panel_input(&mut self, event: Event) {
        let key = match event {
            Event::Key {
                kind: ClientKeyKind::Release | ClientKeyKind::Repeat,
                ..
            } => return,
            Event::Key { code, .. } => code,
            Event::TextCommit(text) if text.len() == 1 => Key::Char(text.as_bytes()[0] as char),
            Event::Mouse {
                kind: ClientMouseKind::ScrollUp,
                ..
            } => Key::Up,
            Event::Mouse {
                kind: ClientMouseKind::ScrollDown,
                ..
            } => Key::Down,
            Event::Mouse {
                kind: ClientMouseKind::Down(ClientMouseButton::Left),
                position,
                ..
            } => {
                let (ClientMousePosition::Cell { row, .. }
                | ClientMousePosition::Pixels { row, .. }) = position;
                if row == 0 {
                    Key::Esc
                } else if row == 1 {
                    Key::Up
                } else {
                    Key::Down
                }
            }
            _ => return,
        };
        // A paste and Enter in the same input batch must not skip review.
        let presented = !self.dirty;
        self.dirty = true;
        let t = &mut self.transfers;
        let count = t.review.as_ref().map_or(t.history.len(), |r| r.paths.len());
        match key {
            Key::Esc | Key::Char('t') => {
                t.dismiss();
                self.message = None;
            }
            Key::Up | Key::Char('k') => t.selected = t.selected.saturating_sub(1),
            Key::Down | Key::Char('j') => {
                t.selected = (t.selected + 1).min(count.saturating_sub(1))
            }
            Key::Enter if t.review.is_some() => {
                if presented && self.size.is_some_and(|s| s.rows >= 6 && s.cols >= 18) {
                    if let Some(review) = t.review.take() {
                        t.approve(review);
                        t.selected = 0;
                    }
                }
            }
            _ if t.review.is_some() => {}
            Key::Char('x') => self.transfer_shortcut('x'),
            _ if t.current.is_some() || !t.queue.is_empty() || t.staged_action.is_some() => {}
            Key::Char('s') if t.stage => {
                t.armed = true;
                t.panel = false;
                self.leave = true;
                self.path_notice("Drop files into Pane · t to disarm");
            }
            Key::Char('r' | 'c' | 'i') => {
                let Some(entry) = t.history.get_mut(t.selected) else {
                    return;
                };
                if key == Key::Char('r') {
                    if entry.retry {
                        entry.retry = false;
                        t.action = Some(entry.action.clone());
                    } else {
                        self.path_notice("Retry unavailable");
                    }
                    return;
                }
                let insert = key == Key::Char('i');
                if !entry.saved {
                    self.path_notice("No completed file");
                    return;
                }
                match &entry.action {
                    TransferAction::Stage { .. } => {
                        if let Some((operation, _, _)) = entry
                            .staged
                            .as_ref()
                            .filter(|(_, _, at)| at.elapsed() < Duration::from_secs(3600))
                        {
                            t.staged_action = Some((insert, vec![*operation]));
                        } else {
                            self.path_notice("Staged file expired");
                        }
                    }
                    TransferAction::Upload { directory, local } if self.paths => {
                        if let Some(name) = std::path::Path::new(local)
                            .file_name()
                            .and_then(|v| v.to_str())
                        {
                            let path = if directory.is_empty() {
                                name.into()
                            } else {
                                format!("{directory}/{name}")
                            };
                            self.path_action = Some(PathSelection {
                                path,
                                absolute: true,
                                insert,
                            });
                        }
                    }
                    TransferAction::Download { local, .. } if !insert => {
                        let copied = crate::selection::write_osc52_bytes(local.as_bytes());
                        self.path_notice(if copied {
                            "Clipboard write sent"
                        } else {
                            "Clipboard unavailable"
                        });
                    }
                    _ => self.path_notice("Path action unavailable"),
                }
            }
            _ => {}
        }
    }

    pub(in crate::client::remote_browser) fn draw_transfers(
        &self,
        buffer: &mut Buffer,
        palette: &Palette,
        normal: Style,
    ) {
        let t = &self.transfers;
        let h = buffer.area.height;
        let width = buffer.area.width;
        let accent = normal.fg(palette.accent).add_modifier(Modifier::BOLD);
        if h < 6 || buffer.area.width < 18 {
            line(buffer, 0, "Resize workspace", accent);
            return;
        }
        if let Some(review) = &t.review {
            line(
                buffer,
                0,
                &format!("Confirm {}/{} · ↑↓", t.selected + 1, review.paths.len()),
                accent,
            );
            line(
                buffer,
                1,
                &path_label(&review.paths[t.selected], width),
                normal,
            );
            let target = review.directory.as_ref().map_or_else(
                || "Pane · stage 1h + insert".into(),
                |dir| format!("{}/{}", self.root, dir),
            );
            line(buffer, 2, &path_label(&target, width), normal);
            line(buffer, 3, "256 MiB total", normal);
            line(buffer, h - 1, "Enter all · Esc back", accent);
            return;
        }
        line(
            buffer,
            0,
            &format!("Transfers · {} waiting", t.queue.len()),
            accent,
        );
        let mut y = 1;
        if let Some(current) = &t.current {
            line(
                buffer,
                y,
                t.status.as_deref().unwrap_or("Transferring"),
                accent,
            );
            let (source, destination) = labels(current);
            line(
                buffer,
                y + 1,
                &format!("↑ {}", path_label(source, width - 2)),
                normal,
            );
            line(
                buffer,
                y + 2,
                &format!("→ {}", path_label(destination, width - 2)),
                normal,
            );
            y += 3;
        }
        if let Some(entry) = t.history.get(t.selected) {
            let (source, destination) = labels(&entry.action);
            let target = entry
                .staged
                .as_ref()
                .map_or(destination, |(_, path, _)| path.as_str());
            for (row, text) in (y..h - 2).zip([
                format!("{}/{} · ↑↓", t.selected + 1, t.history.len()),
                path_label(source, width),
                format!("→ {}", path_label(target, width - 2)),
                entry.result.clone(),
            ]) {
                line(buffer, row, &text, normal);
            }
        } else if y == 1 {
            line(buffer, 1, "No history", normal);
        }
        let hint = if t.current.is_some() {
            "x Cancel batch"
        } else if t.stage {
            "s Pane drop · Esc back"
        } else {
            "Esc back"
        };
        line(
            buffer,
            h - 2,
            self.message.as_deref().unwrap_or(hint),
            normal.fg(palette.yellow),
        );
        line(
            buffer,
            h - 1,
            if t.current.is_some() {
                "x Cancel · Esc back"
            } else {
                "r Retry c Copy i Insert"
            },
            accent,
        );
    }
}

fn path_label(text: &str, width: u16) -> String {
    let editor = TextEditor::new(&clean(text), false);
    // The editor reserves one cell for its cursor. Use it for the ellipsis.
    let (visible, _) = editor.viewport(width);
    if visible.len() < editor.len() {
        format!("…{visible}")
    } else {
        visible.to_owned()
    }
}

fn labels(action: &TransferAction) -> (&str, &str) {
    match action {
        TransferAction::Download { remote, local } => (remote, local),
        TransferAction::Upload { directory, local } => (
            local,
            if directory.is_empty() {
                "Workspace root"
            } else {
                directory
            },
        ),
        TransferAction::Stage { local } => (local, "Pane staging"),
        TransferAction::Cancel => ("", ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_workspace_transfer_drops_are_bounded_and_preserve_order() {
        assert_eq!(
            dropped_paths("'/tmp/中文 a' /tmp/escaped\\ name\n/tmp/third").unwrap(),
            ["/tmp/中文 a", "/tmp/escaped name", "/tmp/third"]
        );
        assert!(dropped_paths(&"/tmp/a ".repeat(17)).is_none());
        for bad in [
            "",
            "relative",
            "/tmp/good relative",
            "'/tmp/unclosed",
            "/tmp/a\x1bb",
            "/tmp/a '/tmp/b\nc'",
        ] {
            assert!(dropped_paths(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn remote_workspace_transfer_requires_review_before_enter() {
        let mut b = RemoteBrowser {
            size: Some(ClientSurfaceSize { cols: 30, rows: 12 }),
            files: true,
            ..Default::default()
        };
        b.set_stage_support(true);
        b.transfers.armed = true;
        assert!(b.offer_pane_drop("/tmp/foo"));
        let enter = Event::Key {
            code: Key::Enter,
            modifiers: 0,
            kind: ClientKeyKind::Press,
            repeat_count: 1,
            shifted_codepoint: None,
            generated_text: None,
            tracks_release: false,
            physical_key_id: None,
            windows_record: None,
        };
        b.transfer_panel_input(enter.clone());
        assert!(b.take_transfer_action().is_none());
        b.dirty = false;
        b.transfer_panel_input(enter);
        assert_eq!(
            b.take_transfer_action(),
            Some(TransferAction::Stage {
                local: "/tmp/foo".into()
            })
        );
        assert_eq!(path_label("/tmp/中文", 5), "…中文");
    }

    #[test]
    fn remote_workspace_transfer_partial_batch_inserts_only_successes_once() {
        let mut b = RemoteBrowser::default();
        b.transfers.approve(Review {
            directory: None,
            paths: vec!["/a".into(), "/b".into(), "/c".into()],
        });
        for (id, local) in [(1, "/a"), (2, "/b"), (3, "/c")] {
            let action = b.take_transfer_action().unwrap();
            assert_eq!(
                action,
                TransferAction::Stage {
                    local: local.into()
                }
            );
            b.begin_transfer(action);
            assert!(b.take_transfer_action().is_none());
            assert!(b.reserve_upload(10));
            assert!(!b.reserve_upload(MAX_BYTES));
            let saved = id != 2;
            let staged = saved.then(|| (id, format!("/stage{id}")));
            assert_eq!(
                b.end_transfer("result".into(), saved, !saved, staged),
                id != 3
            );
        }
        assert_eq!(b.take_staged_action(), Some((true, vec![1, 3])));
        assert!(b.take_staged_action().is_none());
        b.transfer_panel_input(Event::TextCommit("r".into()));
        assert!(b.take_transfer_action().is_none());
        b.transfer_panel_input(Event::TextCommit("j".into()));
        b.transfer_panel_input(Event::TextCommit("r".into()));
        assert_eq!(
            b.take_transfer_action(),
            Some(TransferAction::Stage { local: "/b".into() })
        );
        b.transfer_panel_input(Event::TextCommit("r".into()));
        assert!(b.take_transfer_action().is_none());
        b.reset(false);
        assert!(b.transfers.history.is_empty());
        assert!(b.take_staged_action().is_none());
    }

    #[test]
    fn remote_workspace_transfer_expired_and_unknown_results_do_not_replay() {
        let mut b = RemoteBrowser::default();
        b.begin_transfer(TransferAction::Stage { local: "/a".into() });
        b.end_transfer("ready".into(), true, false, Some((7, "/tmp/stage".into())));
        b.take_staged_action();
        b.transfers.history[0].staged.as_mut().unwrap().2 =
            Instant::now() - Duration::from_secs(3601);
        for key in ["c", "i"] {
            b.transfer_panel_input(Event::TextCommit(key.into()));
            assert!(b.take_staged_action().is_none());
        }
        b.begin_transfer(TransferAction::Upload {
            directory: "dest".into(),
            local: "/a".into(),
        });
        b.end_transfer("result unknown".into(), false, false, None);
        b.transfer_panel_input(Event::TextCommit("r".into()));
        assert!(b.take_transfer_action().is_none());
    }
}
