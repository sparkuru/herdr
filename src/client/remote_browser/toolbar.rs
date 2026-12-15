use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Button {
    Files,
    Git,
    Pin,
    Refresh,
}

/// Geometry in zero-based terminal cells, shared by drawing and mouse input.
fn toolbar(width: u16, pinned: bool) -> [(Button, u16, &'static str); 4] {
    let pin = if pinned { "◆" } else { "◇" };
    if width < 10 {
        return [
            (Button::Files, 0, "F"),
            (Button::Git, 1, "G"),
            (Button::Pin, width.saturating_sub(2), pin),
            (Button::Refresh, width.saturating_sub(1), "↻"),
        ];
    }
    let (files, git) = if width >= 16 {
        ("[Files]", "[Git]")
    } else {
        ("[F]", "[G]")
    };
    let space = width - (files.len() + git.len()) as u16 - 3;
    let margin = u16::from(space >= 3);
    let gap = (space - 2 * margin - 1).min(2);
    [
        (Button::Files, margin, files),
        (Button::Git, margin + files.len() as u16 + 1, git),
        (Button::Pin, width - margin - gap - 2, pin),
        (Button::Refresh, width - margin - 1, "↻"),
    ]
}

impl RemoteBrowser {
    pub(super) fn root_label(&self) -> String {
        let root = self.root.trim_end_matches(['/', '\\']);
        clean(
            root.rsplit(['/', '\\'])
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or(&self.root),
        )
    }

    pub(super) fn toolbar_click(&mut self, width: u16, x: u16) {
        for (button, start, label) in toolbar(width, self.pinned) {
            if !(start..start + label.chars().count() as u16).contains(&x) {
                continue;
            }
            match button {
                Button::Files if self.mode == Mode::Git => self.select_mode(Mode::Files),
                Button::Git if self.mode == Mode::Files && self.tools.is_some_and(|t| t.0) => {
                    self.select_mode(Mode::Git);
                }
                Button::Pin => self.toggle_pin(),
                Button::Refresh => self.refresh(),
                _ => {}
            }
            break;
        }
    }

    pub(super) fn draw_toolbar(&self, buffer: &mut Buffer, palette: &Palette, normal: Style) {
        let accent = normal.fg(palette.accent).add_modifier(Modifier::BOLD);
        let muted = normal.fg(palette.overlay1);
        for (button, x, label) in toolbar(buffer.area.width, self.pinned) {
            if matches!(button, Button::Pin | Button::Refresh) {
                buffer.set_string(x, 0, label, accent);
                continue;
            }
            let active = (button == Button::Files) == (self.mode == Mode::Files);
            let style = if active {
                normal
                    .bg(palette.accent)
                    .fg(palette.accent_foreground())
                    .add_modifier(Modifier::BOLD)
            } else if button == Button::Git && !self.tools.is_some_and(|t| t.0) {
                muted
            } else {
                normal
            };
            buffer.set_string(x, 0, label, muted);
            let offset = u16::from(label.starts_with('['));
            buffer.set_string(x + offset, 0, label.trim_matches(['[', ']']), style);
        }
        if buffer.area.height >= 4 {
            let style = if self.pinned {
                normal.fg(palette.yellow)
            } else {
                normal.add_modifier(Modifier::BOLD)
            };
            line(buffer, 1, &self.root_label(), style);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_workspace_toolbar_hit_areas_match_visible_controls() {
        for width in [4, 9, 10, 15, 16, 17, 18, 32] {
            let mut b = RemoteBrowser {
                tools: Some((true, false)),
                ..Default::default()
            };
            let [(_, _, files), (_, git, label), (_, pin, _), (_, refresh, _)] =
                toolbar(width, false);
            assert_eq!(
                files,
                if width < 10 {
                    "F"
                } else if width < 16 {
                    "[F]"
                } else {
                    "[Files]"
                }
            );
            assert!(git + label.len() as u16 <= pin && pin < refresh && refresh < width);
            for x in git..git + label.len() as u16 {
                b.toolbar_click(width, x);
                assert!(b.mode == Mode::Git);
            }
            let revision = b.revision();
            for x in git + label.len() as u16..pin {
                b.toolbar_click(width, x);
                assert_eq!(b.revision(), revision);
            }
            assert_eq!(toolbar(width, true)[3].1, refresh);
        }
    }
}
