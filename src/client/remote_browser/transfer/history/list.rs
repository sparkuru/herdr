//! The same visible task rectangles drive painting and pointer hit testing.
use super::*;
use format::Task;

impl Transfers {
    pub(super) fn task_count(&self) -> usize {
        usize::from(self.current.is_some()) + self.queue.len() + self.history.len()
    }

    fn task(&self, index: usize) -> Option<Task<'_>> {
        let mut index = index;
        if let Some(action) = &self.current {
            if index == 0 {
                return Some(Task::Active(
                    action,
                    self.progress,
                    self.status.as_deref() == Some("Cancelling…"),
                ));
            }
            index -= 1;
        }
        if let Some(action) = self.queue.get(index) {
            return Some(Task::Queued(action));
        }
        self.history
            .get(index - self.queue.len())
            .map(Task::Finished)
    }

    pub(super) fn visible_tasks(
        &self,
        size: ClientSurfaceSize,
        notice: bool,
        paths: bool,
    ) -> impl Iterator<Item = (usize, Rect)> + '_ {
        let first = 1;
        let end = self
            .footer_layout(size, paths)
            .content(size.cols, notice)
            .bottom();
        let capacity = end.saturating_sub(first);
        let count = self.task_count();
        let selected = self.selected.min(count.saturating_sub(1));
        let height = move |index: usize| match self.task(index) {
            Some(Task::Active(..)) => 4.min(capacity),
            Some(Task::Finished(entry)) if entry.failed() => 3.min(capacity),
            _ if size.cols < 30 && count > 1 && index != selected => 1,
            _ => 2.min(capacity),
        };
        let mut top = selected;
        let mut used = height(selected);
        while top > self.list_top && used + height(top - 1) <= capacity {
            top -= 1;
            used += height(top);
        }
        (top..count).scan(first, move |y, index| {
            let h = height(index);
            if *y + h > end {
                return None;
            }
            let rect = Rect::new(0, *y, size.cols, h);
            *y += h;
            Some((index, rect))
        })
    }
}
impl RemoteBrowser {
    pub(super) fn draw_list(&self, buffer: &mut Buffer, palette: &Palette, normal: Style) {
        let t = &self.transfers;
        let w = buffer.area.width;
        let h = buffer.area.height;
        let size = ClientSurfaceSize { cols: w, rows: h };
        let muted = normal.fg(palette.overlay1);
        let rule = if self.split.hovered {
            palette.accent
        } else {
            palette.overlay0
        };
        line(buffer, 0, &"─".repeat(w as usize), normal.fg(rule));
        if t.show_pending_downloads() {
            self.draw_pending_downloads(buffer, size, palette, normal);
            return;
        }
        let title = if w >= 24 && t.review.as_ref().is_some_and(|r| r.directory.is_some()) {
            " Transfers · Upload "
        } else if t.reviewing() {
            " Review "
        } else if t.details_open() {
            " Error "
        } else {
            " Transfers "
        };
        let active = t.current.is_some();
        let queued = t.queue.len();
        let summary = if let Some(review) = &t.review {
            let n = t.review_count(review);
            if w < 22 {
                n.to_string()
            } else if t.tree && review.directory.is_some() {
                format!("{n} items")
            } else if n == 1 {
                "1 file".into()
            } else {
                format!("{n} files")
            }
        } else {
            match (active, queued) {
                _ if self.refreshing() && self.divider().is_none() => "Refreshing…".into(),
                (true, n) if n > 0 && w >= 36 => format!("1 active · {n} queued"),
                (true, _) => "1 active".into(),
                (_, n) if n > 0 => format!("{n} queued"),
                _ => t.summary.map(download_summary).unwrap_or_default(),
            }
        };
        let compact = t.summary.filter(|_| {
            !active && queued == 0 && !t.reviewing() && !t.details_open() && !self.refreshing()
        });
        let sw = unicode_width::UnicodeWidthStr::width(summary.as_str()) as u16;
        let tx = if w >= 16 { 2 } else { 0 };
        buffer.set_string(
            tx,
            0,
            title,
            normal.fg(palette.accent).add_modifier(Modifier::BOLD),
        );
        if sw > 0 && w >= tx + title.width() as u16 + sw + 2 {
            let x = w
                - sw
                - if w >= tx + title.width() as u16 + sw + 6 {
                    3
                } else {
                    1
                };
            buffer.set_string(x - 1, 0, format!(" {summary} "), normal);
        } else if let Some([done, skipped, failed]) = compact {
            let abbreviated = format!("✓{done} –{skipped} ×{failed}");
            line(buffer, 0, &"─".repeat(w as usize), normal.fg(rule));
            buffer.set_stringn(0, 0, abbreviated, w as usize, normal);
        }
        let footer = t.footer_layout(size, self.paths);
        footer.draw(buffer, palette, normal, t);
        if let Some(review) = &t.review {
            let target = match review.directory.as_deref() {
                None if w < 26 => "Stage + insert".into(),
                None => "Pane · stage 1h + insert".into(),
                Some("") => "Workspace root".into(),
                Some(dir) => format!("{}/{}", self.root, dir),
            };
            line(
                buffer,
                1,
                &format!("→ {}", path_label(&target, w.saturating_sub(2))),
                normal,
            );
            if let Some(message) = &self.message {
                line(buffer, 2, message, normal.fg(palette.yellow));
            } else {
                line(
                    buffer,
                    2,
                    t.upload_review.summary.as_deref().unwrap_or("256 MiB max"),
                    muted,
                );
            }
            for (index, y) in review.visible(t.review_count(review), t.selected, h) {
                let style = if index == t.selected {
                    normal.bg(palette.active_row_bg)
                } else {
                    normal
                };
                buffer.set_style(Rect::new(0, y, w, 1), style);
                if let Some(source) = t.upload_review.ready.get(index) {
                    let label = if source.directory {
                        format!("{}/", source.path)
                    } else {
                        format!("{} · {} B", source.path, source.size)
                    };
                    line(buffer, y, &path_label(&label, w), style);
                } else {
                    line(buffer, y, &path_label(&review.paths[index], w), style);
                }
            }
            return;
        }
        if t.details_open() {
            t.draw_details(buffer, footer.content(w, false), palette, normal);
            return;
        }
        let notice = self.message.as_deref().filter(|_| footer.rule >= 3);
        if t.task_count() == 0 {
            let center = |buf: &mut Buffer, y, text: &str| {
                let x = w.saturating_sub(text.len() as u16) / 2;
                buf.set_stringn(x, y, text, w as usize, muted);
            };
            let available = footer.content(w, notice.is_some()).height;
            if available > 0 {
                let drag = t.download && t.manifest;
                if drag {
                    center(
                        buffer,
                        1,
                        if w >= 27 {
                            "Drag from Files to download"
                        } else if w >= 16 {
                            "Drag to download"
                        } else {
                            "Drag files"
                        },
                    );
                } else if !t.upload || available >= 2 {
                    center(
                        buffer,
                        1,
                        if w >= 16 {
                            "No transfers yet"
                        } else {
                            "No transfers"
                        },
                    );
                }
                if t.upload && (available >= 2 || !drag) {
                    center(
                        buffer,
                        available.min(2),
                        if w >= 26 {
                            "Drop local files to upload"
                        } else if w >= 14 {
                            "Drop to upload"
                        } else {
                            "Drop files"
                        },
                    );
                }
            }
        } else {
            for (index, rect) in t.visible_tasks(size, notice.is_some(), self.paths) {
                if let Some(task) = t.task(index) {
                    format::draw_task(
                        buffer,
                        rect,
                        task,
                        palette,
                        normal,
                        t.selected == index,
                        &t.root_at_start,
                    );
                }
            }
        }
        if let Some(text) = notice {
            line(buffer, footer.rule - 1, text, normal.fg(palette.yellow));
        }
        if let Some(popup) = &t.popup {
            popup.draw(buffer, palette);
        }
    }
}
