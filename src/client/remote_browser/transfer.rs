//! Client-owned transfer prompts. Never interpret endpoint names as local paths.
use super::*;
use std::collections::VecDeque;
mod download;
mod history;
pub(super) use history::{dropped_paths_checked, format::wrapped};
mod prompt;
mod upload;
use super::menu::Popup;
use history::{Entry, Review};
use upload::UploadReview;

// Static ASCII labels share one cell layout for painting and hit testing.
pub(super) struct Buttons(pub(super) &'static [(&'static str, Key)]);

impl Buttons {
    fn cells(&self, width: u16) -> impl Iterator<Item = (u16, &'static str, Key)> {
        self.0.iter().scan(0, move |left, (label, key)| {
            let x = *left;
            *left += label.len() as u16 + 2;
            (x + label.len() as u16 <= width).then(|| (x, *label, key.clone()))
        })
    }

    pub(super) fn hit(&self, column: u16, width: u16) -> Option<(&'static str, Key)> {
        self.cells(width).find_map(|(x, label, key)| {
            (x..x + label.len() as u16)
                .contains(&column)
                .then_some((label, key))
        })
    }

    pub(super) fn draw(
        &self,
        buffer: &mut Buffer,
        y: u16,
        palette: &Palette,
        hover: Option<&str>,
    ) -> u16 {
        let mut end = 0;
        for (x, label, _) in self.cells(buffer.area.width) {
            let style = if hover == Some(label) {
                Style::default().fg(palette.text).bg(palette.active_row_bg)
            } else {
                Style::default().fg(palette.accent).bg(palette.panel_bg)
            };
            buffer.set_string(x, y, label, style.add_modifier(Modifier::BOLD));
            end = x + label.len() as u16 + 1;
        }
        end
    }
}

#[derive(Clone, Copy)]
struct Progress {
    done: u64,
    total: u64,
    bytes_per_second: f64,
}

impl Progress {
    fn percent(self) -> u64 {
        (u128::from(self.done) * 100 / u128::from(self.total.max(1))).min(100) as u64
    }
}

#[derive(Default)]
pub(super) struct Transfers {
    pub(super) owned: bool,
    reviewed_sizes: Vec<u64>,
    pub(super) download: bool,
    pub(super) manifest: bool,
    pub(super) pending_downloads: Vec<Item>,
    pub(super) pending_index: usize,
    pub(super) summary: Option<[usize; 3]>,
    pub(super) upload: bool,
    tree: bool,
    upload_review: UploadReview,
    prompt: Option<Prompt>,
    pub(in crate::client::remote_browser) footer_focus: Option<&'static str>,
    root_at_start: String,
    details_offset: Option<usize>,
    action: Option<TransferAction>,
    pub(super) status: Option<String>,
    pub(super) stage: bool,
    armed: bool,
    focus: bool,
    pub(super) panel: bool,
    pub(super) button_hover: Option<&'static str>,
    popup: Option<Popup>,
    selected: usize,
    review: Option<Review>,
    progress: Option<Progress>,
    list_top: usize,
    pub(super) current: Option<TransferAction>,
    pub(super) queue: VecDeque<TransferAction>,
    history: VecDeque<Entry>,
    batch_limit: Option<u64>,
    staged: Vec<u64>,
    staged_action: Option<(bool, Vec<u64>)>,
}

struct Prompt {
    scan: bool,
    plan: Option<download::Plan>,
    upload: bool,
    remote: String,
    local: TextEditor,
    error: Option<&'static str>,
    original_top: usize,
    dropped: bool,
}

impl Transfers {
    pub(super) fn popup_open(&self) -> bool {
        self.popup.is_some()
    }

    pub(super) fn close_popup(&mut self) {
        self.popup = None;
    }

    pub(super) fn dismiss(&mut self) {
        self.close_popup();
        self.button_hover = None;
        self.prompt = None;
        self.footer_focus = None;
        self.details_offset = None;
        self.panel = false;
        self.review = None;
        self.upload_review.clear_pending();
        self.focus = false;
        if !matches!(self.action, Some(TransferAction::Cancel)) {
            self.action = None;
        }
    }

    pub(super) fn reviewing(&self) -> bool {
        self.review.is_some()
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
                self.footer_focus = None;
                prompt.error = None;
                prompt.dropped = false;
                prompt.local.insert(text);
            } else {
                prompt.error = Some("Invalid or oversized path");
            }
        }
    }
}

impl RemoteBrowser {
    pub(in crate::client) fn set_transfer_support(&mut self, download: bool, upload: bool) {
        let t = &mut self.transfers;
        if (t.download, t.upload) != (download, upload) {
            t.dismiss();
            if !download {
                t.pending_downloads.clear();
                t.pending_index = 0;
            }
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

    pub(in crate::client) fn transfer_progress(
        &mut self,
        done: u64,
        total: u64,
        bytes_per_second: f64,
    ) {
        let progress = Progress {
            done,
            total,
            bytes_per_second,
        };
        self.transfers.progress = Some(progress);
        let arrow = if matches!(
            self.transfers.current,
            Some(TransferAction::Download { .. } | TransferAction::BatchDownload { .. })
        ) {
            "↓"
        } else {
            "↑"
        };
        self.set_transfer_status(Some(format!(
            "{arrow} {}% {:.0} KiB/s {done}/{total}",
            progress.percent(),
            bytes_per_second / 1024.0
        )));
        self.dirty = true;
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
            self.transfers.close_popup();
            self.transfers.button_hover = None;
            self.split.reset_focus();
            self.transfers.panel = !self.transfers.panel;
            self.message = None;
            self.dirty = true;
            return;
        }
        if self.transfers.status.is_some() || self.transfers.owned {
            if key == 'x' {
                self.transfers.queue.clear();
                self.transfers.staged.clear();
                self.transfers.action = Some(TransferAction::Cancel);
            }
            return;
        }
        if key == 'd' && !self.transfers.download {
            return self.path_notice("Download unavailable on this client or server");
        }
        if key == 'd' && self.transfers.manifest {
            self.open_download();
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
                _ => return self.path_notice("Select a folder or choose Upload to root"),
            },
            'U' if self.transfers.upload => String::new(),
            _ => return,
        };
        if self.root.is_empty() || (!remote.is_empty() && !crate::remote_files::valid(&remote)) {
            return self.path_notice("Invalid transfer destination or source");
        }
        if self.size.is_none_or(|s| s.rows < 5 || s.cols < 12) {
            return self.path_notice("Resize workspace");
        }
        if self.reading {
            let panel = self.transfers.panel;
            self.replace(None);
            self.transfers.panel = panel;
        }
        self.menu = None;
        self.hover = None;
        self.message = None;
        self.transfers.footer_focus = None;
        self.dirty = true;
        self.transfers.button_hover = None;
        self.transfers.prompt = Some(Prompt {
            scan: self.transfers.tree && key != 'd',
            plan: None,
            upload: key != 'd',
            remote,
            local: TextEditor::default(),
            error: None,
            original_top: self.top,
            dropped: false,
        });
    }

    fn transfer_bar(&self, width: u16) -> Buttons {
        if !self.transfers.footer() {
            Buttons(&[])
        } else if self.transfers.status.is_some() {
            if width < 13 {
                Buttons(&[("List", Key::Char('t')), ("Cancel", Key::Char('x'))])
            } else {
                Buttons(&[("Tasks", Key::Char('t')), ("Cancel", Key::Char('x'))])
            }
        } else if width < 5 {
            Buttons(&[("List", Key::Char('t'))])
        } else if width < 9 {
            Buttons(&[("Tasks", Key::Char('t'))])
        } else {
            Buttons(&[("Transfers", Key::Char('t'))])
        }
    }

    fn transfer_bar_hit(&self, x: u16, width: u16) -> Option<(&'static str, Key)> {
        let buttons = self.transfer_bar(width);
        // The single launcher owns the row. Keep Cancel and progress separate.
        if let [(label, key)] = buttons.0 {
            return (x < width && label.len() <= usize::from(width)).then(|| (*label, key.clone()));
        }
        buttons.hit(x, width)
    }

    fn button_at(&self, x: u16, y: u16) -> Option<(&'static str, Key)> {
        if self.transfers.editing() {
            return self.prompt_button_at(x, y);
        }
        let size = self.panel_size()?;
        if x >= size.cols || y >= size.rows || self.menu.is_some() || self.transfers.popup_open() {
            return None;
        }
        let footer = y + 1 == size.rows;
        let buttons = if self.actions.open() {
            self.actions.footer_buttons(size, y)?
        } else if self.transfers.panel_open() {
            return self.panel_button_at(x, y, size);
        } else if footer && self.mode == Mode::Files && size.rows >= 4 && self.pin_prompt.is_none()
        {
            return self.transfer_bar_hit(x, size.cols);
        } else {
            return None;
        };
        buttons.hit(x, size.cols)
    }

    pub(super) fn button_hover(&mut self, x: u16, y: u16) {
        // Mouse feedback alone must not make a presented confirmation stale.
        let hover = self.button_at(x, y).map(|(label, _)| label);
        self.hover_dirty |= self.transfers.button_hover != hover;
        if hover.is_some() && self.transfers.footer_focus.take().is_some() {
            self.hover_dirty = true;
        }
        self.transfers.button_hover = hover;
    }

    pub(super) fn draw_transfer_bar(&self, buffer: &mut Buffer, palette: &Palette, normal: Style) {
        let y = buffer.area.height - 1;
        let width = buffer.area.width;
        let buttons = self.transfer_bar(width);
        if let [(label, _)] = buttons.0 {
            let Some(padding) = width.checked_sub(label.len() as u16) else {
                return;
            };
            let style = if self.transfers.button_hover == Some(*label) {
                normal
                    .bg(palette.active_row_bg)
                    .add_modifier(Modifier::BOLD)
            } else {
                normal.fg(palette.overlay1)
            };
            buffer.set_style(Rect::new(0, y, width, 1), style);
            buffer.set_string(padding.div_ceil(2), y, *label, style);
            return;
        }
        let x = buttons.draw(buffer, y, palette, self.transfers.button_hover);
        if let Some(status) = &self.transfers.status {
            if x < width {
                buffer.set_string(
                    x,
                    y,
                    clean(status),
                    normal.fg(palette.accent).add_modifier(Modifier::BOLD),
                );
            }
        }
    }

    pub(super) fn transfer_bar_click(&mut self, x: u16, width: u16) {
        if let Some((_, Key::Char(key))) = self.transfer_bar_hit(x, width) {
            self.transfer_shortcut(key);
        }
    }
}
