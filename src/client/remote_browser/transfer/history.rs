use super::*;
mod footer;
pub(super) mod format;
mod list;
mod pending;
use std::time::{Duration, Instant};

pub(super) const MAX_BATCH: usize = 16;
const MAX_BYTES: u64 = crate::protocol::files::UPLOAD_LIMIT;
const MAX_HISTORY: usize = 64;

pub(super) struct Review {
    pub(super) directory: Option<String>,
    pub(super) paths: Vec<String>,
}

pub(super) struct Entry {
    root: String,
    attempts: usize,
    action: TransferAction,
    result: String,
    size: Option<u64>,
    retry: bool,
    saved: bool,
    staged: Option<(u64, String, Instant)>,
}

impl Entry {
    fn failed(&self) -> bool {
        !self.saved && self.result != "Cancelled" && !self.result.starts_with("Skipped:")
    }
}

fn download_summary([done, skipped, failed]: [usize; 3]) -> String {
    format!("{done} done · {skipped} skipped · {failed} failed")
}

// Parse terminal path lists, never evaluate shell text. Only explicit
// confirmation can authorize reading any of these paths from the client.
pub(super) fn dropped_paths(text: &str) -> Option<Vec<String>> {
    dropped_paths_checked(text).ok().flatten()
}

// Err distinguishes an oversized drop from plain clipboard text.
pub(in crate::client::remote_browser) fn dropped_paths_checked(
    text: &str,
) -> Result<Option<Vec<String>>, ()> {
    if text.len() > 64 * 1024 {
        return Err(());
    }
    let mut paths = Vec::new();
    let mut path = String::new();
    let mut quote = None;
    let mut escaped = false;
    for c in text.chars().chain([' ']) {
        if escaped {
            path.push(c);
            escaped = false;
        } else if c == '\\' && std::path::MAIN_SEPARATOR != '\\' && quote != Some('\'') {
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
            if paths.len() == MAX_BATCH {
                return Err(());
            }
            if path.len() > 4096
                || path.chars().any(char::is_control)
                || !std::path::Path::new(&path).is_absolute()
                || std::path::Path::new(&path).file_name().is_none()
            {
                return Ok(None);
            }
            paths.push(std::mem::take(&mut path));
        } else {
            path.push(c);
        }
    }
    Ok((!paths.is_empty() && quote.is_none() && !escaped && path.is_empty()).then_some(paths))
}

const RETRY: &str = "Retry";
const COPY: &str = "Copy path";
const INSERT: &str = "Insert path";

impl Transfers {
    fn history_actions(&self, paths: bool) -> Vec<&'static str> {
        let mut labels = Vec::new();
        let Some(entry) = self.history.get(self.selected) else {
            return labels;
        };
        if self.has_details() {
            labels.push("Details");
        }
        if entry.retry {
            labels.push(RETRY);
        }
        if entry.saved {
            match &entry.action {
                TransferAction::Upload { .. } if paths => labels.extend([COPY, INSERT]),
                TransferAction::Stage { .. }
                    if self.stage
                        && entry
                            .staged
                            .as_ref()
                            .is_some_and(|(_, _, at)| at.elapsed() < Duration::from_secs(3600)) =>
                {
                    labels.extend([COPY, INSERT])
                }
                TransferAction::Download { .. } | TransferAction::BatchDownload { .. } => {
                    labels.push(COPY)
                }
                _ => {}
            }
        }
        labels
    }

    fn menu_input(&mut self, event: Event) -> Option<Key> {
        let popup = self.popup.as_mut()?;
        let index = match event {
            Event::Key {
                kind: ClientKeyKind::Release,
                ..
            } => return None,
            Event::Key { code: Key::Esc, .. } => None,
            Event::Mouse {
                kind: ClientMouseKind::Moved,
                position,
                ..
            } => {
                let (ClientMousePosition::Cell { column, row }
                | ClientMousePosition::Pixels { column, row, .. }) = position;
                if let Some(index) = popup.hit(column, row) {
                    popup.highlighted = index;
                }
                return None;
            }
            Event::Key { code: Key::Up, .. } => {
                popup.move_by(-1);
                return None;
            }
            Event::Key {
                code: Key::Down, ..
            } => {
                popup.move_by(1);
                return None;
            }
            Event::Key {
                code: code @ (Key::PageUp | Key::PageDown),
                ..
            } => {
                let page = popup.page_size();
                popup.move_by(if code == Key::PageUp { -page } else { page });
                return None;
            }
            Event::Key {
                code: code @ (Key::Home | Key::End),
                ..
            } => {
                popup.select(if code == Key::Home { 0 } else { usize::MAX });
                return None;
            }
            Event::Mouse {
                kind: kind @ (ClientMouseKind::ScrollUp | ClientMouseKind::ScrollDown),
                ..
            } => {
                popup.move_by(if kind == ClientMouseKind::ScrollUp {
                    -3
                } else {
                    3
                });
                return None;
            }
            Event::Key {
                code: Key::Enter,
                kind: ClientKeyKind::Press,
                ..
            } => Some(popup.highlighted),
            Event::Mouse {
                kind: ClientMouseKind::Down(button),
                position,
                ..
            } => {
                let (ClientMousePosition::Cell { column, row }
                | ClientMousePosition::Pixels { column, row, .. }) = position;
                if button == ClientMouseButton::Left {
                    let index = popup.hit(column, row);
                    if index.is_none() && popup.contains(column, row) {
                        return None;
                    }
                    index
                } else {
                    None
                }
            }
            _ => return None,
        };
        let label = index.and_then(|i| popup.labels.get(i).copied());
        self.close_popup();
        match label {
            Some(RETRY) => Some(Key::Char('r')),
            Some("Details") => {
                self.toggle_details();
                None
            }
            Some(COPY) => Some(Key::Char('c')),
            Some(INSERT) => Some(Key::Char('i')),
            _ => None,
        }
    }

    pub(in crate::client::remote_browser) fn panel_open(&self) -> bool {
        self.panel || self.review.is_some()
    }

    pub(in crate::client::remote_browser) fn take_focus(&mut self) -> bool {
        std::mem::take(&mut self.focus)
    }

    pub(in crate::client::remote_browser) fn invalidate(&mut self) {
        self.dismiss();
        self.armed = false;
        if self.owned {
            self.clear_pending_downloads();
            return;
        }
        self.action = None;
        self.status = None;
        self.current = None;
        self.queue.clear();
        self.upload_review = Default::default();
        self.reviewed_sizes.clear();
        self.batch_limit = None;
        self.summary = None;
        self.history.clear();
        self.clear_pending_downloads();
        self.list_top = 0;
        self.progress = None;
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
        if self.mode != Mode::Files || !self.transfers.upload || self.local || self.menu.is_some() {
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
        if let Some(review) = &mut self.transfers.review {
            // Paste has no pointer coordinates. Keep the destination captured
            // by the initial drop, including one-shot pane staging.
            if review.paths.len() + paths.len() > MAX_BATCH {
                self.path_notice("Max 16 files");
                return;
            }
            self.transfers.upload_review.clear_pending();
            review.paths.extend(paths);
            self.transfers.selected = review.paths.len() - 1;
            self.transfers.footer_focus = None;
            self.transfers.button_hover = None;
            self.message = None;
            self.dirty = true;
            return;
        }
        let panel = self.transfers.panel;
        self.replace(None);
        self.transfers.panel = panel;
        self.transfers.details_offset = None;
        self.transfers.review = Some(Review { directory, paths });
        self.transfers.selected = 0;
        self.dirty = true;
    }

    pub(in crate::client) fn reviewed_size(&self, index: usize) -> Option<u64> {
        self.transfers.reviewed_sizes.get(index).copied()
    }

    pub(in crate::client) fn queued_transfers(&self) -> &VecDeque<TransferAction> {
        &self.transfers.queue
    }

    pub(in crate::client) fn restore_batch(
        &mut self,
        actions: VecDeque<TransferAction>,
        completed: usize,
        skipped: &[usize],
    ) {
        self.stop_batch();
        let t = &mut self.transfers;
        t.owned = true;
        t.panel = true;
        t.batch_limit = Some(MAX_BYTES);
        t.queue = actions;
        let counts = [completed.saturating_sub(skipped.len()), skipped.len(), 0];
        t.summary = Some(counts);
        for index in 0..completed {
            let saved = !skipped.contains(&index);
            if let Some(action) = t.queue.pop_front() {
                if !t
                    .history
                    .iter()
                    .any(|e| e.saved && e.action == action && e.root == self.root)
                {
                    t.history.push_front(Entry {
                        root: self.root.clone(),
                        attempts: 1,
                        action,
                        result: if saved {
                            "Transfer complete"
                        } else {
                            "Skipped: destination already exists"
                        }
                        .into(),
                        size: None,
                        retry: false,
                        saved,
                        staged: None,
                    });
                    t.history.truncate(MAX_HISTORY);
                }
            }
        }
        if let Some(first) = self.transfers.queue.pop_front() {
            self.begin_transfer(first);
            self.transfers.summary = Some(counts);
            self.set_transfer_status(Some("Checking transfer…".into()));
        }
    }

    pub(in crate::client) fn own_transfers(&mut self, owned: bool) {
        self.transfers.owned = owned;
    }

    // Keep only the transfer projection and its pending upload invalidations.
    // No prompt, review, browser request, staged path or terminal action travels.
    pub(in crate::client) fn detach_transfers(&mut self) -> Option<Box<Self>> {
        let t = &mut self.transfers;
        if !t.owned && t.history.is_empty() {
            return None;
        }
        let mut saved = Self::default();
        saved.root.clone_from(&self.root);
        saved.transfers.history = std::mem::take(&mut t.history);
        saved
            .transfers
            .history
            .retain(|entry| !matches!(entry.action, TransferAction::Stage { .. }));
        if t.owned {
            let panel = t.panel;
            t.dismiss();
            t.clear_pending_downloads();
            t.armed = false;
            t.panel = panel;
            t.history = std::mem::take(&mut saved.transfers.history);
            saved.transfers = std::mem::take(t);
            t.download = saved.transfers.download;
            t.manifest = saved.transfers.manifest;
            t.upload = saved.transfers.upload;
            t.tree = saved.transfers.tree;
            t.stage = saved.transfers.stage;
        } else if saved.transfers.history.is_empty() {
            return None;
        } else {
            saved.transfers.panel = t.panel;
            saved.transfers.summary = t.summary.take();
        }
        saved.uploads = std::mem::take(&mut self.uploads);
        saved.uploads.interrupt();
        Some(Box::new(saved))
    }

    pub(in crate::client) fn attach_transfers(&mut self, mut saved: Self) {
        let t = &mut saved.transfers;
        t.download = self.transfers.download;
        t.manifest = self.transfers.manifest;
        t.upload = self.transfers.upload;
        t.tree = self.transfers.tree;
        t.stage = self.transfers.stage;
        t.panel &= self.mode == Mode::Files;
        self.transfers = saved.transfers;
        self.uploads = saved.uploads;
        self.dirty = true;
    }

    pub(in crate::client) fn approved_batch(&self) -> bool {
        self.transfers.batch_limit.is_some()
    }

    pub(in crate::client) fn stop_batch(&mut self) {
        let t = &mut self.transfers;
        t.queue.clear();
        t.upload_review = Default::default();
        t.reviewed_sizes.clear();
        t.batch_limit = None;
        t.summary = None;
        t.staged.clear();
        t.staged_action = None;
        t.armed = false;
    }

    pub(in crate::client) fn stage_supported(&self) -> bool {
        self.transfers.stage
    }

    pub(in crate::client) fn set_stage_support(&mut self, stage: bool) {
        if self.transfers.stage != stage {
            self.transfers.close_popup();
            if !stage
                && self
                    .transfers
                    .review
                    .as_ref()
                    .is_some_and(|r| r.directory.is_none())
            {
                self.transfers.dismiss();
            }
            self.transfers.stage = stage;
            self.transfers.armed = false;
            self.dirty = true;
        }
    }

    pub(in crate::client) fn begin_transfer(&mut self, action: TransferAction) {
        self.transfers.close_popup();
        let t = &mut self.transfers;
        t.footer_focus = None;
        t.button_hover = None;
        t.root_at_start.clone_from(&self.root);
        // Popping a queued job already made room for it in the list.
        // A user browsing older entries keeps the same selected record.
        if t.batch_limit.is_none() && (t.selected > 0 || t.details_open()) {
            t.selected += 1;
            t.list_top += 1;
        }
        if t.batch_limit.is_none()
            || (!t.owned
                && !matches!(action, TransferAction::BatchDownload { .. })
                && t.upload_review.approved.is_empty())
        {
            t.summary = None;
        }
        t.current = Some(action);
        t.progress = None;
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
        let size = self.transfers.progress.take().map(|p| p.total);
        self.set_transfer_status(None);
        let t = &mut self.transfers;
        t.close_popup();
        t.footer_focus = None;
        t.button_hover = None;
        if let Some(action) = t.current.take() {
            let staged = staged.map(|(id, path)| {
                t.staged.push(id);
                (id, path, Instant::now())
            });
            let result = clean(&result);
            if let Some(counts) = &mut t.summary {
                let index = if saved {
                    0
                } else if result.starts_with("Skipped:") {
                    1
                } else {
                    2
                };
                counts[index] += 1;
            }
            let duplicate = !saved
                && result != "Cancelled"
                && !result.contains("unknown")
                && t.history.front().is_some_and(|prev| {
                    !prev.saved
                        && prev.root == t.root_at_start
                        && prev.action == action
                        && prev.result == result
                });
            if duplicate {
                if let Some(prev) = t.history.front_mut() {
                    prev.attempts = prev.attempts.saturating_add(1);
                    prev.retry = retry;
                }
            } else {
                t.history.push_front(Entry {
                    root: t.root_at_start.clone(),
                    attempts: 1,
                    action,
                    result,
                    size,
                    retry,
                    saved,
                    staged,
                });
                t.history.truncate(MAX_HISTORY);
            }
            // The active row disappears before the remaining queue. Only
            // distinct completions insert a new row above the older entries.
            let remap = |index: usize| {
                if duplicate || index <= t.queue.len() {
                    index.saturating_sub(1)
                } else {
                    index
                }
            };
            let last = (t.queue.len() + t.history.len()).saturating_sub(1);
            if remap(t.selected) > last {
                t.details_offset = None;
            }
            t.selected = remap(t.selected).min(last);
            t.list_top = remap(t.list_top).min(t.selected);
        }
        let more = !t.queue.is_empty();
        if !more {
            t.upload_review = Default::default();
            t.reviewed_sizes.clear();
            t.batch_limit = None;
            if !t.staged.is_empty() {
                t.staged_action = Some((true, std::mem::take(&mut t.staged)));
            }
        }
        if !t.panel {
            let notice = if more {
                result
            } else {
                t.summary.map(download_summary).unwrap_or(result)
            };
            self.path_notice(&notice);
        } else {
            self.message = None;
            self.dirty = true;
        }
        more
    }

    pub(in crate::client) fn take_staged_action(&mut self) -> Option<(bool, Vec<u64>)> {
        self.transfers.staged_action.take()
    }

    pub(in crate::client::remote_browser) fn transfer_panel_input(&mut self, event: Event) {
        let mut clicked = None;
        let key = if self.transfers.popup_open() {
            let before = self.transfers.popup.as_ref().map(|p| p.highlighted);
            let key = self.transfers.menu_input(event);
            self.dirty |= before != self.transfers.popup.as_ref().map(|p| p.highlighted);
            let Some(key) = key else { return };
            key
        } else {
            match event {
                Event::Paste(text) if self.transfers.reviewing() => {
                    self.propose_drop(&text, None);
                    return;
                }
                Event::Paste(text)
                    if self.transfers.panel
                        && !self.transfers.details_open()
                        && self.transfers.upload
                        && !self.transfers.armed
                        && self.transfers.staged_action.is_none()
                        && self.mode == Mode::Files
                        && !self.local
                        && !self.root.is_empty() =>
                {
                    self.propose_drop(&text, Some(String::new()));
                    return;
                }
                Event::Key {
                    kind: ClientKeyKind::Press,
                    code,
                    ..
                } => code,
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
                    kind: ClientMouseKind::Down(button),
                    position,
                    ..
                } => {
                    let (ClientMousePosition::Cell { column, row }
                    | ClientMousePosition::Pixels { column, row, .. }) = position;
                    let Some(size) = self.panel_size() else {
                        return;
                    };
                    if size.rows < 6 || size.cols < 12 || column >= size.cols || row >= size.rows {
                        return;
                    }
                    let t = &mut self.transfers;
                    if let Some(review) = &t.review {
                        if size.cols < 18 {
                            return;
                        }
                        if button == ClientMouseButton::Left && !self.dirty {
                            let selected = review
                                .visible(t.review_count(review), t.selected, size.rows)
                                .find(|(_, y)| row == *y)
                                .map(|(index, _)| index);
                            if let Some(index) = selected {
                                t.selected = index;
                                t.footer_focus = None;
                                t.button_hover = None;
                                self.dirty = true;
                                return;
                            }
                        }
                    }
                    if t.show_pending_downloads() {
                        let area = t
                            .footer_layout(size, self.paths)
                            .content(size.cols, self.message.is_some());
                        if button == ClientMouseButton::Left
                            && !self.dirty
                            && area.contains((column, row).into())
                        {
                            let index = t.pending_top(area.height) + usize::from(row - area.y);
                            if index >= t.pending_downloads.len() {
                                return;
                            }
                            t.pending_index = index;
                            t.footer_focus = None;
                            t.button_hover = None;
                            self.dirty = true;
                            return;
                        }
                    } else if t.review.is_none() && !t.details_open() && !self.dirty {
                        let hit = t
                            .visible_tasks(size, self.message.is_some(), self.paths)
                            .find(|(_, rect)| (rect.y..rect.bottom()).contains(&row))
                            .map(|(index, _)| index);
                        if let Some(index) = hit {
                            if matches!(button, ClientMouseButton::Left | ClientMouseButton::Right)
                            {
                                t.selected = index;
                                t.footer_focus = None;
                                self.message = None;
                                t.button_hover = None;
                                self.dirty = true;
                            }
                            if button == ClientMouseButton::Right
                                && t.current.is_none()
                                && t.queue.is_empty()
                                && t.staged_action.is_none()
                            {
                                let labels = t.history_actions(self.paths);
                                if !labels.is_empty() {
                                    let separators_before: Vec<_> = labels
                                        .windows(2)
                                        .enumerate()
                                        .filter_map(|(index, pair)| {
                                            (matches!(pair[1], COPY | INSERT) && pair[0] != pair[1])
                                                .then_some(index + 1)
                                        })
                                        .collect();
                                    t.popup =
                                        Popup::new(column, row, labels, size, &separators_before);
                                } else {
                                    self.path_notice("No actions available");
                                }
                            }
                            return;
                        }
                    }
                    if button != ClientMouseButton::Left {
                        return;
                    }
                    let Some((label, key)) = self.button_at(column, row) else {
                        return;
                    };
                    clicked = Some(label);
                    // A completion or selection change can remap a footer cell.
                    if self.dirty && key != Key::Esc {
                        return;
                    }
                    key
                }
                _ => return,
            }
        };
        // A paste and Enter in the same input batch must not skip review.
        let presented = !self.dirty
            && self
                .panel_size()
                .is_some_and(|s| s.rows >= 6 && s.cols >= 18);
        self.dirty = true;
        let panel_size = self.panel_size();
        let t = &mut self.transfers;
        let key = if let Some(size) = panel_size {
            let footer = t.footer_layout(size, self.paths);
            let activation =
                clicked.or_else(|| (key == Key::Enter).then_some(t.footer_focus).flatten());
            if clicked.is_some() {
                t.footer_focus = None;
            }
            if t.show_pending_downloads() {
                if activation == Some("Clear") {
                    t.clear_pending_downloads();
                    self.message = None;
                } else if let Some(key) = footer.navigate(t, key) {
                    self.pending_download_key(key);
                }
                return;
            }
            match activation {
                Some("Clear") if !t.reviewing() && !t.details_open() => {
                    t.history.clear();
                    if t.batch_limit.is_none() {
                        t.summary = None;
                    }
                    t.selected = t.selected.min(t.task_count().saturating_sub(1));
                    t.list_top = t.list_top.min(t.selected);
                    t.footer_focus = None;
                    t.button_hover = None;
                    return;
                }
                Some("Refresh") => return self.request_refresh(),
                Some("Details") => {
                    self.message = None;
                    t.footer_focus = None;
                    return t.toggle_details();
                }
                _ => {}
            }
            let Some(key) = footer.navigate(t, key) else {
                return;
            };
            if t.details_open() {
                match key {
                    Key::Esc | Key::Char('t') => t.toggle_details(),
                    Key::Down | Key::Char('j') => {
                        t.scroll_details(true, footer.content(size.cols, false))
                    }
                    Key::Up | Key::Char('k') => {
                        t.scroll_details(false, footer.content(size.cols, false))
                    }
                    _ => {}
                }
                return;
            }
            key
        } else {
            key
        };
        let count = t
            .review
            .as_ref()
            .map_or_else(|| t.task_count(), |r| t.review_count(r));
        match key {
            Key::Esc if t.review.is_some() && t.panel => {
                t.review = None;
                t.upload_review.clear_pending();
                t.selected = 0;
                t.footer_focus = None;
                t.button_hover = None;
                self.message = None;
            }
            Key::Esc | Key::Char('t') => {
                t.dismiss();
                self.message = None;
            }
            Key::Up | Key::Down | Key::Char('j' | 'k') => {
                t.selected = if matches!(key, Key::Up | Key::Char('k')) {
                    t.selected.saturating_sub(1)
                } else {
                    (t.selected + 1).min(count.saturating_sub(1))
                };
                if let Some(size) = panel_size.filter(|_| t.review.is_none()) {
                    let top = t
                        .visible_tasks(size, self.message.is_some(), self.paths)
                        .next()
                        .map_or(0, |(index, _)| index);
                    t.list_top = top;
                    t.button_hover = None;
                }
            }
            Key::Enter if t.review.is_some() => {
                if presented {
                    if let Some(review) = t.review.take() {
                        t.footer_focus = None;
                        t.button_hover = None;
                        self.message = None;
                        if t.tree && review.directory.is_some() {
                            t.confirm_or_scan(review);
                        } else {
                            t.approve(review);
                        }
                        t.selected = 0;
                    }
                }
            }
            _ if t.review.is_some() => {}
            Key::Char('x') => self.transfer_shortcut('x'),
            _ if t.current.is_some() || !t.queue.is_empty() || t.staged_action.is_some() => {}
            Key::Char('d') if t.download => self.transfer_shortcut('d'),
            Key::Char('U') if t.upload => self.transfer_shortcut('U'),
            Key::Char('u') if t.upload => self.transfer_shortcut('u'),
            Key::Char('s') if t.stage => {
                t.armed = true;
                t.panel = false;
                self.leave = true;
                self.path_notice("Drop files into the pane");
            }
            Key::Char('r' | 'c' | 'i') => {
                let Some(entry) = t.history.get_mut(t.selected) else {
                    return;
                };
                if key == Key::Char('r') {
                    if entry.retry {
                        entry.retry = false;
                        if let TransferAction::Upload { directory, local } = &entry.action {
                            if t.tree {
                                t.review = Some(Review {
                                    directory: Some(directory.clone()),
                                    paths: vec![local.clone()],
                                });
                                t.upload_review.requested = true;
                                t.selected = 0;
                                t.details_offset = None;
                                return;
                            }
                        }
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
                        self.report_download_copy(copied);
                    }
                    TransferAction::BatchDownload { root, relative, .. } if !insert => {
                        let local = std::path::Path::new(root).join(relative);
                        let copied = crate::selection::write_osc52_bytes(
                            local.as_os_str().as_encoded_bytes(),
                        );
                        self.report_download_copy(copied);
                    }
                    _ => self.path_notice("Path action unavailable"),
                }
            }
            _ => {}
        }
    }

    fn report_download_copy(&mut self, copied: bool) {
        self.path_notice(if copied {
            "Clipboard write sent"
        } else {
            "Clipboard unavailable"
        });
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
        if h < 6 || width < 12 || (t.reviewing() && width < 18) {
            line(buffer, 0, "Resize workspace", accent);
            return;
        }

        self.draw_list(buffer, palette, normal);
    }
}

impl Review {
    fn visible(
        &self,
        count: usize,
        selected: usize,
        height: u16,
    ) -> impl Iterator<Item = (usize, u16)> {
        let rows = usize::from(height.saturating_sub(5));
        let top = selected
            .saturating_sub(rows / 2)
            .min(count.saturating_sub(rows));
        (top..count)
            .take(rows)
            .enumerate()
            .map(|(row, index)| (index, row as u16 + 3))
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

#[cfg(test)]
impl RemoteBrowser {
    pub(in crate::client) fn test_upload_review(&mut self, paths: Vec<String>) {
        self.size = Some(ClientSurfaceSize { cols: 48, rows: 16 });
        self.files = true;
        self.set_transfer_support(true, true);
        self.transfers.approve(Review {
            directory: Some("target".into()),
            paths,
        });
    }

    pub(in crate::client) fn test_download_review(&mut self, root: &str) {
        self.transfers.batch_limit = Some(u64::MAX);
        self.transfers.summary = Some([0; 3]);
        self.transfers.reviewed_sizes = vec![1, 1];
        for name in ["a", "b"] {
            self.transfers
                .queue
                .push_back(TransferAction::BatchDownload {
                    remote: name.into(),
                    root: root.into(),
                    relative: name.into(),
                    dir: false,
                });
        }
    }

    pub(in crate::client) fn test_transfer_results(&self) -> Vec<(&str, bool)> {
        self.transfers
            .history
            .iter()
            .map(|entry| (entry.result.as_str(), entry.retry))
            .collect()
    }

    pub(in crate::client) fn test_cancel_transfer(&mut self) {
        self.transfer_shortcut('x');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_workspace_transfer_background_download_survives_hide_until_root_changes() {
        let mut b = RemoteBrowser::default();
        b.set_root("/remote".into());
        b.transfers.summary = Some([0; 3]);
        b.transfers.batch_limit = Some(u64::MAX);
        for name in ["one", "two"] {
            b.transfers.queue.push_back(TransferAction::BatchDownload {
                remote: name.into(),
                root: "/local".into(),
                relative: name.into(),
                dir: false,
            });
        }
        let first = b.take_transfer_action().expect("first file");
        b.begin_transfer(first);
        b.hide_workspace();
        assert!(b.end_transfer("Download complete".into(), true, false, None));
        b.hide_workspace();
        b.resume_root(false, "/remote".into(), false);
        assert!(b.downloading_batch());
        assert_eq!(b.transfers.queue.len(), 1);
        b.resume_root(false, "/other".into(), true);
        assert!(!b.downloading_batch());
        assert!(b.take_transfer_action().is_none());
    }

    #[test]
    fn remote_workspace_transfer_download_summary_survives_history_eviction() {
        let mut b = RemoteBrowser::default();
        b.transfers.summary = Some([0; 3]);
        b.transfers.batch_limit = Some(u64::MAX);
        for i in 0..MAX_HISTORY + 2 {
            b.transfers.queue.push_back(TransferAction::BatchDownload {
                remote: format!("folder/{i}"),
                root: "/tmp".into(),
                relative: format!("folder/{i}"),
                dir: false,
            });
        }
        let mut n = 0;
        while let Some(action) = b.transfers.queue.pop_front() {
            b.begin_transfer(action);
            let result = match n {
                0 => "Skipped: destination already exists",
                1 => "Remote error",
                _ => "Download complete",
            };
            b.end_transfer(result.into(), n >= 2, false, None);
            n += 1;
        }
        assert_eq!(b.transfers.history.len(), MAX_HISTORY);
        assert_eq!(b.transfers.summary, Some([MAX_HISTORY, 1, 1]));
        assert!(!b.approved_batch());
        b.stop_batch();
        assert!(b.transfers.summary.is_none());
    }

    #[test]
    fn remote_workspace_transfer_list_scroll_and_pointer_select_same_retry_target() {
        let mut b = RemoteBrowser {
            size: Some(ClientSurfaceSize { cols: 32, rows: 24 }),
            files: true,
            ..Default::default()
        };
        b.set_transfer_support(false, true);
        b.text("t");
        for i in 0..6 {
            b.begin_transfer(TransferAction::Upload {
                directory: String::new(),
                local: format!("/file{i}"),
            });
            b.end_transfer("failed".into(), false, true, None);
        }
        let mouse = |kind, row| Event::Mouse {
            kind,
            position: ClientMousePosition::Cell { column: 1, row },
            geometry: None,
            modifiers: 0,
            lines: 1,
        };
        for _ in 0..4 {
            b.transfer_panel_input(mouse(ClientMouseKind::ScrollDown, 2));
        }
        assert_eq!(b.transfers.selected, 4);
        b.transfer_panel_input(mouse(ClientMouseKind::Down(ClientMouseButton::Left), 7));
        assert!(b.take_transfer_action().is_none());
        assert!(b.transfers.list_top > 0);
        b.dirty = false;
        b.transfer_panel_input(mouse(ClientMouseKind::Down(ClientMouseButton::Right), 3));
        assert!(b.transfers.popup_open());
        b.transfers.close_popup();
        b.transfer_panel_input(Event::TextCommit("r".into()));
        assert_eq!(
            b.take_transfer_action(),
            Some(TransferAction::Upload {
                directory: String::new(),
                local: "/file1".into()
            })
        );
    }

    #[test]
    fn remote_workspace_transfer_history_menu_closes_when_target_changes() {
        let mut b = RemoteBrowser {
            size: Some(ClientSurfaceSize { cols: 30, rows: 12 }),
            ..Default::default()
        };
        let click = |button, column, row| Event::Mouse {
            kind: ClientMouseKind::Down(button),
            position: ClientMousePosition::Cell { column, row },
            geometry: None,
            modifiers: 0,
            lines: 1,
        };
        b.begin_transfer(TransferAction::Stage { local: "/a".into() });
        b.end_transfer("failed".into(), false, true, None);
        b.dirty = false;
        b.transfer_panel_input(click(ClientMouseButton::Right, 2, 2));
        assert!(b.transfers.popup_open());
        b.begin_transfer(TransferAction::Stage { local: "/b".into() });
        b.end_transfer("failed".into(), false, true, None);
        assert!(!b.transfers.popup_open());
        b.transfer_panel_input(click(ClientMouseButton::Left, 3, 3));
        assert!(b.take_transfer_action().is_none());
    }

    #[cfg(windows)]
    #[test]
    fn remote_workspace_transfer_upload_tree_preserves_windows_drop_separators() {
        let paths = dropped_paths(r#""C:\目录 a\child" \\host\share\name"#).unwrap();
        assert_eq!(paths, [r"C:\目录 a\child", r"\\host\share\name"]);
    }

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
    fn remote_workspace_transfer_panel_drop_reviews_root_and_keeps_original_selection() {
        let mut b = RemoteBrowser {
            size: Some(ClientSurfaceSize { cols: 30, rows: 12 }),
            files: true,
            root: "/work".into(),
            ..Default::default()
        };
        b.set_transfer_support(false, true);
        b.text("t");
        let paste = |path: &str| (INSTANCE.into(), Event::Paste(path.into()));
        b.input(vec![paste("/tmp/a "), paste("/tmp/b ")]);
        let review = b.transfers.review.as_ref().expect("pending root upload");
        assert_eq!(review.directory.as_deref(), Some(""));
        assert_eq!(review.paths, ["/tmp/a", "/tmp/b"]);
        assert_eq!(b.transfers.selected, 1);
        b.input(vec![paste(&"/tmp/c ".repeat(15))]);
        assert_eq!(b.transfers.review.as_ref().unwrap().paths.len(), 2);
        assert!(b.take_transfer_action().is_none());
    }

    #[test]
    fn remote_workspace_transfer_drop_respects_pointer_and_folder_focus() {
        for (dir, over_panel, expected) in [
            (true, false, "folder"),
            (true, true, ""),
            (false, false, ""),
        ] {
            let mut b = RemoteBrowser {
                size: Some(ClientSurfaceSize { cols: 28, rows: 30 }),
                files: true,
                root: "/repo".into(),
                ..Default::default()
            };
            b.set_transfer_support(true, true);
            b.rows.push(Row::File(Item {
                path: "folder".into(),
                dir,
            }));
            b.text("t");
            b.split.focus_files();
            if over_panel {
                let row = b.divider().unwrap() + 2;
                b.input(vec![(
                    INSTANCE.into(),
                    Event::Mouse {
                        kind: ClientMouseKind::Moved,
                        position: ClientMousePosition::Cell { column: 4, row },
                        geometry: None,
                        modifiers: 0,
                        lines: 1,
                    },
                )]);
            }
            b.input(vec![(INSTANCE.into(), Event::Paste("/tmp/local".into()))]);
            assert_eq!(
                b.transfers.review.as_ref().unwrap().directory.as_deref(),
                Some(expected)
            );
            assert!(b.take_transfer_action().is_none());
        }
    }

    #[test]
    fn remote_workspace_transfer_review_scroll_click_and_confirm_folder() {
        let mut b = RemoteBrowser {
            size: Some(ClientSurfaceSize { cols: 30, rows: 12 }),
            files: true,
            root: "/work".into(),
            ..Default::default()
        };
        b.set_transfer_support(false, true);
        b.propose_drop("/tmp/a /tmp/b", Some("folder".into()));
        b.input(vec![(
            INSTANCE.into(),
            Event::Paste("/tmp/c /tmp/d".into()),
        )]);
        let mut buf = Buffer::empty(Rect::new(0, 0, 30, 12));
        b.draw(&mut buf, &Palette::catppuccin(), Style::default());
        let y = b.divider().unwrap();
        assert_eq!(buf[(0, y)].symbol(), "─");
        assert_eq!(buf[(0, 10)].symbol(), "─");
        assert_eq!(buf[(5, y + 3)].symbol(), "c");
        let mouse = |b: &mut RemoteBrowser, row, kind| {
            b.dirty = false;
            b.input(vec![(
                INSTANCE.into(),
                Event::Mouse {
                    kind,
                    position: ClientMousePosition::Cell { column: 0, row },
                    geometry: None,
                    modifiers: 0,
                    lines: 1,
                },
            )]);
        };
        let left = ClientMouseKind::Down(ClientMouseButton::Left);
        mouse(&mut b, y + 3, left);
        assert_eq!(b.transfers.selected, 2);
        mouse(&mut b, y + 3, ClientMouseKind::ScrollUp);
        assert_eq!(b.transfers.selected, 1);
        mouse(&mut b, 11, left);
        assert_eq!(
            b.take_transfer_action(),
            Some(TransferAction::Upload {
                local: "/tmp/a".into(),
                directory: "folder".into()
            })
        );
        assert_eq!(b.transfers.queue.len(), 3);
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
        b.button_hover(0, b.panel_size().expect("panel").rows - 1);
        assert_eq!(b.transfers.button_hover, Some("Confirm all"));
        assert!(b.hover_dirty && !b.dirty);
        b.input(vec![
            (INSTANCE.into(), Event::Paste("/tmp/中文".into())),
            (INSTANCE.into(), enter.clone()),
        ]);
        assert!(b.take_transfer_action().is_none());
        let review = b.transfers.review.as_ref().unwrap();
        assert_eq!(review.directory, None);
        assert_eq!(review.paths, ["/tmp/foo", "/tmp/中文"]);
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
