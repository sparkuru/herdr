use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Button {
    Files,
    Search,
    Git,
    Pin,
    Refresh,
    Menu,
    SearchOption(usize),
    ClearSearch,
    Diff(u16, u16),
}

/// Geometry in zero-based terminal cells, shared by drawing and mouse input.
fn toolbar(width: u16, pinned: bool) -> [(Button, u16, &'static str); 5] {
    let pin = if pinned { "◆" } else { "◇" };
    let (files, search, git, gap) = match width {
        24.. => (" Files ", " Search ", " Git ", 1),
        18.. => ("Files", "Search", "Git", 1),
        11.. => (" F ", " S ", " G ", 0),
        _ => ("F", "S", "G", 0),
    };
    let end = (files.len() + search.len() + git.len()) as u16 + 2 * gap;
    let margin = u16::from(width >= end + 4);
    let search_x = margin + files.len() as u16 + gap;
    let git_x = search_x + search.len() as u16 + gap;
    let refresh = width - margin - 1;
    let pin_x = refresh - 1 - refresh.saturating_sub(margin + end + 2).min(2);
    [
        (Button::Files, margin, files),
        (Button::Search, search_x, search),
        (Button::Git, git_x, git),
        (Button::Pin, pin_x, pin),
        (Button::Refresh, refresh, "↻"),
    ]
}

impl RemoteBrowser {
    fn visible_toolbar(&self, width: u16) -> impl Iterator<Item = (Button, u16, &'static str)> {
        let has_git = self.tools.is_some_and(|(git, _)| git);
        let has_search = self.search_available();
        toolbar(width, self.pinned)
            .into_iter()
            .filter(move |(button, _, _)| match button {
                Button::Search => has_search,
                Button::Git => has_git,
                Button::Pin => width > 4,
                _ => true,
            })
    }

    pub(super) fn root_label(&self) -> String {
        let root = self.root.trim_end_matches(['/', '\\']);
        clean(
            root.rsplit(['/', '\\'])
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or(&self.root),
        )
    }

    pub(super) fn toolbar_hover(&mut self, x: u16, y: u16) {
        let Some(size) = self.size else { return };
        let hover = if x >= size.cols || size.cols < 4 {
            None
        } else if y == 0 {
            self.visible_toolbar(size.cols)
                .find_map(|(button, start, label)| {
                    (start..start + label.chars().count() as u16)
                        .contains(&x)
                        .then_some(button)
                })
        } else if self.mode == Mode::Search {
            self.search_layout(size.cols, size.rows).option_at(x, y)
        } else if y == 1 && self.mode == Mode::Files && size.rows >= 4 && x >= size.cols - 3 {
            Some(Button::Menu)
        } else {
            self.mark_at(x, y).map(|_| Button::Diff(x, y))
        };
        self.hover_dirty |= self.hover != hover;
        self.hover = hover;
    }

    pub(super) fn toolbar_click(&mut self, width: u16, x: u16) {
        for (button, start, label) in self.visible_toolbar(width) {
            if !(start..start + label.chars().count() as u16).contains(&x) {
                continue;
            }
            match button {
                Button::Files => self.select_mode(Mode::Files),
                Button::Search => self.select_mode(Mode::Search),
                Button::Git => self.select_mode(Mode::Git),
                Button::Pin => self.toggle_pin(),
                Button::Refresh if !self.local && self.mode == Mode::Files => {
                    self.request_refresh()
                }
                Button::Refresh => self.refresh(),
                _ => {}
            }
            break;
        }
    }

    pub(super) fn draw_toolbar(&self, buffer: &mut Buffer, palette: &Palette, normal: Style) {
        let accent = normal.fg(palette.accent).add_modifier(Modifier::BOLD);
        let control_bg = if palette.surface0 == ratatui::style::Color::Reset {
            palette.surface1
        } else {
            palette.surface0
        };
        let resting = normal.fg(palette.text).bg(control_bg);
        let mut hover = normal
            .fg(palette.text)
            .bg(palette.active_row_bg)
            .add_modifier(Modifier::BOLD);
        if palette.active_row_bg == control_bg {
            hover = hover.add_modifier(Modifier::UNDERLINED);
        }
        for (button, x, label) in self.visible_toolbar(buffer.area.width) {
            let active = matches!(
                (button, self.mode),
                (Button::Files, Mode::Files)
                    | (Button::Search, Mode::Search)
                    | (Button::Git, Mode::Git)
            ) || button == Button::Pin && self.pinned;
            let style = if active {
                let selected = normal
                    .bg(palette.accent)
                    .fg(palette.accent_foreground())
                    .add_modifier(Modifier::BOLD);
                if self.hover == Some(button) {
                    selected.add_modifier(Modifier::UNDERLINED)
                } else {
                    selected
                }
            } else if self.hover == Some(button) {
                hover
            } else {
                resting
            };
            buffer.set_string(x, 0, label, style);
        }
        if buffer.area.height >= 4 && self.mode != Mode::Search {
            let style = if self.pinned {
                normal.fg(palette.yellow)
            } else {
                normal.add_modifier(Modifier::BOLD)
            };
            if self.mode == Mode::Files {
                let end = buffer.area.width - 3;
                let hint = match self.hover {
                    Some(Button::Diff(x, y)) => self.mark_at(x, y).map(|(_, staged)| {
                        if staged {
                            "View diff · Staged"
                        } else {
                            "View diff · Changes"
                        }
                    }),
                    _ => None,
                };
                if let Some(label) = hint {
                    buffer.set_stringn(0, 1, label, usize::from(end), accent);
                } else if self.refreshing() {
                    let status = "Refreshing…";
                    let start = end.saturating_sub(status.chars().count() as u16);
                    buffer.set_stringn(
                        0,
                        1,
                        self.root_label(),
                        usize::from(start.saturating_sub(1)),
                        style,
                    );
                    buffer.set_stringn(start, 1, status, usize::from(end), accent);
                } else {
                    buffer.set_stringn(0, 1, self.root_label(), usize::from(end), style);
                }
                buffer.set_string(
                    end,
                    1,
                    " … ",
                    if self.hover == Some(Button::Menu) {
                        hover
                    } else {
                        resting
                    },
                );
            } else {
                line(buffer, 1, &self.root_label(), style);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_workspace_toolbar_tracks_work_tree_across_context_changes() {
        for width in [4, 12, 32] {
            let mut b = RemoteBrowser {
                files: true,
                size: Some(ClientSurfaceSize {
                    cols: width,
                    rows: 12,
                }),
                ..Default::default()
            };
            let (_, x, label) = toolbar(width, false)[2];
            let probe = |git| Ok(Data::Tools { git, search: true });
            let visible = |b: &RemoteBrowser| {
                let mut buf = Buffer::empty(Rect::new(0, 0, width, 12));
                b.draw_toolbar(&mut buf, &Palette::catppuccin(), Style::default());
                (x..x + label.len() as u16).any(|col| buf[(col, 0)].symbol() == "G")
            };
            assert!(!visible(&b));
            b.receive(Query::Tools, probe(true));
            assert!(visible(&b));
            b.toolbar_click(width, x);
            assert!(b.mode == Mode::Git);
            b.resume_root(false, "/plain".into(), true);
            assert!(!visible(&b));
            b.receive(Query::Tools, probe(false));
            b.toolbar_hover(x, 0);
            assert_eq!(b.hover, None);
            b.toolbar_click(width, x);
            assert!(b.mode == Mode::Files && !visible(&b));
            b.pending = None;
            b.request_refresh();
            assert_eq!(b.next_query(), Some(Query::Tools));
            b.receive(Query::Tools, probe(true));
            assert!(visible(&b));
        }
    }

    #[test]
    fn remote_workspace_toolbar_hit_areas_match_visible_controls() {
        for width in 4..=56 {
            let mut b = RemoteBrowser {
                tools: Some((true, true)),
                size: Some(ClientSurfaceSize {
                    cols: width,
                    rows: 12,
                }),
                ..Default::default()
            };
            let mut end = 0;
            let controls = b.visible_toolbar(width).collect::<Vec<_>>();
            let palette = Palette::catppuccin();
            for (button, start, label) in controls {
                assert!(start >= end);
                end = start + label.chars().count() as u16;
                assert!(end <= width);
                for x in start..end {
                    b.hover = None;
                    let active = matches!(
                        (button, b.mode),
                        (Button::Files, Mode::Files)
                            | (Button::Search, Mode::Search)
                            | (Button::Git, Mode::Git)
                    ) || button == Button::Pin && b.pinned;
                    let mut buf = Buffer::empty(Rect::new(0, 0, width, 12));
                    b.draw_toolbar(&mut buf, &palette, Style::default());
                    assert_eq!(
                        buf[(x, 0)].bg,
                        if active {
                            palette.accent
                        } else {
                            palette.surface0
                        }
                    );
                    b.toolbar_hover(x, 0);
                    assert_eq!(b.hover, Some(button));
                    b.draw_toolbar(&mut buf, &palette, Style::default());
                    assert_eq!(
                        buf[(x, 0)].bg,
                        if active {
                            palette.accent
                        } else {
                            palette.active_row_bg
                        }
                    );
                    if active {
                        assert!(buf[(x, 0)].modifier.contains(Modifier::UNDERLINED));
                    }
                    let mode = match button {
                        Button::Files => Mode::Files,
                        Button::Search => Mode::Search,
                        Button::Git => Mode::Git,
                        _ => continue,
                    };
                    b.click(x, 0);
                    assert!(b.mode == mode);
                    let mut buf = Buffer::empty(Rect::new(0, 0, width, 12));
                    b.draw(&mut buf, &palette, Style::default());
                    assert_eq!(buf[(x, 0)].bg, palette.accent);
                }
            }
            let search = toolbar(width, false)[1];
            b.tools = Some((false, true));
            assert_eq!(b.visible_toolbar(width).nth(1), Some(search));
            b.tools = Some((true, false));
            b.toolbar_hover(search.1, 0);
            assert_eq!(b.hover, None);
            b.limited = true;
            assert_eq!(b.visible_toolbar(width).nth(1), Some(search));
        }
        let mut b = RemoteBrowser {
            tools: Some((true, true)),
            hover: Some(Button::Search),
            ..Default::default()
        };
        for palette in [Palette::solarized_light(), Palette::terminal()] {
            let mut buf = Buffer::empty(Rect::new(0, 0, 32, 12));
            b.draw_toolbar(&mut buf, &palette, Style::default());
            let (_, search_x, _) = toolbar(32, false)[1];
            assert_eq!(buf[(search_x, 0)].bg, palette.active_row_bg);
            assert!(buf[(search_x, 0)].modifier.contains(Modifier::UNDERLINED));
            b.hover = None;
            b.draw_toolbar(&mut buf, &palette, Style::default());
            assert_eq!(
                buf[(search_x, 0)].bg,
                if palette.surface0 == ratatui::style::Color::Reset {
                    palette.surface1
                } else {
                    palette.surface0
                }
            );
            b.hover = Some(Button::Search);
        }
    }
}
