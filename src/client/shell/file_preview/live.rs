//! A refresh targets a particular open reader, never a title or a reused tab slot.
use super::*;
use crate::client::file_connection::edit::live::{Target, Update, PAUSED, UNAVAILABLE};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ViewId(u64);

impl Default for ViewId {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

impl Reader {
    fn live_source(&self) -> Option<(&str, Option<bool>, &str)> {
        if let Some((source, staged)) = &self.diff_source {
            return Some((source, Some(*staged), ""));
        }
        let base = self.doc.baseline()?;
        Some((&base.source, None, &base.version))
    }

    fn live_matches(&self, target: &Target) -> bool {
        self.live_id.0 == target.id
            && self.live_source() == Some((&target.origin, target.staged, &target.version))
            && !self.doc.saving()
    }

    fn clear_refresh_notice(&mut self) -> bool {
        if matches!(self.doc.message.as_str(), PAUSED | UNAVAILABLE) {
            self.doc.message.clear();
            return true;
        }
        false
    }

    fn apply_live_update(&mut self, update: Update, palette: &Palette) -> bool {
        let anchor = self.starts.get(self.top).copied().unwrap_or(0);
        let message = match update {
            Update::Message(message) => message,
            Update::Patch(text) => {
                if text == self.doc.current.text {
                    return self.clear_refresh_notice();
                }
                let mut next = Self::patch(text, palette, anchor);
                next.embedded = self.embedded;
                next.panel_focused = self.panel_focused;
                next.panel_split = self.panel_split;
                next.diff_source = self.diff_source.take();
                *self = next;
                return true;
            }
            Update::Document(bytes, version) => {
                let Some(base) = self.doc.baseline() else {
                    return false;
                };
                if base.version == version {
                    return self.clear_refresh_notice();
                }
                if self.doc.dirty {
                    "File changed on disk · draft kept · reopen to compare"
                } else {
                    let baseline = Baseline {
                        version,
                        source: base.source.clone(),
                        byte_len: bytes.len() as u64,
                    };
                    match Document::complete(bytes, baseline, None) {
                        Ok(mut next) => {
                            next.recovery_scope = self.doc.recovery_scope;
                            next.editing = self.doc.editing;
                            next.current.cursor = interaction::clamp_char(
                                &next.current.text,
                                self.doc.current.cursor,
                            );
                            next.current.anchor = interaction::clamp_char(
                                &next.current.text,
                                self.doc.current.anchor,
                            );
                            self.doc = next;
                            self.link_placement_top = None;
                            self.click = None;
                            self.changed_at(anchor);
                            self.anchor(interaction::clamp_char(&self.doc.current.text, anchor));
                            return true;
                        }
                        Err(reason) => reason,
                    }
                }
            }
        };
        if self.doc.message == message
            || (self.doc.dirty
                && !self.doc.message.is_empty()
                && matches!(message, PAUSED | UNAVAILABLE))
        {
            return false;
        }
        self.doc.message = message.into();
        true
    }
}

impl FilePreview {
    pub(in crate::client::shell) fn matches_drop(
        &self,
        shell: &ClientShellState,
        local: bool,
        root: &str,
        title: &DocumentTitle,
    ) -> bool {
        if let Some(origin) = &self.origin {
            let Some(snapshot) = shell.remote_dock_snapshot() else {
                return false;
            };
            let matching_source = title.origin.as_ref() == Some(origin)
                && shell.files_generation() == Some(origin.generation)
                && snapshot.boot_id == origin.boot
                && snapshot.focused_workspace_id.as_ref() == Some(&origin.workspace)
                && snapshot.focused_pane_id.as_ref() == Some(&origin.pane)
                && origin.local == local
                && origin.root == root
                && origin.path == title.key;
            return matching_source
                && !self.standalone
                && match &self.body {
                    Body::Text(reader) => reader.diff.is_none(),
                    Body::Image(_) | Body::Animation(_) => true,
                    Body::Message(_) => false,
                };
        }
        if title.origin.is_some() {
            return false;
        }
        let Body::Text(reader) = &self.body else {
            return false;
        };
        if reader.diff.is_some() || reader.path != title.key {
            return false;
        }
        match reader.live_source() {
            Some((origin, None, _)) => crate::client::file_connection::edit::live::matches_drop(
                origin, shell, local, root, &title.key,
            ),
            None => !self.standalone && self.title == title.display,
            _ => false,
        }
    }

    pub(in crate::client::shell) fn same_document(&self, other: &Self) -> bool {
        if self.origin != other.origin {
            return false;
        }
        let key = |preview: &Self| match &preview.body {
            Body::Text(reader) => reader
                .live_source()
                .map(|(origin, group, _)| (origin.to_owned(), group)),
            _ => None,
        };
        match (key(self), key(other)) {
            (Some((a, group)), Some((b, other_group))) => {
                group == other_group
                    && crate::client::file_connection::edit::live::same_origin(&a, &b)
            }
            (None, None) => self.title == other.title && self.file_path() == other.file_path(),
            _ => false,
        }
    }

    pub(in crate::client::shell) fn refresh_from(&mut self, newer: Self) {
        if self.dirty() || !self.same_document(&newer) {
            return;
        }
        if let (Body::Text(old), Body::Text(new)) = (&self.body, &newer.body) {
            if old.live_source() == new.live_source()
                && old.doc.current.text == new.doc.current.text
                && new.target_column.is_none()
            {
                return;
            }
        }
        *self = newer;
    }

    fn live_target(&self) -> Option<Target> {
        let Body::Text(reader) = &self.body else {
            return None;
        };
        let (origin, staged, version) = reader.live_source()?;
        (!reader.doc.saving()).then(|| Target {
            id: reader.live_id.0,
            origin: origin.into(),
            staged,
            version: version.into(),
        })
    }

    fn refresh_reader(&mut self, target: &Target, update: Update, palette: &Palette) -> bool {
        let Body::Text(reader) = &mut self.body else {
            return false;
        };
        if reader.drag.is_some() || !reader.live_matches(target) {
            return false;
        }
        if reader.apply_live_update(update, palette) {
            self.cached = None;
            return true;
        }
        false
    }
}

impl ClientShellState {
    pub(in crate::client) fn live_editor_targets(&self) -> Vec<Target> {
        if let Some(preview) = &self.file_preview {
            return preview.live_target().into_iter().collect();
        }
        self.visible_editor_ids()
            .into_iter()
            .filter_map(|id| {
                self.panel_files_preview_by_id(&self.active_endpoint_id, id)?
                    .live_target()
            })
            .collect()
    }

    pub(in crate::client) fn refresh_editor(&mut self, target: &Target, update: Update) -> bool {
        if let Some(preview) = &mut self.file_preview {
            return preview.refresh_reader(target, update, &self.config.palette);
        }
        let endpoint = self.active_endpoint_id.clone();
        let palette = self.config.palette.clone();
        for id in self.visible_editor_ids() {
            if let Some(preview) = self.panel_files_preview_by_id_mut(&endpoint, id) {
                if matches!(&preview.body, Body::Text(r) if r.live_matches(target)) {
                    return preview.refresh_reader(target, update, &palette);
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(bytes: &[u8], version: &str) -> FilePreview {
        FilePreview::complete(
            "test".into(),
            bytes.to_vec(),
            Baseline {
                source: "source".into(),
                version: version.into(),
                byte_len: bytes.len() as u64,
            },
            None,
        )
        .unwrap()
    }

    #[test]
    fn editor_live_refresh_preserves_dirty_draft_and_ignores_reused_tab() {
        let palette = Palette::catppuccin();
        let mut view = file(b"original", "1");
        let first = view.live_target().unwrap();
        assert!(view.refresh_reader(&first, Update::Message(PAUSED), &palette));
        assert!(view.refresh_reader(
            &first,
            Update::Document(b"original".to_vec(), "1".into()),
            &palette,
        ));
        assert!(view.reader_mut().unwrap().doc.message.is_empty());
        let reader = view.reader_mut().unwrap();
        reader.doc.editing = true;
        assert!(reader.doc.replace(0..8, "draft", false));
        assert!(view.refresh_reader(
            &first,
            Update::Document(b"external".to_vec(), "2".into()),
            &palette
        ));
        assert_eq!(view.file_text(), Some("draft"));
        let reader = view.reader_mut().unwrap();
        assert!(reader.doc.message.contains("draft kept"));
        assert_eq!(reader.doc.baseline().unwrap().version, "1");
        assert!(reader.doc.history(false));
        assert!(view.refresh_reader(
            &first,
            Update::Document("文件".as_bytes().to_vec(), "2".into()),
            &palette
        ));
        assert_eq!(view.file_text(), Some("文件"));
        assert!(!view.refresh_reader(&first, Update::Document(vec![], "1".into()), &palette));
        let mut reopened = file(b"reopened", "1");
        assert!(!reopened.refresh_reader(&first, Update::Document(vec![], "3".into()), &palette));
        assert_eq!(reopened.file_text(), Some("reopened"));
    }

    #[test]
    fn editor_live_diff_groups_are_distinct_and_disappearing_change_clears_hunks() {
        let palette = Palette::catppuccin();
        let make = |staged| {
            let mut reader = Reader::patch("@@ -1 +1 @@\n-a\n+b".into(), &palette, 0);
            reader.diff_source = Some(("source".into(), staged));
            FilePreview {
                standalone: false,
                title: "test".into(),
                origin: None,
                body: Body::Text(Box::new(reader)),
                cached: None,
            }
        };
        let mut view = make(false);
        assert!(!view.same_document(&make(true)));
        assert!(!view.same_document(&file(b"test", "1")));
        let target = view.live_target().unwrap();
        assert!(view.refresh_reader(
            &target,
            Update::Patch("Change no longer present".into()),
            &palette
        ));
        assert!(view.reader_mut().unwrap().diff.as_ref().unwrap().is_empty());
        assert_eq!(view.live_target().unwrap().staged, Some(false));
    }

    #[test]
    fn editor_drop_image_identity_includes_root_pane_and_generation() {
        let mut shell = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
        shell.set_endpoint_snapshot_for_generation(
            &ClientEndpointId::Local,
            7,
            Box::new(crate::client::shell::tests::snapshot()),
        );
        let origin = BrowserOrigin {
            generation: 7,
            boot: "boot-1".into(),
            workspace: "ws_1".into(),
            pane: "pane_1".into(),
            local: false,
            root: "/repo".into(),
            path: "picture.png".into(),
        };
        let view = |source: BrowserOrigin| FilePreview {
            standalone: false,
            title: format!("{}/{}", source.root, source.path),
            origin: Some(source),
            body: Body::Image(PreviewImage::new(1, 1, vec![0, 0, 0, 255])),
            cached: None,
        };
        let title = |source: BrowserOrigin| DocumentTitle {
            key: source.path.clone(),
            display: format!("{}/{}", source.root, source.path),
            read_only_reason: None,
            origin: Some(source),
        };
        let original = view(origin.clone());
        assert!(original.matches_drop(&shell, false, "/repo", &title(origin.clone())));
        for changed in [
            BrowserOrigin {
                root: "/other".into(),
                ..origin.clone()
            },
            BrowserOrigin {
                pane: "pane_2".into(),
                ..origin.clone()
            },
            BrowserOrigin {
                generation: 8,
                ..origin.clone()
            },
        ] {
            assert!(!original.matches_drop(&shell, false, "/repo", &title(changed.clone())));
            assert!(!original.same_document(&view(changed)));
        }
        assert!(!original.matches_drop(&shell, true, "/repo", &title(origin)));
    }
}
