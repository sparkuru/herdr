//! Explicit user-owned favorites. A project never supplies commands.
use super::*;
use serde::Deserialize;
use std::io::Read;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Favorites {
    action: Vec<Favorite>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Favorite {
    host: String,
    session: String,
    root: String,
    name: String,
    command: String,
    #[serde(default)]
    argument: bool,
}

impl Favorite {
    fn expand(&self, value: &str) -> String {
        if self.argument {
            format!("{} '{}'", self.command, value.replace('\'', "'\\''"))
        } else {
            self.command.clone()
        }
    }
}

#[derive(Default, PartialEq)]
enum Step {
    #[default]
    Search,
    Argument,
    Preview,
    Confirm,
}

#[derive(Default)]
pub(super) struct Actions {
    pub(super) enabled: bool,
    entries: Vec<Favorite>,
    reviewed: bool,
    index: usize,
    filter: String,
    argument: String,
    step: Step,
    target: String,
    pending: Option<(String, bool)>,
}

fn safe(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 4096
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

impl Actions {
    fn load(root: &str, pane: &str) -> Result<Self, &'static str> {
        let identity = std::env::var(crate::remote::REMOTE_PREFERENCES_ENV_VAR)
            .map_err(|_| "Missing SSH identity")?;
        let (host, session): (String, String) =
            serde_json::from_str(&identity).map_err(|_| "Unknown target")?;
        let path = crate::config::config_dir().join("actions.toml");
        if !path.is_absolute() || !safe(root) || root.contains('�') {
            return Err("Invalid action scope");
        }
        let file = crate::platform::open_preview_file(&path)
            .map_err(|_| "Configure actions.toml first")?;
        if !file
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 65536)
        {
            return Err("Invalid actions.toml");
        }
        let mut text = String::new();
        file.take(65537)
            .read_to_string(&mut text)
            .map_err(|_| "Cannot read actions.toml")?;
        let config: Favorites = toml::from_str(&text).map_err(|_| "Check actions.toml")?;
        let entries: Vec<_> = config
            .action
            .into_iter()
            .filter(|e| {
                e.host == host
                    && e.session == session
                    && e.root == root
                    && safe(&e.name)
                    && safe(&e.command)
            })
            .collect();
        if entries.is_empty() {
            return Err("No actions for this folder");
        }
        Ok(Self {
            enabled: true,
            entries,
            target: clean(&format!(
                "{host} / {session} / pane {pane} / Files root {root}"
            )),
            ..Self::default()
        })
    }

    pub(super) fn open(&self) -> bool {
        !self.entries.is_empty()
    }

    pub(super) fn dismiss(&mut self) {
        if self.open() || self.pending.is_some() {
            *self = Self {
                enabled: self.enabled,
                ..Self::default()
            };
        }
    }

    fn matches(&self) -> impl Iterator<Item = &Favorite> {
        let q = self.filter.to_lowercase();
        self.entries
            .iter()
            .filter(move |e| e.name.to_lowercase().contains(&q))
    }

    pub(super) fn frame_ready(&mut self, w: u16, h: u16) {
        self.reviewed = matches!(self.step, Step::Preview | Step::Confirm) && self.fits(w, h);
    }
    fn fits(&self, w: u16, h: u16) -> bool {
        if w < 22 || h < 4 {
            return false;
        }
        let rows = self.preview(w);
        !rows.is_empty()
            && rows.len() + 3 <= h as usize
            && rows.iter().all(|s| s.width() <= w as usize)
    }

    fn preview(&self, width: u16) -> Vec<String> {
        let Some(entry) = self.matches().nth(self.index) else {
            return vec![];
        };
        let mut lines = Vec::new();
        for text in [&self.target, &entry.expand(&self.argument)] {
            let mut row = String::new();
            let mut len = 0;
            for c in text.chars() {
                let w = UnicodeWidthChar::width(c).unwrap_or(0);
                if len + w > width as usize {
                    lines.push(std::mem::take(&mut row));
                    len = 0;
                }
                row.push(c);
                len += w;
            }
            lines.push(row);
        }
        lines
    }
}

impl RemoteBrowser {
    pub(in crate::client) fn command_support(&mut self, enabled: bool, pane: Option<&str>) {
        if !enabled || self.command_pane.as_deref() != pane {
            self.actions.dismiss();
        }
        self.actions.enabled = enabled;
        if self.command_pane.as_deref() != pane {
            self.command_pane = pane.map(str::to_owned);
        }
    }

    pub(in crate::client) fn take_command(&mut self) -> Option<(String, bool)> {
        self.actions.pending.take()
    }

    pub(super) fn open_actions(&mut self) {
        if !self.actions.enabled {
            self.path_notice("Actions unavailable");
            return;
        }
        let Some(pane) = self.command_pane.as_deref() else {
            self.path_notice("No active pane");
            return;
        };
        match Actions::load(&self.root, pane) {
            Ok(actions) => {
                self.actions = actions;
                self.dirty = true;
            }
            Err(message) => self.path_notice(message),
        }
    }

    pub(super) fn action_input(&mut self, event: Event) {
        let Some(size) = self.size else { return };
        let a = &mut self.actions;
        let code = match event {
            Event::Key {
                code,
                kind: ClientKeyKind::Press,
                ..
            } => code,
            Event::TextCommit(text) | Event::Paste(text) if safe(&text) => {
                match a.step {
                    Step::Search if a.filter.len() + text.len() <= 256 => {
                        a.filter.push_str(&text);
                        a.index = 0;
                    }
                    Step::Argument if a.argument.len() + text.len() <= 1024 => {
                        a.argument.push_str(&text)
                    }
                    _ => return,
                }
                self.dirty = true;
                return;
            }
            _ => return,
        };
        self.dirty = true;
        if code == Key::Esc {
            a.dismiss();
            return;
        }
        match a.step {
            Step::Search => match code {
                Key::Down => a.index = (a.index + 1).min(a.matches().count().saturating_sub(1)),
                Key::Up => a.index = a.index.saturating_sub(1),
                Key::Enter => {
                    let arg = a.matches().nth(a.index).map(|e| e.argument);
                    if let Some(arg) = arg {
                        a.step = if arg { Step::Argument } else { Step::Preview };
                    }
                }
                Key::Backspace => {
                    a.filter.pop();
                    a.index = 0;
                }
                Key::Char(c) if !c.is_control() && a.filter.len() < 256 => {
                    a.filter.push(c);
                    a.index = 0;
                }
                _ => {}
            },
            Step::Argument => match code {
                Key::Enter if safe(&a.argument) => a.step = Step::Preview,
                Key::Backspace => {
                    a.argument.pop();
                }
                Key::Char(c) if !c.is_control() && a.argument.len() < 1024 => a.argument.push(c),
                _ => {}
            },
            Step::Preview | Step::Confirm => {
                if !a.reviewed || !a.fits(size.cols, size.rows) {
                    return;
                }
                if a.step == Step::Preview && code == Key::Char('r') {
                    a.step = Step::Confirm;
                    a.reviewed = false;
                    return;
                }
                let execute = a.step == Step::Confirm;
                if (!execute && code == Key::Enter) || (execute && code == Key::Char('Y')) {
                    let command = a.matches().nth(a.index).map(|e| e.expand(&a.argument));
                    a.dismiss();
                    a.pending = command.filter(|s| safe(s)).map(|cmd| (cmd, execute));
                }
            }
        }
    }

    pub(super) fn draw_actions(&self, buffer: &mut Buffer, accent: Style, normal: Style) {
        let a = &self.actions;
        let (w, h) = (buffer.area.width, buffer.area.height);
        if h < 4 || w < 22 {
            line(buffer, 0, "Resize for Actions", accent);
            return;
        }
        line(buffer, 0, "Actions · Esc cancel", accent);
        match a.step {
            Step::Search => {
                line(buffer, 1, &format!("Find: {}", a.filter), normal);
                let top = a.index.saturating_sub(h as usize - 3);
                for (row, (i, e)) in (2..h).zip(a.matches().enumerate().skip(top)) {
                    line(
                        buffer,
                        row,
                        &e.name,
                        if i == a.index {
                            accent.add_modifier(Modifier::REVERSED)
                        } else {
                            normal
                        },
                    );
                }
            }
            Step::Argument => line(buffer, 1, &format!("Argument: {}", a.argument), normal),
            Step::Preview | Step::Confirm => {
                let rows = a.preview(w);
                if !a.fits(w, h) {
                    line(buffer, 1, "Resize for preview", accent);
                    return;
                }
                for (row, s) in (1..).zip(rows) {
                    line(buffer, row, &s, normal);
                }
                line(
                    buffer,
                    h - 1,
                    if a.step == Step::Preview {
                        "Enter insert · r run"
                    } else {
                        "Run in pane? Y / Esc"
                    },
                    accent,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remote_workspace_command_argument_is_one_quoted_word() {
        let e = Favorite {
            name: "demo".into(),
            host: "lab".into(),
            session: "default".into(),
            root: "/src".into(),
            command: "echo".into(),
            argument: true,
        };
        assert_eq!(e.expand("a'b $(pwd)"), "echo 'a'\\''b $(pwd)'");
        assert!(!safe("echo\r"));
        assert!(!safe("x\u{202e}"));
    }
}
