//! Dragging remote entries stages a selection, never a transfer job.
use super::*;

impl Transfers {
    pub(super) fn show_pending_downloads(&self) -> bool {
        self.panel
            && !self.pending_downloads.is_empty()
            && !self.reviewing()
            && !self.editing()
            && self.current.is_none()
            && self.queue.is_empty()
            && self.staged_action.is_none()
    }

    pub(super) fn clear_pending_downloads(&mut self) {
        self.pending_downloads.clear();
        self.pending_index = 0;
        self.footer_focus = None;
        self.button_hover = None;
    }

    pub(super) fn pending_top(&self, height: u16) -> usize {
        let height = usize::from(height);
        self.pending_index
            .saturating_sub(height / 2)
            .min(self.pending_downloads.len().saturating_sub(height))
    }
}

impl RemoteBrowser {
    pub(in crate::client::remote_browser) fn download_drop_area(&self) -> Option<Rect> {
        let t = &self.transfers;
        let divider = self.draggable_divider()?;
        let size = self.panel_size()?;
        if !self.visible()
            || self.local
            || self.mode != Mode::Files
            || !t.panel
            || !t.download
            || !t.manifest
            || t.reviewing()
            || t.editing()
            || t.popup_open()
            || t.details_open()
            || t.current.is_some()
            || t.action.is_some()
            || !t.queue.is_empty()
            || t.staged_action.is_some()
            || size.cols < 12
            || size.rows < 6
        {
            return None;
        }
        let mut rect = t
            .footer_layout(size, self.paths)
            .content(size.cols, self.message.is_some());
        rect.y += divider;
        (rect.height > 0).then_some(rect)
    }

    pub(super) fn pending_download_key(&mut self, key: Key) {
        let t = &mut self.transfers;
        match key {
            Key::Char('d') => return self.transfer_shortcut('d'),
            Key::Esc | Key::Char('t') => t.dismiss(),
            Key::Delete => {
                if t.pending_index < t.pending_downloads.len() {
                    t.pending_downloads.remove(t.pending_index);
                }
                t.pending_index = t
                    .pending_index
                    .min(t.pending_downloads.len().saturating_sub(1));
            }
            Key::Up | Key::Char('k') => t.pending_index = t.pending_index.saturating_sub(1),
            Key::Down | Key::Char('j') => {
                t.pending_index = (t.pending_index + 1).min(t.pending_downloads.len() - 1)
            }
            _ => return,
        }
        t.button_hover = None;
        t.footer_focus = None;
        self.message = None;
    }

    pub(super) fn draw_pending_downloads(
        &self,
        buffer: &mut Buffer,
        size: ClientSurfaceSize,
        palette: &Palette,
        normal: Style,
    ) {
        let t = &self.transfers;
        let w = size.cols;
        let title = if w >= 28 {
            "Transfers · Download"
        } else {
            "Download"
        };
        let count = t.pending_downloads.len();
        line(
            buffer,
            0,
            &format!(" {title} · {count} "),
            normal.fg(palette.accent).add_modifier(Modifier::BOLD),
        );
        let footer = t.footer_layout(size, self.paths);
        footer.draw(buffer, palette, normal, t);
        let area = footer.content(w, self.message.is_some());
        let top = t.pending_top(area.height);
        for (row, item) in t
            .pending_downloads
            .iter()
            .skip(top)
            .take(usize::from(area.height))
            .enumerate()
        {
            let y = area.y + row as u16;
            let style = if top + row == t.pending_index {
                normal.bg(palette.active_row_bg)
            } else {
                normal
            };
            buffer.set_style(Rect::new(0, y, w, 1), style);
            let suffix = if item.dir { "/" } else { "" };
            let path = format::middle(
                &clean(&item.path),
                usize::from(w).saturating_sub(2 + suffix.len()),
            );
            line(buffer, y, &format!("↓ {path}{suffix}"), style);
        }
        if let Some(text) = self.message.as_deref().filter(|_| footer.rule >= 3) {
            line(buffer, footer.rule - 1, text, normal.fg(palette.yellow));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: Key) -> Event {
        Event::Key {
            code,
            modifiers: 0,
            kind: ClientKeyKind::Press,
            repeat_count: 1,
            shifted_codepoint: None,
            generated_text: None,
            tracks_release: false,
            physical_key_id: None,
            windows_record: None,
        }
    }

    fn panel() -> RemoteBrowser {
        let mut b = RemoteBrowser {
            files: true,
            root: "/repo".into(),
            size: Some(ClientSurfaceSize { cols: 40, rows: 30 }),
            ..Default::default()
        };
        b.set_transfer_support(true, true);
        b.transfers.manifest = true;
        b.transfers.panel = true;
        b.transfers.pending_downloads = (0..10)
            .map(|i| Item {
                path: format!("file-{i}"),
                dir: false,
            })
            .collect();
        b
    }

    #[test]
    fn remote_workspace_transfer_pending_downloads_require_explicit_review() {
        let mut b = panel();
        b.transfer_panel_input(key(Key::Esc));
        assert!(!b.transfers.panel && b.transfers.pending_downloads.len() == 10);
        b.transfer_shortcut('t');
        b.transfer_panel_input(key(Key::Enter));
        assert!(b.take_transfer_action().is_none() && !b.transfers.editing());
        for _ in 0..8 {
            b.transfer_panel_input(key(Key::Down));
        }
        assert_eq!(b.transfers.pending_index, 8);
        let area = b.download_drop_area().unwrap();
        assert_eq!(area.y, b.divider().unwrap() + 1);
        assert!(area.bottom() < b.size.unwrap().rows - 1);
        assert!(b.transfers.pending_top(area.height) > 0);
        b.transfer_panel_input(key(Key::Delete));
        assert_eq!(b.transfers.pending_downloads[8].path, "file-9");
        b.transfer_panel_input(key(Key::Char('d')));
        assert!(b.transfers.editing() && b.download_drop_area().is_none());
        assert!(b.take_transfer_action().is_none());
        let Some(Query::DownloadManifest { paths }) = b.next_query() else {
            panic!("expected manifest")
        };
        assert_eq!(paths.len(), 9);
        assert!(!paths.iter().any(|path| path == "file-8"));
    }

    #[test]
    fn remote_workspace_transfer_pending_downloads_isolate_history_and_upload_review() {
        let mut b = panel();
        b.begin_transfer(TransferAction::Upload {
            local: "/local".into(),
            directory: String::new(),
        });
        b.end_transfer("Upload complete".into(), true, false, None);
        b.transfer_panel_input(Event::Paste("/tmp/new".into()));
        assert!(b.transfers.reviewing() && !b.transfers.show_pending_downloads());
        assert!(b.download_drop_area().is_none());
        b.transfer_panel_input(key(Key::Esc));
        assert!(b.transfers.show_pending_downloads());
        b.transfers.footer_focus = Some("Clear");
        b.transfer_panel_input(key(Key::Enter));
        assert!(b.transfers.pending_downloads.is_empty());
        assert_eq!(b.transfers.history.len(), 1);
        assert!(b.transfers.panel);
    }
}
