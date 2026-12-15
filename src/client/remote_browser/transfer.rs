//! Client-owned transfer prompts. Never interpret endpoint names as local paths.
use super::*;
use std::collections::VecDeque;
mod history;
use history::{Entry, Review};

#[derive(Default)]
pub(super) struct Transfers {
    download: bool,
    upload: bool,
    prompt: Option<Prompt>,
    action: Option<TransferAction>,
    status: Option<String>,
    stage: bool,
    armed: bool,
    focus: bool,
    panel: bool,
    selected: usize,
    review: Option<Review>,
    current: Option<TransferAction>,
    queue: VecDeque<TransferAction>,
    history: VecDeque<Entry>,
    batch_limit: Option<u64>,
    staged: Vec<u64>,
    staged_action: Option<(bool, Vec<u64>)>,
}

struct Prompt {
    upload: bool,
    remote: String,
    local: TextEditor,
}

impl Transfers {
    pub(super) fn dismiss(&mut self) {
        self.prompt = None;
        self.panel = false;
        self.review = None;
        self.focus = false;
        self.action = None;
    }

    pub(super) fn editing(&self) -> bool {
        self.prompt.is_some()
    }

    pub(super) fn footer(&self) -> bool {
        self.download || self.upload || self.stage || self.status.is_some()
    }

    pub(super) fn insert(&mut self, text: &str) {
        if let Some(prompt) = &mut self.prompt {
            if text.len() + prompt.local.len() <= 4096 && !text.chars().any(char::is_control) {
                prompt.local.insert(text);
            }
        }
    }

    fn buttons(&self) -> Vec<(&'static str, char)> {
        if self.status.is_some() {
            return vec![("t", 't'), ("x Cancel", 'x')];
        }
        let mut items = Vec::new();
        if self.footer() {
            items.push(("t Tasks", 't'));
        }
        if self.download {
            items.push(("d Save", 'd'));
        }
        if self.upload {
            items.push(("u Send", 'u'));
            items.push(("U Root", 'U'));
        }
        items
    }
}

impl RemoteBrowser {
    pub(in crate::client) fn set_transfer_support(&mut self, download: bool, upload: bool) {
        let t = &mut self.transfers;
        if (t.download, t.upload) != (download, upload) {
            t.dismiss();
            t.download = download;
            t.upload = upload;
            self.dirty = true;
        }
    }

    pub(in crate::client) fn take_transfer_action(&mut self) -> Option<TransferAction> {
        self.transfers.action.take().or_else(|| {
            if self.transfers.current.is_none() {
                self.transfers.queue.pop_front()
            } else {
                None
            }
        })
    }

    pub(in crate::client) fn set_transfer_status(&mut self, status: Option<String>) {
        if self.transfers.status != status {
            self.transfers.status = status;
            self.dirty = true;
        }
    }

    pub(super) fn transfer_shortcut(&mut self, key: char) {
        if self.mode != Mode::Files || self.local {
            return;
        }
        if key == 't' && self.transfers.footer() {
            self.transfers.armed = false;
            self.transfers.panel = true;
            self.message = None;
            self.dirty = true;
            return;
        }
        if self.transfers.status.is_some() {
            if key == 'x' {
                self.transfers.queue.clear();
                self.transfers.staged.clear();
                self.transfers.action = Some(TransferAction::Cancel);
            }
            return;
        }
        let selected = self.rows.get(self.selected);
        let remote = match key {
            'd' if self.transfers.download => match selected {
                Some(Row::File(item)) if !item.dir => item.path.clone(),
                _ => return self.path_notice("Select a file to download"),
            },
            'u' if self.transfers.upload => match selected {
                Some(Row::File(item)) if item.dir => item.path.clone(),
                _ => return self.path_notice("Select a folder or U for root"),
            },
            'U' if self.transfers.upload => String::new(),
            _ => return,
        };
        if self.root.is_empty() || (!remote.is_empty() && !crate::remote_files::valid(&remote)) {
            return self.path_notice("Invalid transfer destination or source");
        }
        if self.size.is_none_or(|s| s.rows < 5 || s.cols < 14) {
            return self.path_notice("Resize workspace");
        }
        self.replace(None);
        self.transfers.prompt = Some(Prompt {
            upload: key != 'd',
            remote,
            local: TextEditor::default(),
        });
    }

    pub(super) fn transfer_key(&mut self, code: Key, modifiers: u8, text: Option<String>) {
        let Some(prompt) = self.transfers.prompt.as_mut() else {
            return;
        };
        self.dirty = true;
        match code {
            Key::Esc => {
                self.transfers.dismiss();
                self.message = None;
            }
            Key::Enter => {
                if self.size.is_none_or(|s| s.rows < 5 || s.cols < 14) {
                    self.message = Some("Resize workspace".into());
                    return;
                }
                let local = prompt.local.to_string();
                let path = std::path::Path::new(&local);
                if !path.is_absolute()
                    || path.file_name().is_none()
                    || local.ends_with(std::path::MAIN_SEPARATOR)
                {
                    self.message = Some("Enter an absolute file path".into());
                    return;
                }
                let remote = std::mem::take(&mut prompt.remote);
                self.transfers.action = Some(if prompt.upload {
                    TransferAction::Upload {
                        directory: remote,
                        local,
                    }
                } else {
                    TransferAction::Download { remote, local }
                });
                self.transfers.prompt = None;
                self.message = None;
            }
            Key::Char(c) => self
                .transfers
                .insert(text.as_deref().unwrap_or(&c.to_string())),
            Key::Backspace | Key::Delete | Key::Left | Key::Right | Key::Home | Key::End => {
                prompt.local.handle_key(&crate::input::TerminalKey::new(
                    code.to_crossterm(),
                    KeyModifiers::from_bits_truncate(modifiers),
                ));
            }
            _ => {}
        }
    }

    pub(super) fn draw_transfer_prompt(
        &self,
        buffer: &mut Buffer,
        palette: &Palette,
        normal: Style,
    ) {
        let Some(prompt) = &self.transfers.prompt else {
            return;
        };
        let accent = normal.fg(palette.accent).add_modifier(Modifier::BOLD);
        let w = buffer.area.width;
        let h = buffer.area.height;
        line(
            buffer,
            0,
            if prompt.upload {
                "Upload to"
            } else {
                "Download from"
            },
            accent,
        );
        let target = if prompt.remote.is_empty() {
            clean(&self.root)
        } else {
            format!(
                "{}/{}",
                clean(self.root.trim_end_matches(['/', '\\'])),
                clean(&prompt.remote)
            )
        };
        let target = TextEditor::new(&target, false);
        let (visible, _) = target.viewport(w);
        if visible.len() < target.len() {
            line(buffer, 1, &format!("…{visible}"), normal);
        } else {
            line(buffer, 1, visible, normal);
        }
        if h < 5 || w < 14 {
            line(buffer, h - 1, "Resize workspace", normal.fg(palette.yellow));
        } else {
            line(
                buffer,
                2,
                if prompt.upload {
                    "Local source"
                } else {
                    "Save locally as"
                },
                accent,
            );
            let (text, cursor) = prompt.local.viewport(w);
            line(buffer, 3, text, normal);
            buffer[(cursor, 3)]
                .set_style(normal.bg(palette.accent).fg(palette.accent_foreground()));
            line(
                buffer,
                h - 1,
                self.message
                    .as_deref()
                    .unwrap_or("Enter confirm · Esc cancel"),
                normal.fg(palette.yellow),
            );
        }
    }

    pub(super) fn transfer_bar(
        &self,
        width: u16,
        mut button: impl FnMut(u16, &'static str, char),
    ) -> u16 {
        let end = if self.paths && self.transfers.status.is_none() {
            width.saturating_sub(PATH_BUTTON.len() as u16)
        } else {
            width
        };
        let mut x = 0;
        for (label, key) in self.transfers.buttons() {
            let len = label.len() as u16;
            if x + len > end {
                break;
            }
            button(x, label, key);
            x += len + 1;
        }
        x
    }

    pub(super) fn draw_transfer_bar(&self, buffer: &mut Buffer, style: Style) {
        let y = buffer.area.height - 1;
        let width = buffer.area.width;
        let x = self.transfer_bar(width, |start, label, _| {
            buffer.set_string(start, y, label, style);
        });
        if let Some(status) = &self.transfers.status {
            if x < width {
                buffer.set_string(x, y, clean(status), style);
            }
        } else if self.paths {
            buffer.set_string(
                width.saturating_sub(PATH_BUTTON.len() as u16),
                y,
                PATH_BUTTON,
                style,
            );
        }
    }

    pub(super) fn transfer_bar_click(&mut self, x: u16, width: u16) {
        let mut action = None;
        self.transfer_bar(width, |start, label, key| {
            if (start..start + label.len() as u16).contains(&x) {
                action = Some(key);
            }
        });
        if let Some(key) = action {
            self.transfer_shortcut(key);
        } else if self.paths
            && self.transfers.status.is_none()
            && x >= width.saturating_sub(PATH_BUTTON.len() as u16)
        {
            self.show_paths();
        }
    }
}
