//! One local copy at a time. Only a fresh LocalContext reply can release a
//! confirmed review. Neither a path paste nor a queued key is authorization.
use super::{Job, Report, Review, Scope, Sources};
use crate::client::remote_browser::{transfer::wrapped, transfer::Buttons, *};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Capture(Job<Arc<Sources>>),
    Prepare(Job<Review>),
    Review(Review),
    Check(Review, Option<u64>),
    Approved(Review),
    Running(Job<Report>, usize, u64),
    Result(Vec<String>),
}

#[derive(Default)]
pub(in crate::client::remote_browser) struct Panel {
    scope: Option<Scope>,
    clipboard: Option<Arc<Sources>>,
    phase: Phase,
    next: Option<Instant>,
    offset: usize,
    limit: usize,
    hover: Option<&'static str>,
    pub(super) ready: bool,
    parked: Option<Report>,
}

const REVIEW: Buttons = Buttons(&[("Cancel", Key::Esc), ("Copy", Key::Enter)]);
const CANCEL: Buttons = Buttons(&[("Cancel", Key::Esc)]);
const CLOSE: Buttons = Buttons(&[("Close", Key::Esc)]);

impl Panel {
    pub(in crate::client::remote_browser) fn available(&self) -> bool {
        self.scope.is_some() && matches!(self.phase, Phase::Idle)
    }

    pub(in crate::client::remote_browser) fn can_paste(&self) -> bool {
        self.available() && self.clipboard.is_some()
    }

    pub(in crate::client::remote_browser) fn open(&self) -> bool {
        !matches!(self.phase, Phase::Idle)
    }

    fn set(&mut self, phase: Phase) {
        self.phase = phase;
        self.ready = false;
        self.offset = 0;
        self.hover = None;
        self.next = None;
    }

    fn buttons(&self) -> &'static Buttons {
        match self.phase {
            Phase::Review(_) if self.ready => &REVIEW,
            Phase::Result(_) => &CLOSE,
            _ => &CANCEL,
        }
    }

    pub(in crate::client::remote_browser) fn draw(
        &mut self,
        buffer: &mut Buffer,
        palette: &Palette,
        normal: Style,
    ) {
        let width = buffer.area.width;
        let bottom = buffer.area.height.saturating_sub(1);
        let accent = normal.fg(palette.accent).add_modifier(Modifier::BOLD);
        let mut start = 1;
        let mut lines = Vec::new();
        self.ready = false;
        match &self.phase {
            Phase::Idle => return,
            Phase::Capture(_) | Phase::Prepare(_) => line(buffer, 0, "Checking files…", accent),
            Phase::Check(..) | Phase::Approved(_) => line(buffer, 0, "Checking folder…", accent),
            Phase::Review(review) => {
                let title = format!("Copy {} · {} B", review.items().len(), review.total());
                line(buffer, 0, &title, accent);
                let target = format!("To {}", review.destination().display());
                let rows = wrapped(&target, width);
                if width < 12 || rows.len() + 2 >= usize::from(bottom) {
                    if bottom > 1 {
                        line(buffer, 1, "Resize to review", normal);
                    }
                } else {
                    for row in rows {
                        line(buffer, start, row, normal.fg(palette.yellow));
                        start += 1;
                    }
                    line(buffer, start, "From", accent);
                    start += 1;
                    for (path, _) in review.items() {
                        lines.extend(
                            wrapped(&path.to_string_lossy(), width)
                                .into_iter()
                                .map(String::from),
                        );
                    }
                    self.ready = true;
                }
            }
            Phase::Running(job, count, total) => {
                let (done, bytes) = job.progress();
                let pct = (u128::from(bytes) * 100 / u128::from((*total).max(1))).min(100);
                line(buffer, 0, &format!("Copy {pct}%"), accent);
                lines.push(format!("{done}/{count} files"));
                lines.push(format!("{bytes} B"));
            }
            Phase::Result(messages) => {
                line(buffer, 0, "Local copy", accent);
                for message in messages {
                    lines.extend(wrapped(message, width).into_iter().map(String::from));
                }
            }
        }
        let page = usize::from(bottom.saturating_sub(start));
        self.limit = lines.len().saturating_sub(page);
        self.offset = self.offset.min(self.limit);
        for (i, text) in lines.iter().skip(self.offset).take(page).enumerate() {
            line(buffer, start + i as u16, text, normal);
        }
        let end = self.buttons().draw(buffer, bottom, palette, self.hover);
        if self.limit > 0 && end + 2 <= width {
            buffer.set_string(end, bottom, "↑↓", normal);
        }
    }
}

impl RemoteBrowser {
    pub(in crate::client) fn copy_due(&self, now: Instant) -> bool {
        self.copy.next.is_some_and(|next| next <= now)
    }

    pub(in crate::client) fn copy_needs_context(&self) -> bool {
        matches!(self.copy.phase, Phase::Check(_, None))
    }

    pub(in crate::client) fn copy_request_failed(&mut self, id: u64) {
        if matches!(self.copy.phase, Phase::Check(_, Some(sent)) if sent == id) {
            self.copy.set(Phase::Idle);
            self.path_notice("Copy cancelled · folder unavailable");
        }
    }

    pub(in crate::client) fn copy_context_sent(&mut self, id: Option<u64>) {
        if let Phase::Check(_, slot) = &mut self.copy.phase {
            if id.is_some() {
                *slot = id;
            } else {
                self.copy.set(Phase::Idle);
                self.path_notice("Copy cancelled · folder unavailable");
            }
        }
    }

    pub(in crate::client) fn copy_context_reply(
        &mut self,
        id: u64,
        token: u64,
        root: &str,
        pinned: bool,
    ) {
        if !matches!(self.copy.phase, Phase::Check(_, Some(sent)) if sent == id) {
            return;
        }
        if self.copy.scope.as_ref().is_some_and(|s| {
            s.token == token && s.pinned == pinned && s.root == std::path::Path::new(root)
        }) {
            if let Phase::Check(review, _) = std::mem::take(&mut self.copy.phase) {
                self.copy.set(Phase::Approved(review));
            }
        } else {
            self.copy_request_failed(id);
        }
    }

    pub(in crate::client::remote_browser) fn copy_selected(&mut self) {
        let Some(scope) = self.copy.scope.clone().filter(|_| self.copy.available()) else {
            return;
        };
        let Some(Row::File(item)) = self.rows.get(self.selected) else {
            return;
        };
        let items = if self.download_marks.get(&item.path) == Some(&item.dir) {
            self.marked_items()
        } else {
            vec![item.clone()]
        };
        self.copy.clipboard = None;
        if items.iter().any(|item| item.dir) {
            self.path_notice("Copy regular files only");
            return;
        }
        let paths = items.into_iter().map(|item| item.path).collect();
        self.start_copy(Sources::copy(scope, paths).map(Phase::Capture));
    }

    pub(in crate::client::remote_browser) fn local_paste(&mut self, folder: bool) {
        let (Some(scope), Some(clipboard)) = (&self.copy.scope, &self.copy.clipboard) else {
            return;
        };
        let directory = match self.rows.get(self.selected) {
            Some(Row::File(item)) if folder && item.dir => item.path.clone(),
            _ if !folder => String::new(),
            _ => return,
        };
        self.start_copy(clipboard.paste(scope, directory).map(Phase::Prepare));
    }

    pub(in crate::client::remote_browser) fn local_drop(&mut self, text: &str) {
        let Some(scope) = self
            .copy
            .scope
            .clone()
            .filter(|_| self.local && self.mode == Mode::Files)
        else {
            return;
        };
        let mut paths = match transfer::dropped_paths_checked(text) {
            Ok(paths) => paths.unwrap_or_default(),
            Err(()) => return self.path_notice("Drop up to 16 files"),
        };
        // Preserve a literal, unquoted single path from a file manager.
        if paths.len() <= 1 && !text.starts_with(['\'', '"']) && !text.contains(r"\ ") {
            let plain = text.trim_end_matches(|c: char| c.is_ascii_whitespace());
            if plain.len() > 4096
                || plain.chars().any(char::is_control)
                || !std::path::Path::new(plain).is_absolute()
            {
                return;
            }
            paths = vec![plain.to_owned()];
        }
        if paths.is_empty() {
            return;
        }
        let paths = paths.into_iter().map(Into::into).collect();
        let directory = match self.rows.get(self.selected) {
            Some(Row::File(item)) if item.dir => item.path.clone(),
            _ => String::new(),
        };
        self.start_copy(Review::dropped(scope, paths, directory).map(Phase::Prepare));
    }

    fn start_copy(&mut self, phase: std::io::Result<Phase>) {
        self.cancel_tree_press();
        self.copy
            .set(phase.unwrap_or_else(|err| Phase::Result(vec![err.to_string()])));
        self.dirty = true;
    }

    pub(in crate::client::remote_browser) fn drive_copy(&mut self, shell: &ClientShellState) {
        if !self.local && self.copy.scope.is_none() && !self.copy.open() {
            return;
        }
        let scope = Scope::capture(self, shell, self.copy_token);
        self.poll_copy(scope, shell.dock_is_focused(), Instant::now());
    }

    pub(super) fn poll_copy(&mut self, scope: Option<Scope>, focused: bool, now: Instant) {
        let changed = self.copy.scope != scope;
        if changed {
            self.copy.scope = scope;
            self.copy.clipboard = None;
            self.menu = None;
            self.dirty = true;
        }
        if changed || !focused {
            match &self.copy.phase {
                Phase::Running(job, ..) => {
                    if changed {
                        job.cancel();
                    }
                }
                Phase::Result(_) if !changed => {}
                Phase::Idle => {}
                _ => {
                    self.copy.set(Phase::Idle);
                    self.dirty = true;
                }
            }
        }
        if let Some(report) = &self.copy.parked {
            if self.copy.scope.as_ref().is_some_and(|s| {
                s.generation == report.scope.generation
                    && s.boot == report.scope.boot
                    && s.workspace == report.scope.workspace
                    && s.pane == report.scope.pane
                    && s.root == report.scope.root
            }) && !self.copy.open()
            {
                if let Some(report) = self.copy.parked.take() {
                    self.finish_copy(report);
                }
            }
        }
        let result = match &self.copy.phase {
            Phase::Capture(job) => job.poll().map(|r| {
                r.map(|sources| {
                    self.copy.clipboard = Some(sources);
                    Phase::Idle
                })
            }),
            Phase::Prepare(job) => job.poll().map(|r| r.map(Phase::Review)),
            Phase::Approved(_) => {
                let Phase::Approved(review) = std::mem::take(&mut self.copy.phase) else {
                    return;
                };
                let Some(scope) = &self.copy.scope else {
                    return;
                };
                let count = review.items().len();
                let total = review.total();
                let directory = review.directory.clone();
                Some(
                    review
                        .confirm(scope, &directory)
                        .map(|job| Phase::Running(job, count, total)),
                )
            }
            Phase::Running(job, ..) => {
                if self.copy.next.is_none_or(|time| now >= time) {
                    self.copy.next = Some(now + Duration::from_millis(100));
                    self.dirty = true;
                }
                match job.poll() {
                    Some(Ok(report)) => {
                        self.copy.set(Phase::Idle);
                        self.dirty = true;
                        if self.copy.scope.as_ref() == Some(&report.scope) {
                            self.finish_copy(report);
                        } else {
                            self.copy.parked = Some(report);
                        }
                        return;
                    }
                    Some(Err(err)) => Some(Err(err)),
                    None => None,
                }
            }
            _ => None,
        };
        if let Some(result) = result {
            if matches!(result, Ok(Phase::Idle)) {
                self.path_notice("Copied · Paste in a folder");
            }
            self.start_copy(result);
            if matches!(self.copy.phase, Phase::Running(..)) {
                self.copy.next = Some(now + Duration::from_millis(100));
            }
        }
    }

    fn finish_copy(&mut self, report: Report) {
        let mut messages = vec![format!("{} copied", report.completed.len())];
        if let Some((name, error)) = report.stopped {
            messages.push(format!("{name} · {error}"));
        }
        if !report.completed.is_empty() {
            self.tabs[Mode::Git as usize] = None;
            self.check_tools = true;
            let paths = [report.directory];
            self.invalidate_directories(&paths, &paths);
            messages.extend(report.completed.into_iter().map(|name| format!("✓ {name}")));
        }
        self.copy.set(Phase::Result(messages));
        self.dirty = true;
    }

    pub(in crate::client::remote_browser) fn copy_input(&mut self, event: Event) {
        let Some(size) = self.size else { return };
        let key = match event {
            Event::Key {
                code,
                kind: ClientKeyKind::Press,
                ..
            } => code,
            Event::Mouse { kind, position, .. } => {
                let (ClientMousePosition::Cell { column, row }
                | ClientMousePosition::Pixels { column, row, .. }) = position;
                let hit = self
                    .copy
                    .buttons()
                    .hit(column, size.cols)
                    .filter(|_| row == size.rows.saturating_sub(1));
                match kind {
                    ClientMouseKind::Moved => {
                        let hover = hit.map(|(label, _)| label);
                        self.dirty |= self.copy.hover != hover;
                        self.copy.hover = hover;
                        return;
                    }
                    ClientMouseKind::Down(_) if row >= size.rows => Key::Esc,
                    ClientMouseKind::Down(ClientMouseButton::Left) => {
                        let Some((_, key)) = hit else { return };
                        key
                    }
                    ClientMouseKind::ScrollDown => Key::Down,
                    ClientMouseKind::ScrollUp => Key::Up,
                    _ => return,
                }
            }
            _ => return,
        };
        self.dirty = true;
        match key {
            Key::Esc => {
                if let Phase::Running(job, ..) = &self.copy.phase {
                    job.cancel();
                } else {
                    self.copy.set(Phase::Idle);
                }
            }
            Key::Enter if self.copy.ready => {
                if let Phase::Review(review) = std::mem::take(&mut self.copy.phase) {
                    self.copy.set(Phase::Check(review, None));
                }
            }
            Key::Enter if matches!(self.copy.phase, Phase::Result(_)) => self.copy.set(Phase::Idle),
            Key::Down | Key::PageDown => {
                self.copy.offset = (self.copy.offset + 1).min(self.copy.limit)
            }
            Key::Up | Key::PageUp => self.copy.offset = self.copy.offset.saturating_sub(1),
            _ => {}
        }
    }
}
