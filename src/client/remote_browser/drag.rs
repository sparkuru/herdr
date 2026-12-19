//! A press in Files remains a click until the pointer moves. The only
//! effect of a drop is to edit the local, unapproved download list.
use super::*;

pub(super) struct FileDrag {
    origin: (u16, u16),
    index: usize,
    source: Item,
    pointer: Option<(u16, u16)>,
    marked: bool,
}

impl RemoteBrowser {
    pub(super) fn file_gesture(&mut self, event: &Event) -> bool {
        let Event::Mouse { kind, position, .. } = event else {
            let cancel = self.file_drag.take().is_some();
            self.dirty |= cancel;
            return cancel && matches!(event, Event::Key { code: Key::Esc, .. });
        };
        let (ClientMousePosition::Cell { column: x, row: y }
        | ClientMousePosition::Pixels {
            column: x, row: y, ..
        }) = *position;
        match kind {
            ClientMouseKind::Down(button) => {
                self.dirty |= self.file_drag.take().is_some();
                if *button != ClientMouseButton::Left
                    || x == 0
                    || self.pin_prompt.is_some()
                    || self.actions.open()
                    || self.menu_open()
                    || self.download_drop_area().is_none()
                    || self.mark_at(x, y).is_some()
                {
                    return false;
                }
                let Some(size) = self.size else { return false };
                let body = self.body(size);
                if !body.contains(&y) || x >= size.cols {
                    return false;
                }
                let index = self.top + usize::from(y - body.start);
                let Some(Row::File(item)) = self.rows.get(index) else {
                    return false;
                };
                self.file_drag = Some(FileDrag {
                    origin: (x, y),
                    index,
                    source: item.clone(),
                    pointer: None,
                    marked: self.download_marks.get(&item.path) == Some(&item.dir),
                });
                self.split.focus_files();
                self.transfers.button_hover = None;
                self.hover = None;
                self.selected = index;
                self.dirty = true;
                true
            }
            ClientMouseKind::Drag(ClientMouseButton::Left) => {
                let Some(drag) = &mut self.file_drag else {
                    return false;
                };
                if drag.pointer.is_some() || drag.origin != (x, y) {
                    self.hover_dirty |= drag.pointer != Some((x, y));
                    drag.pointer = Some((x, y));
                }
                true
            }
            ClientMouseKind::Up(ClientMouseButton::Left) => {
                let Some(drag) = self.file_drag.take() else {
                    return false;
                };
                self.dirty = true;
                if !matches!(self.rows.get(drag.index),Some(Row::File(item)) if item==&drag.source)
                {
                    return true;
                }
                if drag.origin == (x, y) && drag.pointer.is_none() {
                    self.selected = drag.index;
                    self.activate();
                } else if self.in_download_target(x, y) {
                    let sources = if drag.marked {
                        self.download_selection()
                    } else {
                        vec![drag.source]
                    };
                    self.queue_drop(sources);
                }
                true
            }
            ClientMouseKind::Moved => self.file_drag.is_some(),
            _ => {
                self.dirty |= self.file_drag.take().is_some();
                false
            }
        }
    }

    fn in_download_target(&self, x: u16, y: u16) -> bool {
        self.download_drop_area()
            .is_some_and(|r| r.contains((x, y).into()))
    }

    fn queue_drop(&mut self, sources: Vec<Item>) {
        let mut pending = self.transfers.pending_downloads.clone();
        for source in sources {
            if !crate::remote_files::valid(&source.path) {
                return self.path_notice("Invalid download path");
            }
            if !pending.iter().any(|i| i.path == source.path) {
                if pending.len() >= 128 {
                    return self.path_notice("Select up to 128 items");
                }
                pending.push(source);
            }
        }
        self.transfers.pending_index = pending.len().saturating_sub(1);
        self.transfers.pending_downloads = pending;
        self.transfers.footer_focus = None;
        self.split.reset_focus();
        self.message = None;
    }

    pub(super) fn draw_file_drag(&self, buf: &mut Buffer, palette: &Palette, normal: Style) {
        let Some(drag) = &self.file_drag else { return };
        let Some((x, y)) = drag.pointer else { return };
        let Some(area) = self.download_drop_area() else {
            return;
        };
        let over = area.contains((x, y).into());
        let style = normal
            .bg(palette.accent)
            .fg(palette.accent_foreground())
            .add_modifier(Modifier::BOLD);
        if x >= buf.area.width || y >= buf.area.height {
            return;
        }
        let label = if drag.marked && self.download_marks.len() > 1 {
            format!("{} items", self.download_marks.len())
        } else {
            clean(drag.source.path.rsplit('/').next().unwrap_or_default())
        };
        let w = usize::from(buf.area.width);
        let label = format!(" ↓ {} ", path_tail(&label, w.saturating_sub(4)));
        if over {
            let highlight = normal.bg(palette.active_row_bg).fg(palette.accent);
            for row in area.y..area.bottom() {
                for col in area.x..area.right() {
                    buf[(col, row)].reset();
                    buf[(col, row)].set_style(highlight);
                }
            }
            let center = area.y + (area.height - 1) / 2;
            let hint = if w >= 16 {
                " Release to add "
            } else {
                " Add files "
            };
            buf.set_string((area.width - hint.width() as u16) / 2, center, hint, style);
            if area.height > 1 {
                buf.set_string(
                    area.width.saturating_sub(label.width() as u16) / 2,
                    center + 1,
                    label,
                    highlight,
                );
            }
            return;
        }
        let left = x.min(buf.area.width.saturating_sub(label.width() as u16));
        buf.set_stringn(left, y, label, w, style);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ClientMouseButton::Left;
    use ClientMouseKind::{Down, Drag, Up};

    fn mouse(kind: ClientMouseKind, column: u16, row: u16) -> (String, Event) {
        (
            INSTANCE.to_owned(),
            Event::Mouse {
                kind,
                position: ClientMousePosition::Cell { column, row },
                geometry: None,
                modifiers: 0,
                lines: 1,
            },
        )
    }

    fn browser() -> RemoteBrowser {
        let mut b = RemoteBrowser {
            root: "/src".into(),
            files: true,
            read: true,
            size: Some(ClientSurfaceSize { cols: 28, rows: 36 }),
            ..Default::default()
        };
        b.set_transfer_support(true, true);
        b.set_manifest_support(true);
        for name in ["first", "second", "tree"] {
            b.rows.push(Row::File(Item {
                path: name.into(),
                dir: name == "tree",
            }));
        }
        b.transfer_shortcut('t');
        b
    }

    #[test]
    fn remote_workspace_drag_queues_only_after_release_and_confirmation() {
        let mut b = browser();
        let divider = b.divider();
        let y = b.download_drop_area().unwrap().y;
        b.input(vec![mouse(Down(Left), 6, 2), mouse(Drag(Left), 6, y)]);
        assert!(b.transfers.pending_downloads.is_empty() && b.pending.is_none());
        let mut buf = Buffer::empty(Rect::new(0, 0, 28, 36));
        b.draw(&mut buf, &Palette::catppuccin(), Style::default());
        assert!(buf
            .content
            .iter()
            .map(|c| c.symbol())
            .collect::<String>()
            .contains("Release to add"));
        b.input(vec![mouse(Up(Left), 6, y)]);
        assert_eq!(b.divider(), divider);
        assert_eq!(b.transfers.pending_downloads.len(), 1);
        b.toggle_download_mark(0);
        b.toggle_download_mark(2);
        b.input(vec![
            mouse(Down(Left), 6, 4),
            mouse(Drag(Left), 6, y),
            mouse(Up(Left), 6, y),
        ]);
        assert_eq!(b.transfers.pending_downloads.len(), 2);
        assert!(b.pending.is_none() && b.take_transfer_action().is_none());
        b.transfer_shortcut('d');
        assert_eq!(
            b.next_query(),
            Some(Query::DownloadManifest {
                paths: vec!["first".into(), "tree".into()]
            })
        );
        assert!(b.take_transfer_action().is_none());
        b.transfer_key(Key::Esc, 0, None);
        assert_eq!(b.transfers.pending_downloads.len(), 2);
        b.set_root("/other".into());
        assert!(b.transfers.pending_downloads.is_empty());
    }

    #[test]
    fn remote_workspace_drag_never_targets_a_hidden_file_tree() {
        let mut b = browser();
        b.size = Some(ClientSurfaceSize { cols: 28, rows: 7 });
        assert!(b.divider().is_none() && b.download_drop_area().is_none());
        b.input(vec![mouse(Down(Left), 6, 2)]);
        assert!(b.file_drag.is_none());
    }

    #[test]
    fn remote_workspace_drag_cancel_does_not_activate_or_resize() {
        let mut b = browser();
        let divider = b.divider().unwrap();
        for target in [3, divider, 35, u16::MAX] {
            b.input(vec![
                mouse(Down(Left), 6, 2),
                mouse(Drag(Left), 6, divider + 2),
                mouse(Up(Left), 6, target),
            ]);
            assert!(b.transfers.pending_downloads.is_empty() && b.pending.is_none());
            assert_eq!(b.divider(), Some(divider));
        }
        b.input(vec![mouse(Down(Left), 6, 2), mouse(Up(Left), 6, 2)]);
        assert_eq!(
            b.next_query(),
            Some(Query::Read {
                path: "first".into()
            })
        );
    }
}
