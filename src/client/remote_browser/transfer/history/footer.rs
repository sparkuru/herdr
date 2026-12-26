//! Native transfer actions use the same cell rectangles for hover, click and focus.
use super::*;

pub(super) struct Footer {
    cells: Vec<(&'static str, Key, Rect)>,
    pub(super) rule: u16,
}

impl Transfers {
    pub(super) fn footer_layout(&self, size: ClientSurfaceSize, paths: bool) -> Footer {
        let mut cells = Vec::with_capacity(8);
        let (mut x, mut y) = (0, 0);
        let mut push = |label: &'static str, key| {
            let width = label.len() as u16;
            if x > 0 && x + width > size.cols {
                y += 1;
                x = 0;
            }
            cells.push((label, key, Rect::new(x, y, width, 1)));
            x += width + if size.cols < 14 { 1 } else { 2 };
        };
        if self.reviewing() {
            if self.upload_review.scanning() {
                push("Scanning", Key::Enter);
            } else if self.tree
                && self.review.as_ref().is_some_and(|r| r.directory.is_some())
                && self.upload_review.ready.is_empty()
            {
                push("Scan", Key::Enter);
            } else {
                push("Confirm all", Key::Enter);
            }
            push("Back", Key::Esc);
        } else if self.show_pending_downloads() {
            push("Download", Key::Char('d'));
            push("Remove", Key::Delete);
            push("Clear", Key::Enter);
            push("Back", Key::Esc);
        } else if self.details_open() {
            push("Back", Key::Esc);
        } else {
            if self.current.is_some() {
                push(
                    if self.queue.is_empty() || size.cols < 20 {
                        "Cancel"
                    } else {
                        "Cancel batch"
                    },
                    Key::Char('x'),
                );
            } else if self.queue.is_empty() && self.staged_action.is_none() {
                if self.has_details() {
                    push("Details", Key::Enter);
                }
                let actions = self.history_actions(paths);
                if size.cols >= 14 && actions.contains(&RETRY) {
                    push(RETRY, Key::Char('r'));
                }
                if size.cols >= 38 && actions.contains(&COPY) {
                    push("Copy", Key::Char('c'));
                }
                if size.cols >= 46 && actions.contains(&INSERT) {
                    push("Insert", Key::Char('i'));
                }
                if self.upload {
                    push("Upload", Key::Char('U'));
                }
                if self.download {
                    push("Download", Key::Char('d'));
                }
                if self.stage {
                    push("Stage", Key::Char('s'));
                }
            }
            push("Refresh", Key::Enter);
            if !self.history.is_empty() {
                push("Clear", Key::Enter);
            }
            push("Back", Key::Esc);
        }
        let first = size.rows.saturating_sub(y + 1);
        for (_, _, rect) in &mut cells {
            rect.y += first;
        }
        Footer {
            cells,
            rule: first.saturating_sub(1),
        }
    }
}

impl Footer {
    pub(super) fn content(&self, width: u16, notice: bool) -> Rect {
        Rect::new(
            0,
            1,
            width,
            self.rule
                .saturating_sub(1 + u16::from(notice && self.rule >= 3)),
        )
    }

    pub(super) fn draw(
        &self,
        buffer: &mut Buffer,
        palette: &Palette,
        normal: Style,
        t: &Transfers,
    ) {
        line(
            buffer,
            self.rule,
            &"─".repeat(buffer.area.width as usize),
            normal.fg(palette.overlay0),
        );
        for (label, _, rect) in &self.cells {
            let style = if t.button_hover.or(t.footer_focus) == Some(*label) {
                normal.bg(palette.active_row_bg).fg(palette.text)
            } else {
                normal.fg(palette.accent)
            };
            buffer.set_string(rect.x, rect.y, *label, style.add_modifier(Modifier::BOLD));
        }
    }

    pub(super) fn navigate(&self, t: &mut Transfers, key: Key) -> Option<Key> {
        let current = self
            .cells
            .iter()
            .position(|(label, _, _)| Some(*label) == t.footer_focus);
        let n = self.cells.len();
        let i = match key {
            Key::Tab | Key::Right => current.map_or(0, |i| (i + 1) % n),
            Key::BackTab | Key::Left => current.map_or(n - 1, |i| (i + n - 1) % n),
            Key::Enter if t.reviewing() && current.is_none() => return Some(key),
            Key::Enter => return current.map(|i| self.cells[i].1.clone()),
            _ => {
                t.footer_focus = None;
                return Some(key);
            }
        };
        t.button_hover = None;
        t.footer_focus = Some(self.cells[i].0);
        None
    }
}

impl RemoteBrowser {
    pub(in crate::client::remote_browser) fn panel_button_at(
        &self,
        x: u16,
        y: u16,
        size: ClientSurfaceSize,
    ) -> Option<(&'static str, Key)> {
        let t = &self.transfers;
        if size.rows < 6 || size.cols < 12 {
            return None;
        }
        if t.reviewing() && size.cols < 18 {
            return None;
        }
        t.footer_layout(size, self.paths)
            .cells
            .into_iter()
            .find(|(_, _, r)| y == r.y && (r.x..r.right()).contains(&x))
            .map(|(label, key, _)| (label, key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_footer_mouse_opens_inline_input_and_refresh_without_losing_history() {
        for cols in [12, 14, 18, 24, 30, 46, 65] {
            let mut b = RemoteBrowser {
                root: "/work".into(),
                files: true,
                size: Some(ClientSurfaceSize { cols, rows: 30 }),
                ..Default::default()
            };
            b.set_transfer_support(true, true);
            b.set_stage_support(true);
            b.insert_page(
                String::new(),
                0,
                vec![Item {
                    path: "tree".into(),
                    dir: false,
                }],
                false,
            );
            b.text("t");
            b.begin_transfer(TransferAction::Upload {
                local: "/tmp/test".into(),
                directory: String::new(),
            });
            b.end_transfer("Remote · entity already exists".into(), false, true, None);
            let paint = |b: &mut RemoteBrowser| {
                let mut buf = Buffer::empty(Rect::new(0, 0, cols, 30));
                b.dirty = false;
                b.draw(&mut buf, &Palette::catppuccin(), Style::default());
                buf
            };
            let click = |b: &mut RemoteBrowser, label: &str| {
                let buf = paint(b);
                let size = b.panel_size().unwrap();
                let footer = b.transfers.footer_layout(size, b.paths);
                let (_, _, rect) = footer
                    .cells
                    .iter()
                    .find(|(name, _, _)| *name == label)
                    .expect("action");
                let row = 30 - size.rows + rect.y;
                assert_eq!(buf[(rect.x, row)].symbol(), &label[..1]);
                let mouse = |kind| {
                    (
                        INSTANCE.into(),
                        Event::Mouse {
                            kind,
                            position: ClientMousePosition::Cell {
                                column: rect.right() - 1,
                                row,
                            },
                            geometry: None,
                            modifiers: 0,
                            lines: 1,
                        },
                    )
                };
                b.input(vec![mouse(ClientMouseKind::Moved)]);
                assert_eq!(b.transfers.button_hover, Some(label));
                b.input(vec![mouse(ClientMouseKind::Down(ClientMouseButton::Left))]);
            };
            click(&mut b, "Details");
            assert!(b.transfers.details_open());
            click(&mut b, "Back");
            click(&mut b, "Refresh");
            assert!(b.refreshing());
            let query = b.next_query().expect("list");
            b.receive(query, Err("failed".into()));
            assert_eq!(b.transfers.history.len(), 1);
            if cols >= 18 {
                click(&mut b, "Upload");
                b.input(vec![(INSTANCE.into(), Event::TextCommit("rsut".into()))]);
                let buf = paint(&mut b);
                let text = buf
                    .content
                    .iter()
                    .map(|cell| cell.symbol())
                    .collect::<String>();
                assert!(
                    text.contains("tree") && !text.contains("test") && text.contains("rsut"),
                    "{text}"
                );
                assert!(!b.refreshing() && !b.transfers.armed);
                b.transfer_key(Key::Esc, 0, None);
                assert!(b.transfers.panel && !b.transfers.editing());
                assert_eq!(b.transfers.history.len(), 1);
                click(&mut b, "Download");
                assert!(b.transfers.editing());
                let buf = paint(&mut b);
                let text = buf
                    .content
                    .iter()
                    .map(|cell| cell.symbol())
                    .collect::<String>();
                if cols >= 24 {
                    assert!(text.contains("Transfers · Download"));
                    assert_eq!(text.matches("Transfers").count(), 1);
                }
                assert!(!text.contains("test"));
                b.transfer_key(Key::Esc, 0, None);
                assert!(b.transfers.panel && !b.transfers.editing());
                assert_eq!(b.transfers.history.len(), 1);
            }
            let next = TransferAction::Upload {
                local: "/tmp/next".into(),
                directory: String::new(),
            };
            b.begin_transfer(next.clone());
            b.transfers.queue.push_back(next.clone());
            b.transfers.selected = 2;
            click(&mut b, "Clear");
            assert!(b.transfers.history.is_empty());
            assert_eq!(b.transfers.current.as_ref(), Some(&next));
            assert_eq!(b.transfers.queue.front(), Some(&next));
            assert_eq!(b.transfers.selected, 1);
            assert!(b.transfers.panel);
        }
    }
}
