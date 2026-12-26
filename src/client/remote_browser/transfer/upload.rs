use super::*;
use crate::client::file_connection::{Scan, Source};

#[derive(Default)]
pub(super) struct UploadReview {
    pub(super) requested: bool,
    scan: Option<Scan>,
    token: Option<u64>,
    root: String,
    pub(super) ready: Vec<Source>,
    pub(super) approved: Vec<Source>,
    pub(super) summary: Option<String>,
}

impl UploadReview {
    pub(super) fn clear_pending(&mut self) {
        if self.approved.is_empty() {
            *self = Self::default();
        }
    }

    pub(super) fn scanning(&self) -> bool {
        self.requested || self.scan.is_some()
    }
}

impl Transfers {
    pub(super) fn review_count(&self, review: &Review) -> usize {
        self.upload_review.ready.len().max(review.paths.len())
    }

    pub(super) fn confirm_or_scan(&mut self, review: Review) {
        let state = &mut self.upload_review;
        if state.ready.is_empty() {
            state.requested = state.scan.is_none();
            self.review = Some(review);
            return;
        }
        state.approved = std::mem::take(&mut state.ready);
        self.queue = state.approved.iter().map(|s| s.action.clone()).collect();
        self.batch_limit = Some(crate::protocol::files::UPLOAD_LIMIT);
        self.summary = Some([0; 3]);
        self.panel = true;
        self.staged.clear();
    }
}

impl RemoteBrowser {
    pub(in crate::client) fn refresh_uploaded_root(&mut self) {
        let t = &self.transfers;
        if let Some(first) = t.upload_review.approved.first() {
            let Some(TransferAction::Upload { directory, .. }) = &t.current else {
                return;
            };
            if !matches!(&first.action, TransferAction::Upload { directory: base, .. } if base == directory)
            {
                return;
            }
        }
        self.upload_saved();
    }

    pub(in crate::client) fn reviewed_upload(&self, index: usize) -> Option<&Source> {
        self.transfers.upload_review.approved.get(index)
    }

    pub(in crate::client) fn poll_upload_review(&mut self, enabled: bool, token: Option<u64>) {
        let visible = self.visible();
        let t = &mut self.transfers;
        let state = &mut t.upload_review;
        let changed = t.tree != enabled;
        t.tree = enabled;
        if t.owned {
            return;
        }
        if (changed
            && (t.review.as_ref().is_some_and(|r| r.directory.is_some())
                || t.prompt.as_ref().is_some_and(|p| p.upload)))
            || (state.token.is_some()
                && (!enabled || state.token != token || state.root != self.root))
        {
            t.dismiss();
            self.stop_batch();
            self.path_notice("Upload destination changed · review again");
            return;
        }
        if !state.scanning() {
            return;
        }
        let Some(review) = &t.review else {
            state.clear_pending();
            return;
        };
        let Some(directory) = &review.directory else {
            state.clear_pending();
            return;
        };
        let result = if !enabled || token.is_none() || self.root.is_empty() || !visible {
            Err(std::io::Error::other("Upload unavailable"))
        } else if std::mem::take(&mut state.requested) {
            state.root.clone_from(&self.root);
            state.token = token;
            match Scan::start(directory.clone(), review.paths.clone()) {
                Ok(scan) => {
                    state.scan = Some(scan);
                    self.dirty = true;
                    return;
                }
                Err(error) => Err(error),
            }
        } else if let Some(result) = state.scan.as_ref().and_then(Scan::poll) {
            result
        } else {
            return;
        };
        state.scan = None;
        t.footer_focus = None;
        t.button_hover = None;
        t.selected = 0;
        self.dirty = true;
        match result {
            Ok(entries) => {
                let bytes: u64 = entries.iter().map(|s| s.size).sum();
                state.summary = Some(format!("{} items · {bytes} B / 256 MiB", entries.len()));
                state.ready = entries;
                self.message = None;
            }
            Err(error) => {
                state.clear_pending();
                self.path_notice(&format!("Local source · {error}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_workspace_transfer_upload_tree_requires_fresh_review_and_token() {
        if !crate::platform::workspace_files::CAN_RECEIVE {
            return;
        }
        let root = std::env::temp_dir().join(format!("herdr-review-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let mut b = RemoteBrowser {
            files: true,
            root: "/remote".into(),
            size: Some(ClientSurfaceSize { cols: 48, rows: 16 }),
            ..Default::default()
        };
        b.set_transfer_support(false, true);
        b.poll_upload_review(true, Some(7));
        b.transfer_shortcut('U');
        b.transfers.insert(root.to_str().unwrap());
        b.transfer_key(Key::Enter, 0, None);
        assert!(b.take_transfer_action().is_none());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while b.transfers.upload_review.scanning() {
            b.poll_upload_review(true, Some(7));
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert_eq!(b.transfers.upload_review.ready.len(), 1);
        assert!(b.take_transfer_action().is_none());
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
        // Enter bundled with the scan result cannot accept an unseen manifest.
        b.transfer_panel_input(enter.clone());
        assert!(b.take_transfer_action().is_none());
        b.dirty = false;
        b.transfer_panel_input(enter);
        assert!(b.reviewed_upload(0).unwrap().directory);
        assert_eq!(b.queued_transfers().len(), 1);
        // Even a confirmed queue must not dispatch against a replacement token.
        b.poll_upload_review(true, Some(8));
        assert!(!b.transfers.reviewing());
        assert!(b.take_transfer_action().is_none());
        std::fs::remove_dir(root).unwrap();
    }
}
