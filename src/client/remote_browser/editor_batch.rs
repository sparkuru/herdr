//! Serialize explicit opens on the existing, versioned Files request lane.
//! A replacement or source change cancels the remaining intent.
use super::*;
use std::collections::VecDeque;

pub(super) struct Batch {
    root: String,
    files: VecDeque<Item>,
    current: Option<String>,
    skipped: Vec<String>,
    marked: bool,
    decode_poll: Option<std::time::Instant>,
}

impl RemoteBrowser {
    pub(super) fn queue_editor_files(&mut self, item: Item) {
        let marked = self.download_marks.get(&item.path) == Some(&item.dir);
        let items = if marked {
            self.marked_items()
        } else {
            vec![item]
        };
        let mut batch = Batch {
            root: self.root.clone(),
            files: VecDeque::new(),
            current: None,
            skipped: Vec::new(),
            marked,
            decode_poll: None,
        };
        for item in items {
            if item.dir || !crate::remote_files::valid(&item.path) {
                batch.skipped.push(clean(&item.path));
            } else {
                batch.files.push_back(item);
            }
        }
        if batch.files.is_empty() {
            self.path_notice("Select files to open");
            return;
        }
        self.editor_batch = Some(batch);
    }

    pub(in crate::client) fn editor_batch_due(&self, now: std::time::Instant) -> bool {
        self.editor_batch
            .as_ref()
            .is_some_and(|b| b.decode_poll.is_none_or(|time| time <= now))
            && !self.reading
    }

    pub(super) fn drive_editor_batch(
        &mut self,
        shell: &mut ClientShellState,
        outcome: &mut ClientShellInput,
    ) {
        let Some(mut batch) = self.editor_batch.take() else {
            return;
        };
        if !self.read
            || self.mode != Mode::Files
            || self.root != batch.root
            || !self.visible()
            || !shell.dock_is_focused()
        {
            shell.clear_panel_file_pending();
            shell.clear_editor_drop();
            self.panel_open = false;
            self.panel_prepared = false;
            return;
        }
        if batch.current.is_none() {
            if !shell.accept_file_drop() {
                self.path_notice("Editor target unavailable");
                return;
            }
        } else {
            batch.decode_poll = shell
                .editor_image_loading()
                .then(|| std::time::Instant::now() + std::time::Duration::from_millis(100));
            if batch.decode_poll.is_some()
                || self.reading
                || self.preview.is_some()
                || self.remote_image.is_some()
                || self.local_image.is_some()
            {
                self.editor_batch = Some(batch);
                return;
            }
            if shell.panel_file_pending() {
                shell.clear_panel_file_pending();
                if let Some(path) = batch.current.take() {
                    batch.skipped.push(clean(&path));
                }
            }
            self.panel_prepared = false;
            self.panel_open = false;
        }

        while let Some(item) = batch.files.pop_front() {
            let Some(index) = self
                .rows
                .iter()
                .position(|r| matches!(r, Row::File(i) if *i == item))
            else {
                batch.skipped.push(clean(&item.path));
                continue;
            };
            self.selected = index;
            if shell.activate_dropped_file(
                self.local,
                &self.root,
                &self.document_title(item.path.clone()),
            ) {
                outcome.repaint = true;
                self.dirty = true;
                continue;
            }
            self.open_selected_in_panel();
            if self.panel_open {
                batch.current = Some(item.path);
                self.editor_batch = Some(batch);
                return;
            }
            batch.skipped.push(clean(&item.path));
        }
        shell.clear_editor_drop();
        if !batch.skipped.is_empty() {
            self.path_notice(&format!("Skipped: {}", batch.skipped.join(", ")));
        } else if batch.marked {
            self.clear_selection();
        }
    }
}
