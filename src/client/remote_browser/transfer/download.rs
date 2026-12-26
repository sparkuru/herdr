//! Freeze the selection while the server enumerates it. Only explicit
//! confirmation may turn a validated manifest into local writes.
use super::*;
use crate::protocol::files::DownloadItem;
use history::format::{middle, size};
use std::path::Path;

pub(super) struct Plan {
    roots: Vec<Item>,
    from_pending: bool,
    strip: usize,
    items: Vec<DownloadItem>,
    rows: Vec<(String, u64)>,
    total: u64,
    offset: usize,
    error: Option<String>,
    rename: bool,
}

fn covers(root: &Item, path: &str) -> bool {
    root.path == path
        || (root.dir
            && path
                .strip_prefix(&root.path)
                .is_some_and(|s| s.starts_with('/')))
}

impl Plan {
    fn load(&mut self, items: Vec<DownloadItem>) -> Result<(), &'static str> {
        if items.is_empty() || items.len() > 4096 {
            return Err("Invalid download list");
        }
        let mut seen = std::collections::HashMap::new();
        let mut sizes = vec![0u64; self.roots.len()];
        for item in &items {
            let Some(i) = self.roots.iter().position(|r| covers(r, &item.path)) else {
                return Err("Unexpected download path");
            };
            if !crate::remote_files::valid(&item.path)
                || seen.insert(&item.path, item.dir).is_some()
                || (item.dir && item.size != 0)
            {
                return Err("Invalid download entry");
            }
            sizes[i] = sizes[i]
                .checked_add(item.size)
                .ok_or("Download too large")?;
        }
        if self.roots.iter().any(|r| seen.get(&r.path) != Some(&r.dir)) {
            return Err("Selection changed, try again");
        }
        self.total = sizes
            .iter()
            .try_fold(0u64, |n, v| n.checked_add(*v))
            .ok_or("Download too large")?;
        self.rows = self
            .roots
            .iter()
            .zip(sizes)
            .map(|(r, n)| (format!("{}{}", r.path, if r.dir { "/" } else { "" }), n))
            .collect();
        self.items = items;
        Ok(())
    }

    pub(super) fn single(&self) -> bool {
        self.roots.len() == 1 && !self.roots[0].dir
    }
    pub(super) fn label(&self) -> &'static str {
        if self.rename {
            "Save as"
        } else {
            "Save to"
        }
    }
    pub(super) fn height(&self) -> u16 {
        self.roots.len().min(10) as u16 + 5
    }
    pub(super) fn scroll(&mut self, down: bool, page: usize, amount: usize) {
        self.offset = if down {
            self.offset.saturating_add(amount)
        } else {
            self.offset.saturating_sub(amount)
        }
        .min(self.rows.len().saturating_sub(page));
    }

    pub(super) fn draw(
        &self,
        buffer: &mut Buffer,
        start: u16,
        end: u16,
        normal: Style,
        muted: Style,
    ) {
        let w = usize::from(buffer.area.width);
        if let Some(error) = &self.error {
            line(buffer, start, error, normal);
            return;
        }
        if self.items.is_empty() {
            line(buffer, start, "Checking sizes…", muted);
            return;
        }
        let count = usize::from(end.saturating_sub(start + 1));
        let offset = self.offset.min(self.rows.len().saturating_sub(count));
        for (i, (name, bytes)) in self.rows.iter().skip(offset).take(count).enumerate() {
            let amount = size(*bytes as f64);
            let x = w.saturating_sub(amount.width());
            let y = start + i as u16;
            line(buffer, y, &middle(name, x.saturating_sub(1)), normal);
            buffer.set_string(x as u16, y, amount, muted);
        }
        let range = if self.rows.len() > count {
            format!("{}–{}/{} ↕", offset + 1, offset + count, self.rows.len())
        } else if self.items.len() == 1 {
            "1 item".into()
        } else {
            format!("{} items", self.items.len())
        };
        line(
            buffer,
            end - 1,
            &format!("{} · {range}", size(self.total as f64)),
            muted,
        );
    }

    fn relative(&self, path: &str) -> String {
        path[self.strip..].to_owned()
    }
}

impl RemoteBrowser {
    pub(in crate::client) fn downloading_batch(&self) -> bool {
        let t = &self.transfers;
        matches!(
            t.current.as_ref().or(t.queue.front()),
            Some(TransferAction::BatchDownload { .. })
        )
    }

    pub(in crate::client) fn set_manifest_support(&mut self, enabled: bool) {
        if self.transfers.manifest != enabled {
            self.transfers.manifest = enabled;
            self.transfers.pending_downloads.clear();
            self.transfers.pending_index = 0;
            self.download_marks.clear();
            self.transfers.dismiss();
            self.dirty = true;
        }
    }

    pub(in crate::client::remote_browser) fn download_error(&mut self, message: &str) -> bool {
        if let Some(plan) = self
            .transfers
            .prompt
            .as_mut()
            .and_then(|p| p.plan.as_mut())
            .filter(|plan| plan.items.is_empty())
        {
            plan.error = Some(clean(message));
            self.dirty = true;
            return true;
        }
        false
    }

    pub(super) fn open_download(&mut self) {
        self.review_download(self.transfers.panel && !self.transfers.pending_downloads.is_empty());
    }

    pub(in crate::client::remote_browser) fn review_download(&mut self, from_pending: bool) {
        if self.root.is_empty()
            || self.transfers.owned
            || self.downloading_batch()
            || self.transfers.action.is_some()
        {
            return self.path_notice("Download unavailable");
        }
        if self.size.is_none_or(|s| s.rows < 6 || s.cols < 12) {
            return self.path_notice("Resize workspace");
        }
        let mut selected = if from_pending {
            self.transfers.pending_downloads.clone()
        } else {
            self.download_selection()
        };
        if selected.is_empty()
            || selected.len() > 128
            || selected
                .iter()
                .any(|r| !crate::remote_files::valid(&r.path))
        {
            return self.path_notice("Select 1–128 files or folders");
        }
        selected.sort_by(|a, b| a.path.cmp(&b.path));
        let mut roots = Vec::new();
        for item in selected {
            if !roots.iter().any(|r| covers(r, &item.path)) {
                roots.push(item)
            }
        }
        // Retain the hierarchy below the common parent so a/x and b/x
        // never silently merge into one destination.
        let strip = roots[0]
            .path
            .rmatch_indices('/')
            .find_map(|(i, _)| {
                let parent = &roots[0].path[..=i];
                roots
                    .iter()
                    .all(|r| r.path.starts_with(parent))
                    .then_some(i + 1)
            })
            .unwrap_or(0);
        let paths = roots.iter().map(|r| r.path.clone()).collect();
        self.replace(Some(Query::DownloadManifest { paths }));
        self.message = None;
        let cwd = std::env::current_dir()
            .ok()
            .and_then(|p| p.into_os_string().into_string().ok())
            .filter(|s| !s.chars().any(char::is_control))
            .unwrap_or_default();
        self.transfers.prompt = Some(Prompt {
            scan: false,
            upload: false,
            remote: String::new(),
            local: TextEditor::new(&cwd, true),
            error: None,
            original_top: self.top,
            dropped: false,
            plan: Some(Plan {
                roots,
                from_pending,
                strip,
                items: vec![],
                rows: vec![],
                total: 0,
                offset: 0,
                error: None,
                rename: false,
            }),
        });
    }

    pub(in crate::client::remote_browser) fn receive_download(
        &mut self,
        paths: &[String],
        result: Result<Data, String>,
    ) {
        let Some(plan) = self.transfers.prompt.as_mut().and_then(|p| p.plan.as_mut()) else {
            return;
        };
        if !plan.roots.iter().map(|r| &r.path).eq(paths) {
            return;
        }
        plan.error = match result {
            Ok(Data::DownloadManifest { items }) => plan.load(items).err().map(str::to_owned),
            Err(e) => Some(clean(&e)),
            _ => Some("Invalid download response".into()),
        };
        self.dirty = true;
    }

    pub(super) fn confirm_download(&mut self) {
        let t = &mut self.transfers;
        let Some(p) = &mut t.prompt else { return };
        let Some(plan) = &p.plan else { return };
        if plan.items.is_empty()
            || plan.error.is_some()
            || self.size.is_none_or(|s| s.rows < 6 || s.cols < 12)
        {
            return;
        }
        let path = Path::new(p.local.as_str());
        let (root, name) = if plan.rename {
            (path.parent(), path.file_name().and_then(|n| n.to_str()))
        } else {
            (Some(path), None)
        };
        let Some(root) = root
            .filter(|r| {
                r.is_absolute()
                    && !r
                        .components()
                        .any(|c| matches!(c, std::path::Component::ParentDir))
            })
            .and_then(Path::to_str)
        else {
            p.error = Some("Enter an absolute local path");
            return;
        };
        if plan.rename && name.is_none_or(|s| !crate::remote_files::valid(s)) {
            p.error = Some("Enter a file name");
            return;
        }
        t.reviewed_sizes = plan.items.iter().map(|item| item.size).collect();
        t.queue = plan
            .items
            .iter()
            .map(|item| TransferAction::BatchDownload {
                remote: item.path.clone(),
                root: root.to_owned(),
                relative: name
                    .map(str::to_owned)
                    .unwrap_or_else(|| plan.relative(&item.path)),
                dir: item.dir,
            })
            .collect();
        if plan.from_pending {
            t.pending_downloads.clear();
            t.pending_index = 0;
        }
        t.summary = Some([0; 3]);
        t.batch_limit = Some(u64::MAX);
        t.selected = 0;
        t.list_top = 0;
        t.prompt = None;
        t.panel = true;
        t.footer_focus = None;
        self.download_marks.clear();
        self.split.reset_focus();
    }
}

impl Prompt {
    pub(super) fn toggle_rename(&mut self) {
        let Some(plan) = self.plan.as_mut().filter(|p| p.single()) else {
            return;
        };
        let path = Path::new(self.local.as_str());
        let next = if plan.rename {
            path.parent().unwrap_or(path).to_owned()
        } else {
            path.join(plan.relative(&plan.roots[0].path))
        };
        self.local = TextEditor::new(&next.to_string_lossy(), false);
        self.error = None;
        plan.rename = !plan.rename;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn review(paths: &[(&str, bool)]) -> RemoteBrowser {
        let mut b = RemoteBrowser {
            root: "/remote".into(),
            size: Some(ClientSurfaceSize { cols: 40, rows: 12 }),
            files: true,
            ..Default::default()
        };
        b.set_transfer_support(true, true);
        b.set_manifest_support(true);
        for (path, dir) in paths {
            b.rows.push(Row::File(Item {
                path: path.to_string(),
                dir: *dir,
            }));
            b.download_marks.insert(path.to_string(), *dir);
        }
        b.transfer_shortcut('d');
        b
    }

    fn entry(path: &str, dir: bool, size: u64) -> DownloadItem {
        DownloadItem {
            path: path.into(),
            dir,
            size,
        }
    }

    #[test]
    fn remote_workspace_download_review_cancels_and_ignores_stale_results() {
        let mut b = review(&[("x", false)]);
        let query = b.next_query().unwrap();
        b.transfer_key(Key::Enter, 0, None);
        assert!(b.take_transfer_action().is_none());
        b.error("File request timed out".into());
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 12));
        b.draw_transfer_prompt(&mut buf, &Palette::catppuccin(), Style::default());
        assert!(buf
            .content
            .iter()
            .map(|c| c.symbol())
            .collect::<String>()
            .contains("timed out"));
        b.transfer_key(Key::Esc, 0, None);
        b.receive(
            query,
            Ok(Data::DownloadManifest {
                items: vec![entry("x", false, 42)],
            }),
        );
        assert!(!b.transfers.editing());
        assert!(b.take_transfer_action().is_none());
    }

    #[test]
    fn remote_workspace_download_review_sizes_and_preserves_distinct_roots() {
        let mut b = review(&[("src/a", true), ("src/a/x", false), ("src/b/x", false)]);
        let q = b.next_query().unwrap();
        assert_eq!(
            q,
            Query::DownloadManifest {
                paths: vec!["src/a".into(), "src/b/x".into()]
            }
        );
        b.receive(
            q,
            Ok(Data::DownloadManifest {
                items: vec![
                    entry("src/a", true, 0),
                    entry("src/a/x", false, 15),
                    entry("src/b/x", false, 10),
                ],
            }),
        );
        let p = b.transfers.prompt.as_ref().unwrap();
        assert_eq!(
            Path::new(p.local.as_str()),
            std::env::current_dir().unwrap()
        );
        let plan = p.plan.as_ref().unwrap();
        assert_eq!(plan.total, 25);
        assert_eq!(plan.rows[0], ("src/a/".into(), 15));
        b.transfer_key(Key::Enter, 0, None);
        assert!(b.approved_batch());
        let names: Vec<_> = b
            .transfers
            .queue
            .iter()
            .map(|a| match a {
                TransferAction::BatchDownload { relative, .. } => relative.as_str(),
                _ => panic!(),
            })
            .collect();
        assert_eq!(names, ["a", "a/x", "b/x"]);
    }

    #[test]
    fn remote_workspace_download_rejects_unselected_and_duplicate_paths() {
        for items in [
            vec![entry("x", true, 0), entry("y", false, 1)],
            vec![entry("x", true, 0), entry("x", false, 1)],
        ] {
            let mut b = review(&[("x", true)]);
            let q = b.next_query().unwrap();
            b.receive(q, Ok(Data::DownloadManifest { items }));
            b.transfer_key(Key::Enter, 0, None);
            assert!(b.transfers.editing());
            assert!(b.take_transfer_action().is_none());
        }
    }
}
