//! Cell-based formatting for the visible rows of a transfer.
use super::*;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy)]
pub(super) enum Task<'a> {
    Active(&'a TransferAction, Option<Progress>, bool),
    Queued(&'a TransferAction),
    Finished(&'a Entry),
}

pub(in crate::client::remote_browser::transfer) fn middle(s: &str, width: usize) -> String {
    if s.width() <= width {
        return s.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut left = (width - 1) / 2;
    let mut right = width - 1 - left;
    let mut start = 0;
    for part in s.graphemes(true) {
        if part.width() > left {
            break;
        }
        left -= part.width();
        start += part.len();
    }
    let mut end = s.len();
    right += left;
    for part in s.graphemes(true).rev() {
        if part.width() > right {
            break;
        }
        right -= part.width();
        end -= part.len();
    }
    format!("{}…{}", &s[..start], &s[end..])
}

fn directory(path: &str) -> &str {
    match path.rfind('/') {
        Some(i) => &path[..=i],
        None => "Workspace root",
    }
}

impl Transfers {
    pub(super) fn history_index(&self) -> Option<usize> {
        self.selected
            .checked_sub(self.queue.len() + usize::from(self.current.is_some()))
    }

    fn failure(&self) -> Option<&Entry> {
        self.history
            .get(self.history_index()?)
            .filter(|entry| entry.failed())
    }

    pub(super) fn has_details(&self) -> bool {
        self.failure().is_some()
    }

    pub(super) fn details_open(&self) -> bool {
        self.details_offset.is_some() && self.has_details()
    }

    pub(super) fn toggle_details(&mut self) {
        self.details_offset = (self.has_details() && !self.details_open()).then_some(0);
        self.button_hover = None;
    }

    pub(super) fn scroll_details(&mut self, down: bool, area: Rect) {
        if let (Some(offset), Some(entry)) = (self.details_offset, self.failure()) {
            let last = wrapped(&entry.result, area.width)
                .len()
                .saturating_sub(area.height as usize);
            let start = offset.min(last);
            self.details_offset = Some(if down {
                (start + 1).min(last)
            } else {
                start.saturating_sub(1)
            });
        }
    }

    pub(super) fn draw_details(
        &self,
        buffer: &mut Buffer,
        area: Rect,
        palette: &Palette,
        normal: Style,
    ) {
        let Some(entry) = self.failure() else {
            return;
        };
        let rows = wrapped(&entry.result, area.width);
        let start = self
            .details_offset
            .unwrap_or_default()
            .min(rows.len().saturating_sub(area.height as usize));
        for (y, text) in (area.y..area.bottom()).zip(rows.into_iter().skip(start)) {
            buffer.set_stringn(
                area.x,
                y,
                text,
                usize::from(area.width),
                normal.fg(palette.yellow),
            );
        }
    }
}

pub(in crate::client::remote_browser) fn wrapped(text: &str, width: u16) -> Vec<&str> {
    let mut start = 0;
    let mut used = 0;
    let mut rows = Vec::new();
    for (index, g) in text.grapheme_indices(true) {
        if used + g.width() > usize::from(width) && index > start {
            rows.push(&text[start..index]);
            start = index;
            used = 0;
        }
        used += g.width();
    }
    rows.push(&text[start..]);
    rows
}

fn short_error(text: &str) -> &str {
    let (remote, reason) = text
        .strip_prefix("Remote · ")
        .map_or((false, text), |s| (true, s));
    if reason.starts_with("entity already exists") || reason.starts_with("File exists") {
        if remote {
            "File already exists on remote"
        } else {
            "Local file already exists"
        }
    } else if reason.starts_with("No such file or directory") {
        if remote {
            "Remote path not found"
        } else {
            "Local path not found"
        }
    } else if reason.starts_with("Permission denied") {
        if remote {
            "Remote permission denied"
        } else {
            "Local permission denied"
        }
    } else {
        text
    }
}

fn destination(action: &TransferAction, root: &str) -> String {
    let (_, target) = labels(action);
    match action {
        TransferAction::Upload { directory, .. } if !root.is_empty() => {
            let base = root.trim_end_matches('/');
            if directory.is_empty() {
                format!("{base}/")
            } else {
                format!("{base}/{directory}/")
            }
        }
        TransferAction::Download { .. } => directory(target).into(),
        TransferAction::BatchDownload { root, relative, .. } => {
            let path = std::path::Path::new(root).join(relative);
            directory(&path.to_string_lossy()).into()
        }
        _ => target.into(),
    }
}

fn route(action: &TransferAction, to: &str, width: usize) -> String {
    let from = directory(labels(action).0);
    if from.width() + to.width() + 3 <= width {
        format!("{from} → {to}")
    } else if width >= 30 {
        let available = width - 3;
        let dest = to
            .width()
            .min(available - 8)
            .max(available.saturating_sub(from.width()));
        format!("{} → {}", middle(from, available - dest), middle(to, dest))
    } else {
        format!("→ {}", middle(to, width.saturating_sub(2)))
    }
}

fn units(bytes: f64) -> (f64, &'static str) {
    let mut value = bytes;
    for unit in ["B", "KB", "MB", "GB", "TB", "PB"] {
        if value < 1000.0 {
            return (value, unit);
        }
        value /= 1000.0;
    }
    (value, "EB")
}

fn amount(value: f64, unit: &str) -> String {
    if unit == "B" || value >= 100.0 || value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    }
}

pub(in crate::client::remote_browser::transfer) fn size(bytes: f64) -> String {
    let (value, unit) = units(bytes);
    format!("{} {unit}", amount(value, unit))
}

fn details(p: Progress, width: usize) -> String {
    let (total, unit) = units(p.total as f64);
    let done = total * (p.done as f64 / p.total.max(1) as f64);
    let counts = format!("{}/{} {unit}", amount(done, unit), amount(total, unit));
    if p.bytes_per_second <= 0.0 || p.done >= p.total {
        return counts;
    }
    let rate = format!("{}/s", size(p.bytes_per_second));
    let seconds = ((p.total - p.done) as f64 / p.bytes_per_second).ceil() as u64;
    let eta = if seconds >= 3600 {
        format!("{}h", seconds.div_ceil(3600))
    } else if seconds >= 60 {
        format!("{}m", seconds.div_ceil(60))
    } else {
        format!("{seconds}s")
    };
    let both = format!("{counts} · {rate}");
    let all = format!("{both} · {eta} left");
    if all.width() <= width {
        all
    } else if both.width() <= width {
        both
    } else {
        let compact = format!(
            "{}/{}{} · {}",
            amount(done, unit),
            amount(total, unit),
            unit,
            rate.replace(' ', "")
        );
        if compact.width() <= width {
            compact
        } else {
            counts
        }
    }
}

pub(super) fn draw_task(
    buffer: &mut Buffer,
    area: Rect,
    task: Task<'_>,
    palette: &Palette,
    normal: Style,
    selected: bool,
    root: &str,
) {
    if area.is_empty() {
        return;
    }
    let width = usize::from(area.width);
    let (action, icon, status) = match task {
        Task::Active(action, p, cancelling) => {
            let icon = if matches!(
                action,
                TransferAction::Download { .. } | TransferAction::BatchDownload { .. }
            ) {
                "↓"
            } else {
                "↑"
            };
            let status = if cancelling {
                "Cancelling".into()
            } else {
                p.map_or_else(|| "…".into(), |v| format!("{}%", v.percent()))
            };
            (action, icon, status)
        }
        Task::Queued(action) => (action, "○", "Queued".into()),
        Task::Finished(entry) => {
            let (icon, state) = if entry.saved {
                (
                    "✓",
                    if entry.staged.is_some() {
                        "Staged"
                    } else if width < 28 {
                        "Done"
                    } else {
                        "Complete"
                    },
                )
            } else if entry.result.starts_with("Skipped:") {
                ("–", "Skipped")
            } else if entry.result == "Cancelled" {
                ("–", "Cancelled")
            } else if entry.result.contains("Result unknown") {
                ("?", "Unknown")
            } else {
                ("×", "Failed")
            };
            let status = if entry.attempts > 1 {
                format!("{state} ×{}", entry.attempts)
            } else {
                state.into()
            };
            (&entry.action, icon, status)
        }
    };
    let style = if selected {
        normal.bg(palette.active_row_bg)
    } else {
        normal
    };
    buffer.set_style(area, style);
    let muted = style.fg(palette.overlay1);
    let (source, target) = labels(action);
    let displayed = match task {
        Task::Finished(entry)
            if entry.saved
                && matches!(
                    action,
                    TransferAction::Download { .. } | TransferAction::BatchDownload { .. }
                ) =>
        {
            target
        }
        _ => source,
    };
    let name = clean(displayed.rsplit('/').next().unwrap_or(displayed));
    let x = area.x;
    let y = area.y;
    let end = area.right().saturating_sub(status.width() as u16);
    let name_width = usize::from(end.saturating_sub(x + 3));
    buffer.set_string(x, y, icon, style.fg(palette.accent));
    buffer.set_string(
        x + 2,
        y,
        middle(&name, name_width),
        style.add_modifier(Modifier::BOLD),
    );
    buffer.set_string(end, y, status, style);
    if area.height < 2 {
        return;
    }
    let inner = width.saturating_sub(2);
    let root = if let Task::Finished(entry) = task {
        &entry.root
    } else {
        root
    };
    let dest = destination(action, root);
    let description = match task {
        Task::Finished(entry) if entry.saved => {
            let suffix = entry
                .size
                .map(|n| format!(" · {}", size(n as f64)))
                .unwrap_or_default();
            if suffix.width() + 8 <= inner {
                format!("{}{suffix}", middle(&dest, inner - suffix.width()))
            } else {
                middle(&dest, inner)
            }
        }
        Task::Finished(entry) if area.height == 2 && entry.failed() => {
            middle(short_error(&entry.result), inner)
        }
        Task::Finished(_) => middle(&dest, inner),
        _ => route(action, &dest, inner),
    };
    buffer.set_stringn(x + 2, y + 1, clean(&description), inner, muted);
    match task {
        Task::Active(_, progress, _) if area.height >= 3 => {
            let filled = progress
                .map_or(0, |p| {
                    (u128::from(p.done) * inner as u128 / u128::from(p.total.max(1))) as usize
                })
                .min(inner);
            buffer.set_string(x + 2, y + 2, "█".repeat(filled), style.fg(palette.accent));
            if filled < inner {
                buffer.set_string(
                    x + 2 + filled as u16,
                    y + 2,
                    "░".repeat(inner - filled),
                    muted,
                );
            }
            if area.height >= 4 {
                let text = progress.map_or_else(|| "Preparing…".into(), |p| details(p, inner));
                buffer.set_stringn(x + 2, y + 3, text, inner, style);
            }
        }
        Task::Finished(entry) if area.height >= 3 && entry.failed() => {
            buffer.set_stringn(
                x + 2,
                y + 2,
                short_error(&entry.result),
                inner,
                style.fg(palette.yellow),
            );
        }
        _ => {}
    }
}

fn labels(action: &TransferAction) -> (&str, &str) {
    match action {
        TransferAction::Download { remote, local } => (remote, local),
        TransferAction::BatchDownload {
            remote, relative, ..
        } => (remote, relative),
        TransferAction::Upload { directory, local } => (
            local,
            if directory.is_empty() {
                "Workspace root"
            } else {
                directory
            },
        ),
        TransferAction::Stage { local } => (local, "Pane staging"),
        TransferAction::Cancel => ("", ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transfer_failures_group_only_identical_targets_and_keep_the_full_reason() {
        let mut b = RemoteBrowser {
            root: "/srv/项目".into(),
            ..Default::default()
        };
        let action = TransferAction::Upload {
            directory: "cache".into(),
            local: "/tmp/source".into(),
        };
        let reason = "Remote · entity already exists";
        let fail = |b: &mut RemoteBrowser, reason: &str| {
            b.begin_transfer(action.clone());
            b.end_transfer(reason.into(), false, true, None);
        };
        fail(&mut b, reason);
        fail(&mut b, reason);
        assert_eq!(b.transfers.history.len(), 1);
        assert_eq!(b.transfers.history[0].attempts, 2);
        assert_eq!(short_error(reason), "File already exists on remote");
        b.root = "/srv/other".into();
        fail(&mut b, reason);
        fail(&mut b, "Remote · Permission denied");
        assert_eq!(b.transfers.history.len(), 3);
        b.transfers.selected = 2;
        b.transfers.list_top = 1;
        b.transfers.toggle_details();
        fail(&mut b, "Remote · No such file or directory");
        let t = &mut b.transfers;
        assert_eq!((t.selected, t.list_top), (3, 2));
        let entry = t.failure().expect("selected failure");
        assert_eq!(destination(&entry.action, &entry.root), "/srv/项目/cache/");
        let area = Rect::new(0, 0, 18, 1);
        let mut buf = Buffer::empty(area);
        t.scroll_details(true, area);
        t.draw_details(&mut buf, area, &Palette::catppuccin(), Style::default());
        let text = buf.content.iter().map(|c| c.symbol()).collect::<String>();
        assert!(text.trim_end().ends_with("exists"));
        assert_eq!(wrapped(reason, 18).concat(), reason);
    }

    #[test]
    fn transfer_completed_download_shows_saved_name_without_live_stats() {
        let entry = Entry {
            root: String::new(),
            attempts: 1,
            action: TransferAction::Download {
                remote: "src/old".into(),
                local: "/tmp/新名.txt".into(),
            },
            result: "Download complete".into(),
            size: Some(12300),
            retry: false,
            saved: true,
            staged: None,
        };
        let area = Rect::new(0, 0, 32, 2);
        let mut buf = Buffer::empty(area);
        draw_task(
            &mut buf,
            area,
            Task::Finished(&entry),
            &Palette::catppuccin(),
            Style::default(),
            true,
            "",
        );
        let text = buf
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(text.contains(".txt") && text.contains("/tmp/ · 12.3 KB"));
        assert!(
            !text.contains("old") && !text.contains('%') && !text.contains("Download complete")
        );
    }
    #[test]
    fn transfer_cells_keep_status_and_graphemes_across_widths() {
        let palette = Palette::catppuccin();
        let action = TransferAction::Upload {
            directory: String::new(),
            local: "/tmp/tmp/很長的文件名-👩‍💻-项目.html".into(),
        };
        let p = Progress {
            done: 6_800_000,
            total: 10_000_000,
            bytes_per_second: 2_400_000.0,
        };
        for width in [18, 24, 30, 44, 62] {
            let mut buf = Buffer::empty(Rect::new(0, 0, width, 4));
            let area = buf.area;
            draw_task(
                &mut buf,
                area,
                Task::Active(&action, Some(p), false),
                &palette,
                Style::default(),
                true,
                "",
            );
            let row = |y: u16| (0..width).map(|x| buf[(x, y)].symbol()).collect::<String>();
            assert!(row(0).ends_with("68%"));
            assert!(row(1).contains("Workspace root"));
            assert!(row(2).contains('█') && row(2).contains('░'));
            assert!(row(3).contains("6.8/10"));
            if width >= 44 {
                assert!(row(3).contains("2.4 MB/s · 2s left"));
            }
        }
        assert_eq!(middle("中文👩‍💻文件.html", 8), "中….html");
    }
}
