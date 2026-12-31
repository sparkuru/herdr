use super::*;
use ratatui::widgets::{Block, BorderType, Clear, Widget};

#[derive(PartialEq)]
pub(in crate::client::shell) struct FileDrop {
    point: (u16, u16),
    terminal: Option<String>,
    generation: Option<u64>,
    text: Option<TextTarget>,
    area: Rect,
}

#[derive(PartialEq)]
enum TextTarget {
    Editor(editor::EditorPathDrop),
    Note(notes::NotePathDrop),
}

fn center(area: Rect) -> Rect {
    let width = area.width.saturating_sub(2).min(28);
    let height = area.height.saturating_sub(2).min(5);
    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}

impl FileDrop {
    pub(super) fn terminal(&self) -> Option<&str> {
        self.terminal.as_deref()
    }

    pub(super) fn inserts_text(&self) -> bool {
        self.text.is_some()
    }

    pub(super) fn opens(&self) -> bool {
        if matches!(self.text, Some(TextTarget::Note(_))) {
            return false;
        }
        let cue = center(self.area);
        cue.width >= 8 && cue.height >= 3 && super::super::contains(cue, self.point)
    }
}

#[derive(PartialEq)]
pub(in crate::client::shell) struct Cue {
    area: Rect,
    active: bool,
    note: bool,
    beside: bool,
    count: usize,
    insert: bool,
}

impl Cue {
    pub(in crate::client::shell) fn draw(self, buf: &mut Buffer, palette: &Palette) -> Rect {
        let area = self.area.intersection(buf.area);
        let style = if self.active {
            Style::default()
                .bg(palette.accent)
                .fg(palette.accent_foreground())
        } else {
            Style::default()
                .bg(palette.active_row_bg)
                .fg(palette.accent)
        };
        Clear.render(area, buf);
        if self.note {
            buf.set_stringn(area.x, area.y, " Insert paths ", area.width as usize, style);
            return area;
        }
        Block::bordered()
            .border_type(BorderType::Rounded)
            .title(" Editor ")
            .style(style)
            .render(area, buf);
        let action = if self.beside {
            "Open beside"
        } else {
            "Open here"
        };
        let text = if self.count > 1 {
            format!("{} · {} files", action, self.count)
        } else {
            action.to_string()
        };
        let width = area.width.saturating_sub(2);
        let x = area.x + 1 + width.saturating_sub(text.width() as u16) / 2;
        buf.set_stringn(x, area.y + area.height / 2, text, width as usize, style);
        let label = if self.insert {
            "Outside: insert paths"
        } else {
            "Outside: cancel"
        };
        if !self.active && area.height >= 5 && width >= label.width() as u16 {
            buf.set_string(
                area.x + (area.width - label.width() as u16) / 2,
                area.bottom() - 2,
                label,
                style,
            );
        }
        area
    }
}

impl ClientShellState {
    // Private native dock marker, never serialized to a terminal.
    pub(crate) const FILES_EDITOR_DROP: ClientMousePosition = ClientMousePosition::Cell {
        column: u16::MAX,
        row: u16::MAX - 2,
    };

    pub(crate) const FILES_TEXT_DROP: ClientMousePosition = ClientMousePosition::Cell {
        column: u16::MAX,
        row: u16::MAX - 3,
    };

    pub(crate) fn set_file_drag_count(&mut self, count: usize) -> bool {
        if self.file_drag_count == count {
            return false;
        }
        // The browser may cancel a drag on Esc or a source change before a
        // mouse release arrives. Do not let that old capture consume the next
        // press or synthesize a drop after cancellation.
        if self.file_drag_count > 0
            && count == 0
            && self.dock_mouse_gesture.as_ref().is_some_and(|gesture| {
                gesture.native_tree
                    && matches!(
                        gesture.last_event.kind,
                        MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Moved
                    )
            })
        {
            self.dock_mouse_gesture = None;
            self.file_drop_target = None;
        }
        self.file_drag_count = count;
        true
    }

    pub(super) fn file_drop_at(&self, point: (u16, u16)) -> Option<FileDrop> {
        self.files_pane_target()?;
        let generation = self.active_snapshot_generation;
        if let Some(note) = self.note_path_drop(point) {
            return Some(FileDrop {
                point,
                terminal: None,
                generation,
                area: note.area(),
                text: Some(TextTarget::Note(note)),
            });
        }
        if let Some((area, group)) = self.editor_drop_region(point) {
            let mut target = FileDrop {
                point,
                terminal: None,
                area,
                generation,
                text: None,
            };
            if !target.opens() {
                target.text = self
                    .editor_path_drop(group, area, point)
                    .map(TextTarget::Editor);
            }
            return Some(target);
        }
        let hit = self
            .hits
            .panes
            .iter()
            .find(|hit| !hit.popup && super::super::contains(hit.inner_rect, point))?;
        Some(FileDrop {
            point,
            generation,
            text: None,
            terminal: Some(hit.pane_id.clone()),
            area: hit.inner_rect,
        })
    }

    pub(crate) fn discard_text_target(&mut self) {
        if self
            .file_drop_target
            .as_ref()
            .is_some_and(FileDrop::inserts_text)
        {
            self.file_drop_target = None;
        }
    }

    pub(crate) fn accept_text_drop(&mut self, text: &str) -> bool {
        let Some(target) = self.file_drop_target.take() else {
            return false;
        };
        if text.is_empty() || self.file_drop_at(target.point).as_ref() != Some(&target) {
            return false;
        }
        match target.text {
            Some(TextTarget::Editor(editor)) => self.insert_editor_paths(editor, text),
            Some(TextTarget::Note(note)) => self.insert_note_paths(note, text),
            None => false,
        }
    }

    pub(crate) fn accept_file_drop(&mut self) -> bool {
        let Some(target) = self.file_drop_target.take() else {
            return false;
        };
        if !target.opens() || self.file_drop_at(target.point).as_ref() != Some(&target) {
            return false;
        }
        self.target_editor_drop(target.point, target.terminal)
    }

    pub(in crate::client::shell) fn file_drop_cue(&self) -> Option<Cue> {
        let gesture = self.dock_mouse_gesture.as_ref()?;
        let mouse = gesture.last_event;
        if !gesture.native_tree
            || self.file_drag_count == 0
            || mouse.kind != MouseEventKind::Drag(MouseButton::Left)
            || !mouse.modifiers.is_empty()
            || self.outer_focused == Some(false)
            || gesture.rect != self.hits.dock_surface
            || !gesture.tree_target.as_ref().is_some_and(|(pane, area)| {
                self.files_pane_target() == Some((pane.as_str(), *area))
            })
        {
            return None;
        }
        let target = self.file_drop_at((mouse.column, mouse.row))?;
        if matches!(target.text, Some(TextTarget::Note(_))) {
            let width = target.area.width.min(14);
            return Some(Cue {
                area: Rect::new(target.area.right() - width, target.area.y, width, 1),
                active: true,
                note: true,
                beside: false,
                count: self.file_drag_count,
                insert: true,
            });
        }
        let area = center(target.area);
        (area.width >= 8 && area.height >= 3).then_some(Cue {
            area,
            active: target.opens(),
            note: false,
            beside: target.terminal.is_some(),
            count: self.file_drag_count,
            insert: target.inserts_text()
                || gesture
                    .tree_target
                    .as_ref()
                    .is_some_and(|(id, _)| Some(id) == target.terminal.as_ref()),
        })
    }
}
