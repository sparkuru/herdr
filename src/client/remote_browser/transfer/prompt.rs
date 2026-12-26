use super::*;
impl RemoteBrowser {
    pub(in crate::client::remote_browser) fn paste_transfer_path(&mut self, text: &str) {
        let t = &mut self.transfers;
        let Some(p) = &mut t.prompt else { return };
        // Only an untouched file drop can become the first item of a new batch.
        // Manual edits and download destinations remain literal editor input.
        if !p.upload || (!p.local.is_empty() && !p.dropped) {
            self.text(text);
            return;
        }
        self.dirty = true;
        let Ok(parsed) = history::dropped_paths_checked(text) else {
            p.error = Some("Drop up to 16 files");
            return;
        };
        let plain = text.trim_end_matches(|c: char| c.is_ascii_whitespace());
        let mut paths = parsed.unwrap_or_default();
        // Keep unquoted clipboard paths with spaces, apostrophes or backslashes literal.
        if paths.len() <= 1 && !text.starts_with(['\'', '"']) && !text.contains(r"\ ") {
            let path = std::path::Path::new(plain);
            if !path.is_absolute()
                || path.file_name().is_none()
                || plain.len() > 4096
                || plain.chars().any(char::is_control)
            {
                if p.dropped {
                    p.error = Some("Expected absolute paths");
                } else {
                    self.text(plain);
                }
                return;
            }
            paths = vec![plain.to_owned()];
        }
        if paths.is_empty() {
            if p.dropped {
                p.error = Some("Expected absolute paths");
            } else {
                self.text(plain);
            }
            return;
        }
        if p.dropped {
            if paths.len() >= history::MAX_BATCH {
                p.error = Some("Max 16 files");
                return;
            }
            paths.insert(0, p.local.to_string());
        } else if let [path] = paths.as_slice() {
            p.local.insert(path);
            p.dropped = true;
            p.error = None;
            t.footer_focus = None;
            return;
        }
        if t.current.is_some() || !t.queue.is_empty() || t.action.is_some() {
            p.error = Some("Transfer busy");
            return;
        }
        let directory = Some(std::mem::take(&mut p.remote));
        self.top = p.original_top;
        t.prompt = None;
        t.review = Some(Review { directory, paths });
        t.panel = true;
        t.focus = true;
        t.selected = 0;
        t.footer_focus = None;
        t.button_hover = None;
        t.details_offset = None;
        self.split.reset_focus();
        self.message = None;
    }

    pub(in crate::client::remote_browser) fn prompt_height(&self) -> u16 {
        let Some(prompt) = &self.transfers.prompt else {
            return 0;
        };
        self.size.map_or(0, |size| {
            let minimum = if prompt.plan.is_some() { 6 } else { 5 };
            let preferred = prompt.plan.as_ref().map_or(5, |plan| plan.height())
                + u16::from(prompt.error.is_some());
            if size.rows < minimum + 3 {
                size.rows
            } else {
                self.split_rows(size)
                    .min(8)
                    .max(preferred)
                    .min(size.rows - 3)
            }
        })
    }

    pub(in crate::client::remote_browser) fn transfer_key(
        &mut self,
        code: Key,
        modifiers: u8,
        text: Option<String>,
    ) {
        let h = self.size.map_or(0, |s| s.rows);
        let height = self.prompt_height();
        let page = usize::from(self.input_row(h, height).saturating_sub(h - height + 2)).max(1);
        let t = &mut self.transfers;
        let Some(p) = t.prompt.as_mut() else { return };
        self.dirty = true;
        let submit = p.buttons(self.size.map_or(0, |size| size.cols)).0[0].0;
        t.button_hover = None;
        let code = if code == Key::Enter && t.footer_focus == Some("Cancel") {
            Key::Esc
        } else {
            code
        };
        match code {
            Key::F(2) if p.plan.is_some() => p.toggle_rename(),
            Key::PageDown | Key::Down | Key::PageUp | Key::Up if p.plan.is_some() => {
                if let Some(plan) = &mut p.plan {
                    plan.scroll(
                        matches!(code, Key::Down | Key::PageDown),
                        page,
                        if matches!(code, Key::Down | Key::Up) {
                            1
                        } else {
                            page
                        },
                    );
                }
            }
            Key::Enter if p.plan.is_some() => self.confirm_download(),
            Key::Esc => {
                if p.plan.is_some() {
                    self.pending = None;
                    self.revision = self.revision.wrapping_add(1);
                }
                self.top = p.original_top;
                t.prompt = None;
                t.footer_focus = None;
                t.button_hover = None;
            }
            Key::Tab | Key::BackTab => {
                let reverse = code == Key::BackTab
                    || KeyModifiers::from_bits_truncate(modifiers).contains(KeyModifiers::SHIFT);
                t.footer_focus = match (t.footer_focus, reverse) {
                    (None, false) => Some(submit),
                    (None, true) => Some("Cancel"),
                    (Some("Cancel"), true) => Some(submit),
                    (Some("Cancel"), false) | (Some(_), true) => None,
                    (Some(_), false) => Some("Cancel"),
                };
            }
            Key::Left | Key::Right if t.footer_focus.is_some() => {
                t.footer_focus = Some(if t.footer_focus == Some("Cancel") {
                    submit
                } else {
                    "Cancel"
                });
            }
            Key::Enter => {
                if self.size.is_none_or(|s| s.rows < 5 || s.cols < 12) {
                    return;
                }
                let local = p.local.to_string();
                let path = std::path::Path::new(&local);
                if !path.is_absolute()
                    || path.file_name().is_none()
                    || (!p.scan && local.ends_with(std::path::MAIN_SEPARATOR))
                    || matches!(
                        local.rsplit(std::path::MAIN_SEPARATOR).next(),
                        Some("." | "..")
                    )
                {
                    p.error = Some("Enter an absolute file path");
                    t.footer_focus = None;
                    return;
                }
                let remote = std::mem::take(&mut p.remote);
                if p.scan {
                    self.top = p.original_top;
                    t.prompt = None;
                    t.panel = true;
                    t.review = Some(Review {
                        directory: Some(remote),
                        paths: vec![local],
                    });
                    t.upload_review.requested = true;
                    t.selected = 0;
                    t.footer_focus = None;
                    t.button_hover = None;
                    self.split.reset_focus();
                    self.message = None;
                    return;
                }
                t.action = Some(if p.upload {
                    TransferAction::Upload {
                        directory: remote,
                        local,
                    }
                } else {
                    TransferAction::Download { remote, local }
                });
                t.prompt = None;
                t.button_hover = None;
                t.footer_focus = None;
                t.panel = true;
                self.split.reset_focus();
                self.message = None;
            }
            Key::Char(c)
                if text.is_some()
                    || KeyModifiers::from_bits_truncate(modifiers)
                        .difference(KeyModifiers::SHIFT)
                        .is_empty() =>
            {
                t.insert(text.as_deref().unwrap_or(&c.to_string()))
            }
            Key::Backspace | Key::Delete | Key::Left | Key::Right | Key::Home | Key::End => {
                t.footer_focus = None;
                if p.local.handle_key(&crate::input::TerminalKey::new(
                    code.to_crossterm(),
                    KeyModifiers::from_bits_truncate(modifiers),
                )) == Some(true)
                {
                    if matches!(code, Key::Backspace | Key::Delete) {
                        p.dropped = false;
                    }
                    p.error = None;
                }
            }
            _ => {}
        }
    }

    pub(super) fn prompt_button_at(&self, x: u16, y: u16) -> Option<(&'static str, Key)> {
        let size = self.size?;
        if size.rows < 5 || size.cols < 12 || y != size.rows - 1 {
            return None;
        }
        self.transfers
            .prompt
            .as_ref()?
            .buttons(size.cols)
            .hit(x, size.cols)
    }

    pub(in crate::client::remote_browser) fn transfer_prompt_mouse(&mut self, event: Event) {
        if let Event::Mouse {
            kind: kind @ (ClientMouseKind::ScrollUp | ClientMouseKind::ScrollDown),
            ..
        } = &event
        {
            self.transfer_key(
                if *kind == ClientMouseKind::ScrollUp {
                    Key::Up
                } else {
                    Key::Down
                },
                0,
                None,
            );
            return;
        }
        let Event::Mouse {
            kind: ClientMouseKind::Down(ClientMouseButton::Left),
            position,
            ..
        } = event
        else {
            return;
        };
        let (ClientMousePosition::Cell { column, row }
        | ClientMousePosition::Pixels { column, row, .. }) = position;
        if let Some((_, key)) = self.button_at(column, row) {
            self.transfers.footer_focus = None;
            self.transfer_key(key, 0, None);
        } else if let Some(size) = self.size {
            let height = self.prompt_height();
            if height >= 5
                && size.cols >= 12
                && row == self.input_row(size.rows, height)
                && column < size.cols
            {
                let x = input_x(size.cols);
                if let Some(p) = &mut self.transfers.prompt {
                    p.local
                        .place_cursor(size.cols - x, column.saturating_sub(x));
                    self.transfers.footer_focus = None;
                    self.dirty = true;
                }
            }
        }
    }

    fn input_row(&self, h: u16, height: u16) -> u16 {
        match &self.transfers.prompt {
            Some(p) if p.plan.is_some() => {
                h.saturating_sub(3 + u16::from(p.error.is_some() && height >= 7))
            }
            Some(p) => h.saturating_sub(3 + u16::from(p.error.is_some() && height >= 6)),
            None => h,
        }
    }

    pub(in crate::client::remote_browser) fn draw_transfer_prompt(
        &self,
        buffer: &mut Buffer,
        palette: &Palette,
        normal: Style,
    ) {
        let Some(p) = &self.transfers.prompt else {
            return;
        };
        let w = buffer.area.width;
        let h = buffer.area.height;
        let height = self.prompt_height().min(h);
        if height == 0 {
            return;
        }
        let y = h - height;
        let muted = normal.fg(palette.overlay1);
        let accent = normal.fg(palette.accent).add_modifier(Modifier::BOLD);
        for row in y..h {
            for col in 0..w {
                let cell = &mut buffer[(col, row)];
                cell.reset();
                cell.set_style(normal);
            }
        }
        if height < 5 || w < 12 || (p.plan.is_some() && height < 6) {
            line(buffer, y, "Resize workspace", normal.fg(palette.yellow));
            return;
        }
        let rule = "─".repeat(usize::from(w));
        line(buffer, y, &rule, muted);
        let title = if w >= 24 {
            format!(" Transfers · {} ", p.submit())
        } else {
            format!(" {} ", p.submit())
        };
        buffer.set_string(2, y, title, accent);
        let input = self.input_row(h, height);
        if let Some(plan) = &p.plan {
            plan.draw(buffer, y + 1, input, normal, muted);
        } else {
            let target = if p.remote.is_empty() {
                clean(&self.root)
            } else {
                format!(
                    "{}/{}",
                    clean(self.root.trim_end_matches(['/', '\\'])),
                    clean(&p.remote)
                )
            };
            let label = match (w >= 28, p.upload) {
                (true, true) => "Destination  ",
                (true, false) => "Source       ",
                (false, true) => "To ",
                (false, false) => "From ",
            };
            let target_row = input - 1;
            line(buffer, target_row, label, muted);
            let x = label.len() as u16;
            let editor = TextEditor::new(&target, false);
            let (tail, _) = editor.viewport(w - x);
            if tail.len() < target.len() {
                buffer.set_string(x, target_row, format!("…{tail}"), normal);
            } else {
                buffer.set_string(x, target_row, tail, normal);
            }
        }
        let x = input_x(w);
        line(
            buffer,
            input,
            if let Some(plan) = &p.plan {
                if w < 28 {
                    "Local"
                } else {
                    plan.label()
                }
            } else if w >= 28 {
                "Local path   "
            } else {
                "Local "
            },
            muted,
        );
        buffer.set_string(x - 2, input, "›", accent);
        let (visible, cursor) = p.local.viewport(w - x);
        buffer.set_string(x, input, visible, normal);
        if self.transfers.footer_focus.is_none() {
            buffer[(x + cursor, input)]
                .set_style(normal.bg(palette.accent).fg(palette.accent_foreground()));
        }
        if let Some(err) = p.error {
            line(buffer, input + 1, err, normal.fg(palette.yellow));
        }
        if p.error.is_none() || input + 1 < h - 2 {
            line(buffer, h - 2, &rule, muted);
        }
        p.buttons(w).draw(
            buffer,
            h - 1,
            palette,
            self.transfers.button_hover.or(self.transfers.footer_focus),
        );
    }
}

fn input_x(w: u16) -> u16 {
    if w >= 28 {
        15
    } else {
        8
    }
}

impl Prompt {
    fn submit(&self) -> &'static str {
        if self.upload {
            "Upload"
        } else {
            "Download"
        }
    }
    fn buttons(&self, width: u16) -> Buttons {
        if self.scan {
            Buttons(&[("Scan", Key::Enter), ("Cancel", Key::Esc)])
        } else if self.upload && width < 14 {
            Buttons(&[("Send", Key::Enter), ("Cancel", Key::Esc)])
        } else if self.upload {
            Buttons(&[("Upload", Key::Enter), ("Cancel", Key::Esc)])
        } else if width >= 24 && self.plan.as_ref().is_some_and(|plan| plan.single()) {
            Buttons(&[
                ("Download", Key::Enter),
                ("Cancel", Key::Esc),
                ("Rename", Key::F(2)),
            ])
        } else if width >= 16 {
            Buttons(&[("Download", Key::Enter), ("Cancel", Key::Esc)])
        } else {
            Buttons(&[("Save", Key::Enter), ("Cancel", Key::Esc)])
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn transfer_prompt_repeated_drops_review_the_original_destination() {
        let mut b = RemoteBrowser {
            files: true,
            root: "/work".into(),
            size: Some(ClientSurfaceSize { cols: 32, rows: 20 }),
            ..Default::default()
        };
        b.set_transfer_support(false, true);
        b.transfer_shortcut('U');
        b.transfers.prompt.as_mut().unwrap().remote = "folder".into();
        let paste = |path: &str| (INSTANCE.into(), Event::Paste(path.into()));
        b.input(vec![paste("'/tmp/原 文件' "), paste(&"/tmp/b ".repeat(16))]);
        assert_eq!(
            b.transfers.prompt.as_ref().unwrap().local.to_string(),
            "/tmp/原 文件"
        );
        b.input(vec![paste("/tmp/readme.md "), paste("/tmp/a /tmp/b ")]);
        let review = b.transfers.review.as_ref().unwrap();
        assert_eq!(review.directory.as_deref(), Some("folder"));
        assert_eq!(
            review.paths,
            ["/tmp/原 文件", "/tmp/readme.md", "/tmp/a", "/tmp/b"]
        );
        assert!(b.take_transfer_action().is_none());
    }

    #[test]
    fn transfer_prompt_replaces_list_and_restores_scroll_on_cancel() {
        let mut b = RemoteBrowser {
            files: true,
            root: "/work".into(),
            size: Some(ClientSurfaceSize { cols: 32, rows: 20 }),
            top: 3,
            ..Default::default()
        };
        b.set_transfer_support(true, true);
        b.transfers.panel = true;
        b.transfer_shortcut('U');
        assert!(b.transfers.panel && b.transfers.editing());
        b.transfer_key(Key::Enter, 0, None);
        let mut buf = Buffer::empty(Rect::new(0, 0, 32, 20));
        buf.set_string(0, 1, "file", Style::default());
        buf.set_string(0, 13, "history", Style::default());
        b.draw_transfer_prompt(&mut buf, &Palette::catppuccin(), Style::default());
        let row = |y: u16| (0..32).map(|x| buf[(x, y)].symbol()).collect::<String>();
        assert!(row(1).starts_with("file"));
        assert!(row(13).contains("Transfers · Upload"));
        assert!(row(17).contains("absolute file path"));
        b.top = 6;
        b.transfer_key(Key::Tab, 0, None);
        b.transfer_key(Key::Right, 0, None);
        b.transfer_key(Key::Enter, 0, None);
        assert!(!b.transfers.editing() && b.transfers.panel);
        assert_eq!(b.top, 3);
        assert!(b.take_transfer_action().is_none());
    }

    #[test]
    fn transfer_prompt_resizes_and_uses_full_surface_mouse_coordinates() {
        let mut b = RemoteBrowser {
            files: true,
            root: "/tmp".into(),
            ..Default::default()
        };
        b.set_transfer_support(false, true);
        let path = "/tmp/中文/文件名很长的示例/日本語.txt";
        for cols in [14, 18, 27, 28, 45] {
            b.size = Some(ClientSurfaceSize { cols, rows: 21 });
            b.transfer_shortcut('U');
            b.paste_transfer_path(path);
            let mut buf = Buffer::empty(Rect::new(0, 0, cols, 21));
            let palette = Palette::catppuccin();
            b.draw_transfer_prompt(&mut buf, &palette, Style::default());
            assert!((0..cols).any(|x| buf[(x, 18)].bg == palette.accent));
            b.button_hover(4, 20);
            assert_eq!(b.transfers.button_hover, Some("Upload"));
            b.transfer_prompt_mouse(Event::Mouse {
                kind: ClientMouseKind::Down(ClientMouseButton::Left),
                position: ClientMousePosition::Cell { column: 4, row: 20 },
                geometry: None,
                modifiers: 0,
                lines: 1,
            });
            assert!(b.transfers.panel && !b.transfers.editing());
            assert_eq!(
                b.take_transfer_action(),
                Some(TransferAction::Upload {
                    directory: String::new(),
                    local: path.into()
                })
            );
        }
    }
}
